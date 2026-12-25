//! Differential oracle bridging `bip322` verification against Bitcoin Core's
//! consensus engine (`libbitcoinkernel`) via `bitcoinkernel::verify(..., VERIFY_ALL)`.
//!
//! Enforces two core invariants:
//!
//! 1. **Soundness (unconditional):** Whenever `bip322` returns `Verification::Valid { .. }`,
//!    `bitcoinkernel::verify(..., Some(VERIFY_ALL), &tx_data)` **must** return `Ok(())` for
//!    **every** input of `to_sign`.
//! 2. **No false rejection (conditional on BIP-322 stricter rules):** Whenever
//!    `bitcoinkernel::verify` returns `Ok(())` for every input **and** the proof satisfies
//!    BIP-322's extra required rules, `bip322` must **not** return `Verification::Invalid(_)`.

use base64::engine::general_purpose;
use base64::Engine;
use bip322::{
  create_to_sign, create_to_spend, verify_full, verify_full_encoded, verify_pof,
  verify_pof_encoded, verify_simple, verify_simple_encoded, LockParams, Verification,
  FULL_SIGNATURE_PREFIX, POF_SIGNATURE_PREFIX, SIMPLE_SIGNATURE_PREFIX,
};
use bitcoin::absolute::LockTime;
use bitcoin::consensus::encode;
use bitcoin::psbt::Psbt;
use bitcoin::{Address, Sequence, Transaction, TxOut, Witness};
use bitcoinkernel::prelude::*;
use bitcoinkernel::{
  PrecomputedTransactionData, ScriptPubkey, Transaction as KernelTransaction, TxOut as KernelTxOut,
  VERIFY_ALL,
};

/// Result of running Bitcoin Core's `bitcoinkernel::verify(..., Some(VERIFY_ALL), &tx_data)`
/// across every input of a `to_sign` transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelOutcome {
  /// Every input passed consensus script verification under `VERIFY_ALL`.
  Ok,
  /// Conversion, precomputation, or script verification failed.
  Failed {
    /// Input index that failed verification, if failure occurred during per-input verify.
    input_index: Option<usize>,
    /// Diagnostic explanation from `bitcoinkernel`.
    reason: String,
  },
}

impl KernelOutcome {
  pub fn is_ok(&self) -> bool {
    matches!(self, KernelOutcome::Ok)
  }
}

/// Verdict equivalence class for comparing typed vs encoded verification entrypoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictClass {
  Valid { time: LockTime, age: Sequence },
  Inconclusive,
  Invalid,
}

impl VerdictClass {
  pub fn of(verdict: &Verification) -> Self {
    match verdict {
      Verification::Valid { time, age } => VerdictClass::Valid {
        time: *time,
        age: *age,
      },
      Verification::Inconclusive => VerdictClass::Inconclusive,
      Verification::Invalid(_) => VerdictClass::Invalid,
    }
  }
}

/// Runs `bitcoinkernel::verify(..., Some(VERIFY_ALL), &tx_data)` for every input of `to_sign`.
pub fn verify_kernel(to_sign: &Transaction, prevouts: &[TxOut]) -> KernelOutcome {
  if to_sign.input.is_empty() {
    return KernelOutcome::Failed {
      input_index: None,
      reason: "transaction has zero inputs".into(),
    };
  }
  if to_sign.input.len() != prevouts.len() {
    return KernelOutcome::Failed {
      input_index: None,
      reason: format!(
        "prevouts length ({}) does not match input count ({})",
        prevouts.len(),
        to_sign.input.len()
      ),
    };
  }

  let tx_bytes = encode::serialize(to_sign);
  let kernel_tx = match KernelTransaction::new(&tx_bytes) {
    Ok(tx) => tx,
    Err(err) => {
      return KernelOutcome::Failed {
        input_index: None,
        reason: format!("KernelTransaction::new failed: {err}"),
      };
    }
  };

  let mut kernel_prevouts = Vec::with_capacity(prevouts.len());
  for (idx, prevout) in prevouts.iter().enumerate() {
    let spk = match ScriptPubkey::new(prevout.script_pubkey.as_bytes()) {
      Ok(spk) => spk,
      Err(err) => {
        return KernelOutcome::Failed {
          input_index: Some(idx),
          reason: format!("ScriptPubkey::new failed: {err}"),
        };
      }
    };
    let amount = match i64::try_from(prevout.value.to_sat()) {
      Ok(amount) => amount,
      Err(err) => {
        return KernelOutcome::Failed {
          input_index: Some(idx),
          reason: format!("prevout value out of i64 range: {err}"),
        };
      }
    };
    kernel_prevouts.push(KernelTxOut::new(&spk, amount));
  }

  let tx_data = match PrecomputedTransactionData::new(&kernel_tx, &kernel_prevouts) {
    Ok(data) => data,
    Err(err) => {
      return KernelOutcome::Failed {
        input_index: None,
        reason: format!("PrecomputedTransactionData::new failed: {err}"),
      };
    }
  };

  for (idx, prevout) in kernel_prevouts.iter().enumerate() {
    if let Err(err) = bitcoinkernel::verify(
      &prevout.script_pubkey(),
      Some(prevout.value()),
      &kernel_tx,
      idx,
      Some(VERIFY_ALL),
      &tx_data,
    ) {
      return KernelOutcome::Failed {
        input_index: Some(idx),
        reason: format!("{err}"),
      };
    }
  }

  KernelOutcome::Ok
}

/// Enforces the unconditional soundness invariant:
/// whenever `bip322` returns `Verification::Valid { .. }`, `bitcoinkernel` MUST return `Ok(())`
/// for every input of `to_sign`.
#[track_caller]
pub fn assert_soundness(
  verdict: &Verification,
  to_sign: &Transaction,
  prevouts: &[TxOut],
  context: &str,
) -> KernelOutcome {
  let kernel = verify_kernel(to_sign, prevouts);
  if verdict.is_valid() && !kernel.is_ok() {
    panic!(
      "SOUNDNESS VIOLATION [{context}]: bip322 returned {verdict:?}, \
       but bitcoinkernel::verify(VERIFY_ALL) rejected it: {kernel:?}"
    );
  }
  kernel
}

/// Enforces the conditional no-false-rejection invariant:
/// whenever `bitcoinkernel` accepts every input AND `satisfies_bip322_strict_rules` holds,
/// `bip322` must NOT return `Verification::Invalid(_)`.
#[track_caller]
pub fn assert_no_false_rejection(
  verdict: &Verification,
  kernel: &KernelOutcome,
  satisfies_bip322_strict_rules: bool,
  context: &str,
) {
  if kernel.is_ok() && satisfies_bip322_strict_rules && verdict.is_invalid() {
    panic!(
      "FALSE REJECTION [{context}]: bitcoinkernel::verify(VERIFY_ALL) accepted all inputs \
       and BIP-322 strict rules are satisfied, but bip322 returned {verdict:?}"
    );
  }
}

/// Checks both differential invariants (soundness and conditional no-false-rejection).
#[track_caller]
pub fn assert_differential(
  verdict: &Verification,
  to_sign: &Transaction,
  prevouts: &[TxOut],
  satisfies_bip322_strict_rules: bool,
  context: &str,
) -> KernelOutcome {
  let kernel = assert_soundness(verdict, to_sign, prevouts, context);
  assert_no_false_rejection(verdict, &kernel, satisfies_bip322_strict_rules, context);
  kernel
}

/// Asserts that typed and encoded verification entrypoints return the same verdict class.
#[track_caller]
pub fn assert_verdict_parity(typed: &Verification, encoded: &Verification, context: &str) {
  assert_eq!(
    VerdictClass::of(typed),
    VerdictClass::of(encoded),
    "TYPED/ENCODED PARITY MISMATCH [{context}]: typed={typed:?}, encoded={encoded:?}"
  );
}

/// Encodes a simple BIP-322 proof witness with the `smp` prefix.
pub fn encode_simple(witness: &Witness) -> String {
  let bytes = encode::serialize(witness);
  format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&bytes)
  )
}

/// Encodes a full BIP-322 `to_sign` transaction with the `ful` prefix.
pub fn encode_full(to_sign: &Transaction) -> String {
  let bytes = encode::serialize(to_sign);
  format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&bytes)
  )
}

/// Encodes a PoF BIP-322 PSBT with the `pof` prefix.
pub fn encode_pof(psbt: &Psbt) -> String {
  let bytes = psbt.serialize();
  format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&bytes)
  )
}

/// Verifies a simple BIP-322 proof against both `bip322` and `bitcoinkernel`,
/// checking soundness, no-false-rejection, and (for UTF-8 messages) encoded parity.
#[track_caller]
pub fn check_simple(
  address: &Address,
  message: &str,
  witness: &Witness,
  satisfies_strict_rules: bool,
  context: &str,
) -> (Verification, KernelOutcome) {
  let to_spend = create_to_spend(address, message);
  let to_sign = create_to_sign(&to_spend, Some(witness.clone()), LockParams::default())
    .expect("to_spend from create_to_spend is valid")
    .extract_tx()
    .expect("extracting freshly built to_sign cannot fail");

  let verdict = verify_simple(address, message, witness.clone());
  let encoded_verdict =
    verify_simple_encoded(&address.to_string(), message, &encode_simple(witness));
  assert_verdict_parity(&verdict, &encoded_verdict, context);

  let kernel = assert_differential(
    &verdict,
    &to_sign,
    &to_spend.output,
    satisfies_strict_rules,
    context,
  );
  (verdict, kernel)
}

/// Verifies a full BIP-322 proof against both `bip322` and `bitcoinkernel`,
/// checking soundness, no-false-rejection, and encoded parity.
#[track_caller]
pub fn check_full(
  address: &Address,
  message: &str,
  to_sign: &Transaction,
  satisfies_strict_rules: bool,
  context: &str,
) -> (Verification, KernelOutcome) {
  let to_spend = create_to_spend(address, message);
  let verdict = verify_full(address, message, to_sign.clone());
  let encoded_verdict = verify_full_encoded(&address.to_string(), message, &encode_full(to_sign));
  assert_verdict_parity(&verdict, &encoded_verdict, context);

  let kernel = assert_differential(
    &verdict,
    to_sign,
    &to_spend.output,
    satisfies_strict_rules,
    context,
  );
  (verdict, kernel)
}

/// Verifies a Proof-of-Funds BIP-322 PSBT against both `bip322` and `bitcoinkernel`,
/// checking soundness, no-false-rejection, and encoded parity.
#[track_caller]
pub fn check_pof(
  address: &Address,
  message: &str,
  psbt: &Psbt,
  prevouts: &[TxOut],
  satisfies_strict_rules: bool,
  context: &str,
) -> (Verification, KernelOutcome) {
  let verdict = verify_pof(address, message, psbt.clone());
  let encoded_verdict = verify_pof_encoded(&address.to_string(), message, &encode_pof(psbt));
  assert_verdict_parity(&verdict, &encoded_verdict, context);

  let to_sign = psbt.clone().extract_tx_unchecked_fee_rate();
  let kernel = assert_differential(
    &verdict,
    &to_sign,
    prevouts,
    satisfies_strict_rules,
    context,
  );
  (verdict, kernel)
}

/// Resolves the previous outputs claimed by a PoF PSBT so `bitcoinkernel` can verify it.
///
/// Mirrors BIP-174 resolution (input 0 uses `to_spend.output[0]`; subsequent inputs resolve
/// from `witness_utxo`, own `non_witness_utxo`, or an earlier input's `non_witness_utxo`
/// matching the outpoint txid). Returns `None` if any input's prevout cannot be resolved.
pub fn resolve_pof_prevouts(address: &Address, message: &str, psbt: &Psbt) -> Option<Vec<TxOut>> {
  let to_spend = create_to_spend(address, message);
  if psbt.inputs.len() != psbt.unsigned_tx.input.len() || psbt.inputs.is_empty() {
    return None;
  }

  let mut prev_txs = std::collections::HashMap::new();
  let mut resolved = Vec::with_capacity(psbt.inputs.len());
  resolved.push(to_spend.output[0].clone());

  if let Some(tx) = &psbt.inputs[0].non_witness_utxo {
    prev_txs.insert(tx.compute_txid(), tx);
  }

  for (idx, (txin, psbt_in)) in psbt
    .unsigned_tx
    .input
    .iter()
    .zip(&psbt.inputs)
    .enumerate()
    .skip(1)
  {
    if let Some(tx) = &psbt_in.non_witness_utxo {
      prev_txs.insert(tx.compute_txid(), tx);
    }

    let utxo = if let Some(witness_utxo) = &psbt_in.witness_utxo {
      witness_utxo.clone()
    } else if let Some(prev_tx) = psbt_in
      .non_witness_utxo
      .as_ref()
      .filter(|tx| tx.compute_txid() == txin.previous_output.txid)
      .or_else(|| prev_txs.get(&txin.previous_output.txid).copied())
    {
      prev_tx
        .output
        .get(txin.previous_output.vout as usize)?
        .clone()
    } else {
      let _ = idx;
      return None;
    };
    resolved.push(utxo);
  }

  Some(resolved)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::generators::{build_valid_full, SpendTarget, SpendType};
  use bitcoin::absolute::LockTime;
  use bitcoin::Sequence;

  #[test]
  fn verify_kernel_accepts_valid_and_rejects_tampered() {
    let target = SpendTarget::from_seed(SpendType::P2wpkhCompressed, 42);
    let to_spend = create_to_spend(&target.address, "oracle unit test");
    let mut tx = build_valid_full(&target, "oracle unit test", LockParams::default());

    assert!(verify_kernel(&tx, &to_spend.output).is_ok());

    // Flip a byte in the signature -> kernel must fail
    let mut items: Vec<Vec<u8>> = tx.input[0].witness.iter().map(|i| i.to_vec()).collect();
    items[0][10] ^= 0x01;
    tx.input[0].witness = Witness::from_slice(&items);
    assert!(!verify_kernel(&tx, &to_spend.output).is_ok());
  }

  #[test]
  #[should_panic(expected = "SOUNDNESS VIOLATION")]
  fn assert_soundness_panics_when_valid_verdict_fails_kernel() {
    let target = SpendTarget::from_seed(SpendType::P2wpkhCompressed, 42);
    let to_spend = create_to_spend(&target.address, "oracle soundness test");
    let mut tx = build_valid_full(&target, "oracle soundness test", LockParams::default());
    tx.input[0].witness = Witness::new();

    let fake_valid = Verification::Valid {
      time: LockTime::ZERO,
      age: Sequence::ZERO,
    };
    let _ = assert_soundness(&fake_valid, &tx, &to_spend.output, "simulated forgery");
  }

  #[test]
  #[should_panic(expected = "FALSE REJECTION")]
  fn assert_no_false_rejection_panics_when_kernel_ok_and_strict_satisfied() {
    let fake_invalid = Verification::Invalid(bip322::Error::ToSignInvalid);
    assert_no_false_rejection(
      &fake_invalid,
      &KernelOutcome::Ok,
      true,
      "simulated false rejection",
    );
  }
}
