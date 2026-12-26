#![no_main]

use arbitrary::Arbitrary;
use bip322::{
  verify_full, verify_full_encoded, verify_pof, verify_pof_encoded, verify_simple,
  verify_simple_encoded, LockParams, PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
};
use bip322_differential::generators::{
  build_custom_taproot_leaf, build_unsigned_to_sign, build_valid_full, build_valid_pof,
  push_script_bytes, schnorr_sign_keypair_encoded, sign_input_with_custom_keys,
  sign_input_with_options, SigningOptions, SpendTarget, SpendType,
};
use bip322_differential::oracle::{
  assert_soundness, assert_verdict_parity, encode_full, encode_pof, encode_simple,
  resolve_pof_prevouts,
};
use bitcoin::absolute::LockTime;
use bitcoin::hashes::Hash;
use bitcoin::key::Secp256k1;
use bitcoin::opcodes::all::OP_PUSHNUM_1;
use bitcoin::psbt::Psbt;
use bitcoin::script::{Builder, PushBytesBuf};
use bitcoin::secp256k1::Message;
use bitcoin::sighash::{EcdsaSighashType, Prevouts, SighashCache, TapSighashType};
use bitcoin::taproot::LeafVersion;
use bitcoin::transaction::Version;
use bitcoin::{Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxOut, Witness};
use libfuzzer_sys::fuzz_target;

const MAX_MUTATIONS: usize = 4;
const MAX_BYTES: usize = 128;
const MAX_MONEY_SATS: u64 = 2_100_000_000_000_000;

#[derive(Arbitrary, Debug)]
enum FuzzSpendType {
  P2pkh,
  P2wpkhCompressed,
  P2wpkhUncompressed,
  P2shP2wpkh,
  P2shMultisig { m_idx: u8, n_idx: u8 },
  P2wshMultisig { m_idx: u8, n_idx: u8 },
  P2shP2wshMultisig { m_idx: u8, n_idx: u8 },
  P2trKeyPath,
  P2trScriptPath { sibling_leaves: u8 },
}

impl FuzzSpendType {
  fn into_spend_type(self) -> SpendType {
    fn mn(m_idx: u8, n_idx: u8) -> (u8, u8) {
      let n = (n_idx % 3) + 1;
      let m = (m_idx % n) + 1;
      (m, n)
    }

    match self {
      Self::P2pkh => SpendType::P2pkh,
      Self::P2wpkhCompressed => SpendType::P2wpkhCompressed,
      Self::P2wpkhUncompressed => SpendType::P2wpkhUncompressed,
      Self::P2shP2wpkh => SpendType::P2shP2wpkh,
      Self::P2shMultisig { m_idx, n_idx } => {
        let (m, n) = mn(m_idx, n_idx);
        SpendType::P2shMultisig { m, n }
      }
      Self::P2wshMultisig { m_idx, n_idx } => {
        let (m, n) = mn(m_idx, n_idx);
        SpendType::P2wshMultisig { m, n }
      }
      Self::P2shP2wshMultisig { m_idx, n_idx } => {
        let (m, n) = mn(m_idx, n_idx);
        SpendType::P2shP2wshMultisig { m, n }
      }
      Self::P2trKeyPath => SpendType::P2trKeyPath,
      Self::P2trScriptPath { sibling_leaves } => SpendType::P2trScriptPath {
        sibling_leaves: sibling_leaves % 4,
      },
    }
  }
}

#[derive(Arbitrary, Debug)]
enum FuzzEcdsaSighash {
  All,
  None,
  Single,
  AllPlusAnyoneCanPay,
  NonePlusAnyoneCanPay,
  SinglePlusAnyoneCanPay,
}

impl FuzzEcdsaSighash {
  fn into_bitcoin(self) -> EcdsaSighashType {
    match self {
      Self::All => EcdsaSighashType::All,
      Self::None => EcdsaSighashType::None,
      Self::Single => EcdsaSighashType::Single,
      Self::AllPlusAnyoneCanPay => EcdsaSighashType::AllPlusAnyoneCanPay,
      Self::NonePlusAnyoneCanPay => EcdsaSighashType::NonePlusAnyoneCanPay,
      Self::SinglePlusAnyoneCanPay => EcdsaSighashType::SinglePlusAnyoneCanPay,
    }
  }
}

#[derive(Arbitrary, Debug)]
enum FuzzTapSighash {
  Default,
  All,
  None,
  Single,
  AllPlusAnyoneCanPay,
  NonePlusAnyoneCanPay,
  SinglePlusAnyoneCanPay,
}

impl FuzzTapSighash {
  fn into_bitcoin(self) -> TapSighashType {
    match self {
      Self::Default => TapSighashType::Default,
      Self::All => TapSighashType::All,
      Self::None => TapSighashType::None,
      Self::Single => TapSighashType::Single,
      Self::AllPlusAnyoneCanPay => TapSighashType::AllPlusAnyoneCanPay,
      Self::NonePlusAnyoneCanPay => TapSighashType::NonePlusAnyoneCanPay,
      Self::SinglePlusAnyoneCanPay => TapSighashType::SinglePlusAnyoneCanPay,
    }
  }
}

#[derive(Arbitrary, Debug)]
struct FuzzSigningOptions {
  ecdsa_sighash: FuzzEcdsaSighash,
  tap_sighash: FuzzTapSighash,
  high_s: bool,
  explicit_tap_default: bool,
  annex_tail: Option<Vec<u8>>,
  non_minimal_push: bool,
}

impl FuzzSigningOptions {
  fn into_options(self) -> SigningOptions {
    let annex = self.annex_tail.map(|mut tail| {
      tail.truncate(32);
      let mut out = Vec::with_capacity(1 + tail.len());
      out.push(0x50);
      out.extend_from_slice(&tail);
      out
    });
    SigningOptions {
      ecdsa_sighash: self.ecdsa_sighash.into_bitcoin(),
      tap_sighash: self.tap_sighash.into_bitcoin(),
      high_s: self.high_s,
      explicit_tap_default: self.explicit_tap_default,
      annex,
      non_minimal_push: self.non_minimal_push,
    }
  }
}

#[derive(Arbitrary, Debug)]
enum AttackStrategy {
  /// Victim signs honestly with the chosen `SigningOptions`.
  Honest,
  /// Attacker signs against victim's script structure using unrelated keys.
  UnrelatedKeyOnVictimScript,
  /// GHSA-5chw-87w3-j9cv shape: attacker builds a self-consistent witness/scriptSig
  /// for attacker's own scriptPubKey while spending victim's `to_spend:0`.
  AttackerSelfSignedScript,
  /// Valid proof over a different message.
  WrongMessage { suffix: u8 },
  /// Valid proof over a different address.
  WrongAddress,
  /// Signed over a non-zero prevout value (commits differently for segwit & taproot).
  WrongPrevoutValue { sat: u64 },
  /// Multisig signed with only `m - 1` victim keys.
  MultisigBelowThreshold,
  /// Multisig signed with reversed key order.
  MultisigOutOfOrder,
  /// Multisig signed `m` times with the same key.
  MultisigDuplicateKey,
  /// Uncommitted `OP_1` redeem or witness script on P2SH / P2WSH / P2SH-P2WSH.
  UncommittedOpTrueScript,
  /// P2TR script-path target spent via key-path using untweaked internal or leaf key.
  TaprootKeyPathWithWrongKey { use_leaf_key: bool },
  /// P2TR script-path control block byte flipped or truncated.
  TaprootTamperedControlBlock {
    byte_idx: u8,
    mask: u8,
    truncate: bool,
  },
  /// Attacker's signed tapleaf paired with victim's control block.
  TaprootUncommittedLeaf,
}

#[derive(Arbitrary, Debug)]
enum TxMutation {
  SetVersion(i32),
  SetLockTime(u32),
  SetSequence(u32),
  PushWitnessItem(Vec<u8>),
  PopWitnessItem,
  FlipWitnessByte {
    item_idx: u8,
    byte_idx: u16,
    mask: u8,
  },
  AppendScriptSig(Vec<u8>),
  ClearScriptSig,
  FlipScriptSigByte {
    byte_idx: u16,
    mask: u8,
  },
  SetOutputValue(u64),
  SetOutputScript(Vec<u8>),
  DuplicateInput,
  NullifyOutpoint,
}

#[derive(Arbitrary, Debug)]
enum PofAttack {
  Honest { signing_input: u8 },
  AttackerSignsExtraUtxo,
  AttackerSignsChallenge,
  SwapUtxoFields,
  ConflictingWitnessAndNonWitnessUtxo,
  StripNonWitnessUtxo,
  WrongGlobalMessage { suffix: u8 },
  InvalidUtf8GlobalMessage,
  WrongVerifyMessage { suffix: u8 },
}

#[derive(Arbitrary, Debug)]
struct FullAndSimpleCase {
  spend_type: FuzzSpendType,
  victim_seed: u32,
  attacker_offset: u16,
  lock_time: u32,
  sequence: u32,
  signing_opts: FuzzSigningOptions,
  strategy: AttackStrategy,
  mutations: Vec<TxMutation>,
}

#[derive(Arbitrary, Debug)]
struct PofCase {
  challenge_type: FuzzSpendType,
  utxo1_type: FuzzSpendType,
  utxo2_type: Option<FuzzSpendType>,
  seed: u32,
  attacker_offset: u16,
  amount1: u64,
  amount2: u64,
  lock_time: u32,
  sequence: u32,
  signing_opts: FuzzSigningOptions,
  attack: PofAttack,
  mutate_input: u8,
  mutations: Vec<TxMutation>,
}

#[derive(Arbitrary, Debug)]
struct CustomTaprootLeafCase {
  seed: u32,
  leaf_version_byte: u8,
  sibling_leaves: u8,
  leaf_script: Vec<u8>,
  stack_items: Vec<Vec<u8>>,
  annex_tail: Option<Vec<u8>>,
  version: i32,
  lock_time: u32,
  sequence: u32,
}

#[derive(Arbitrary, Debug)]
enum FuzzScenario {
  FullAndSimple(FullAndSimpleCase),
  ProofOfFunds(PofCase),
  CustomTaprootLeaf(CustomTaprootLeafCase),
}

#[derive(Arbitrary, Debug)]
struct FuzzInput {
  message_bytes: Vec<u8>,
  scenario: FuzzScenario,
}

fuzz_target!(|input: FuzzInput| {
  let message = bounded_message(input.message_bytes);
  match input.scenario {
    FuzzScenario::FullAndSimple(case) => run_full_and_simple(&message, case),
    FuzzScenario::ProofOfFunds(case) => run_pof(&message, case),
    FuzzScenario::CustomTaprootLeaf(case) => run_custom_taproot_leaf(&message, case),
  }
});

fn bounded_message(mut raw: Vec<u8>) -> String {
  raw.truncate(64);
  String::from_utf8_lossy(&raw).into_owned()
}

fn pop_witness_item(witness: &mut Witness) {
  if !witness.is_empty() {
    let items: Vec<Vec<u8>> = witness.iter().map(|i| i.to_vec()).collect();
    *witness = Witness::from_slice(&items[..items.len() - 1]);
  }
}

fn flip_witness_byte(witness: &mut Witness, item_idx: u8, byte_idx: u16, mask: u8) {
  let mut items: Vec<Vec<u8>> = witness.iter().map(|i| i.to_vec()).collect();
  if items.is_empty() {
    return;
  }
  let idx = usize::from(item_idx) % items.len();
  if !items[idx].is_empty() {
    let b = usize::from(byte_idx) % items[idx].len();
    items[idx][b] ^= mask;
    *witness = Witness::from_slice(&items);
  }
}

fn append_script_sig(script_sig: &mut ScriptBuf, mut extra: Vec<u8>) {
  extra.truncate(MAX_BYTES);
  let mut raw = script_sig.to_bytes();
  raw.extend_from_slice(&extra);
  *script_sig = ScriptBuf::from_bytes(raw);
}

fn flip_script_sig_byte(script_sig: &mut ScriptBuf, byte_idx: u16, mask: u8) {
  let mut raw = script_sig.to_bytes();
  if !raw.is_empty() {
    let b = usize::from(byte_idx) % raw.len();
    raw[b] ^= mask;
    *script_sig = ScriptBuf::from_bytes(raw);
  }
}

fn apply_tx_mutations(tx: &mut Transaction, mutations: Vec<TxMutation>) {
  for mutation in mutations.into_iter().take(MAX_MUTATIONS) {
    match mutation {
      TxMutation::SetVersion(v) => tx.version = Version(v),
      TxMutation::SetLockTime(t) => tx.lock_time = LockTime::from_consensus(t),
      TxMutation::SetSequence(s) => {
        if let Some(input) = tx.input.first_mut() {
          input.sequence = Sequence(s);
        }
      }
      TxMutation::PushWitnessItem(mut item) => {
        item.truncate(MAX_BYTES);
        if let Some(input) = tx.input.first_mut() {
          input.witness.push(item);
        }
      }
      TxMutation::PopWitnessItem => {
        if let Some(input) = tx.input.first_mut() {
          pop_witness_item(&mut input.witness);
        }
      }
      TxMutation::FlipWitnessByte {
        item_idx,
        byte_idx,
        mask,
      } => {
        if let Some(input) = tx.input.first_mut() {
          flip_witness_byte(&mut input.witness, item_idx, byte_idx, mask);
        }
      }
      TxMutation::AppendScriptSig(extra) => {
        if let Some(input) = tx.input.first_mut() {
          append_script_sig(&mut input.script_sig, extra);
        }
      }
      TxMutation::ClearScriptSig => {
        if let Some(input) = tx.input.first_mut() {
          input.script_sig = ScriptBuf::new();
        }
      }
      TxMutation::FlipScriptSigByte { byte_idx, mask } => {
        if let Some(input) = tx.input.first_mut() {
          flip_script_sig_byte(&mut input.script_sig, byte_idx, mask);
        }
      }
      TxMutation::SetOutputValue(sat) => {
        if let Some(output) = tx.output.first_mut() {
          output.value = Amount::from_sat(sat);
        }
      }
      TxMutation::SetOutputScript(mut script) => {
        script.truncate(MAX_BYTES);
        if let Some(output) = tx.output.first_mut() {
          output.script_pubkey = ScriptBuf::from_bytes(script);
        }
      }
      TxMutation::DuplicateInput => {
        if let Some(first) = tx.input.first().cloned() {
          tx.input.push(first);
        }
      }
      TxMutation::NullifyOutpoint => {
        if let Some(input) = tx.input.first_mut() {
          input.previous_output = OutPoint::null();
        }
      }
    }
  }
}

fn apply_pof_mutations(psbt: &mut Psbt, target_input: u8, mutations: Vec<TxMutation>) {
  let idx = usize::from(target_input) % psbt.inputs.len();
  for mutation in mutations.into_iter().take(MAX_MUTATIONS) {
    match mutation {
      TxMutation::SetVersion(v) => psbt.unsigned_tx.version = Version(v),
      TxMutation::SetLockTime(t) => psbt.unsigned_tx.lock_time = LockTime::from_consensus(t),
      TxMutation::SetSequence(s) => psbt.unsigned_tx.input[idx].sequence = Sequence(s),
      TxMutation::PushWitnessItem(mut item) => {
        item.truncate(MAX_BYTES);
        psbt.inputs[idx]
          .final_script_witness
          .get_or_insert_with(Witness::new)
          .push(item);
      }
      TxMutation::PopWitnessItem => {
        if let Some(w) = psbt.inputs[idx].final_script_witness.as_mut() {
          pop_witness_item(w);
        }
      }
      TxMutation::FlipWitnessByte {
        item_idx,
        byte_idx,
        mask,
      } => {
        if let Some(w) = psbt.inputs[idx].final_script_witness.as_mut() {
          flip_witness_byte(w, item_idx, byte_idx, mask);
        }
      }
      TxMutation::AppendScriptSig(extra) => {
        let script_sig = psbt.inputs[idx]
          .final_script_sig
          .get_or_insert_with(ScriptBuf::new);
        append_script_sig(script_sig, extra);
      }
      TxMutation::ClearScriptSig => {
        psbt.inputs[idx].final_script_sig = None;
      }
      TxMutation::FlipScriptSigByte { byte_idx, mask } => {
        if let Some(script_sig) = psbt.inputs[idx].final_script_sig.as_mut() {
          flip_script_sig_byte(script_sig, byte_idx, mask);
        }
      }
      TxMutation::SetOutputValue(sat) => {
        psbt.unsigned_tx.output[0].value = Amount::from_sat(sat);
      }
      TxMutation::SetOutputScript(mut script) => {
        script.truncate(MAX_BYTES);
        psbt.unsigned_tx.output[0].script_pubkey = ScriptBuf::from_bytes(script);
      }
      TxMutation::DuplicateInput => {
        if let (Some(txin), Some(psbt_in)) = (
          psbt.unsigned_tx.input.first().cloned(),
          psbt.inputs.first().cloned(),
        ) {
          psbt.unsigned_tx.input.push(txin);
          psbt.inputs.push(psbt_in);
        }
      }
      TxMutation::NullifyOutpoint => {
        psbt.unsigned_tx.input[idx].previous_output = OutPoint::null();
      }
    }
  }
}

/// BIP-341 forbids `SIGHASH_SINGLE` when `input_index >= tx.output.len()`.
/// Map it to `SIGHASH_ALL` (preserving `ANYONECANPAY`) so generator signing never panics.
fn sanitize_pof_signing_opts(opts: &SigningOptions, input_index: usize) -> SigningOptions {
  let mut sanitized = opts.clone();
  if input_index >= 1 {
    sanitized.tap_sighash = match sanitized.tap_sighash {
      TapSighashType::Single => TapSighashType::All,
      TapSighashType::SinglePlusAnyoneCanPay => TapSighashType::AllPlusAnyoneCanPay,
      other => other,
    };
  }
  sanitized
}

/// Re-signs `psbt.inputs[input_index]` using `signer` against `prevouts` (optionally
/// substituting `signer`'s scriptPubKey when simulating an attacker self-signed spend).
fn resign_pof_input(
  psbt: &mut Psbt,
  prevouts: &[TxOut],
  input_index: usize,
  signer: &SpendTarget,
  substitute_script: bool,
  opts: &SigningOptions,
) {
  let mut tx = psbt.clone().extract_tx_unchecked_fee_rate();
  let mut signing_prevouts = prevouts.to_vec();
  if substitute_script {
    signing_prevouts[input_index].script_pubkey = signer.script_pubkey.clone();
  }
  let safe_opts = sanitize_pof_signing_opts(opts, input_index);
  sign_input_with_options(&mut tx, input_index, &signing_prevouts, signer, &safe_opts);
  psbt.inputs[input_index].final_script_sig = (!tx.input[input_index].script_sig.is_empty())
    .then(|| tx.input[input_index].script_sig.clone());
  psbt.inputs[input_index].final_script_witness =
    (!tx.input[input_index].witness.is_empty()).then(|| tx.input[input_index].witness.clone());
}

fn check_simple_proof(
  address: &bitcoin::Address,
  message: &str,
  to_spend_outputs: &[TxOut],
  witness: &Witness,
  is_forgery: bool,
  context: &str,
) {
  let addr_str = address.to_string();
  let simple_verdict = verify_simple(address, message, witness.clone());
  let simple_encoded = verify_simple_encoded(&addr_str, message, &encode_simple(witness));
  assert_verdict_parity(&simple_verdict, &simple_encoded, context);
  if is_forgery {
    assert!(
      !simple_verdict.is_valid(),
      "FORGERY ACCEPTED ({context}): {simple_verdict:?}"
    );
  }
  let (_, mut simple_to_sign) = build_unsigned_to_sign(address, message, LockParams::default());
  simple_to_sign.input[0].witness = witness.clone();
  assert_soundness(&simple_verdict, &simple_to_sign, to_spend_outputs, context);
}

fn run_full_and_simple(message: &str, case: FullAndSimpleCase) {
  let spend_type = case.spend_type.into_spend_type();
  let victim_seed = u64::from(case.victim_seed);
  let victim = SpendTarget::from_seed(spend_type, victim_seed);
  let attacker_seed = victim_seed.wrapping_add(u64::from(case.attacker_offset).max(1));
  let attacker = SpendTarget::from_seed(spend_type, attacker_seed);
  if victim.script_pubkey == attacker.script_pubkey {
    return;
  }

  let locks = LockParams {
    lock_time: LockTime::from_consensus(case.lock_time),
    sequence: Sequence(case.sequence),
  };
  let opts = case.signing_opts.into_options();
  let (to_spend, mut to_sign) = build_unsigned_to_sign(&victim.address, message, locks);

  let mut is_forgery = false;
  match case.strategy {
    AttackStrategy::Honest => {
      sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
    }
    AttackStrategy::UnrelatedKeyOnVictimScript => {
      sign_input_with_custom_keys(
        &mut to_sign,
        0,
        &to_spend.output,
        &victim,
        attacker.signing_keys(),
        &opts,
      );
      is_forgery = true;
    }
    AttackStrategy::AttackerSelfSignedScript => {
      let attacker_prevout = [TxOut {
        value: Amount::ZERO,
        script_pubkey: attacker.script_pubkey.clone(),
      }];
      sign_input_with_options(&mut to_sign, 0, &attacker_prevout, &attacker, &opts);
      is_forgery = true;
    }
    AttackStrategy::WrongMessage { suffix } => {
      let other_msg = format!("{message}-forged-{suffix}");
      to_sign = build_valid_full(&victim, &other_msg, locks);
      is_forgery = true;
    }
    AttackStrategy::WrongAddress => {
      to_sign = build_valid_full(&attacker, message, locks);
      is_forgery = true;
    }
    AttackStrategy::WrongPrevoutValue { sat } => {
      let fake_prevout = [TxOut {
        value: Amount::from_sat(sat.max(1)),
        script_pubkey: victim.script_pubkey.clone(),
      }];
      sign_input_with_options(&mut to_sign, 0, &fake_prevout, &victim, &opts);
      // Only segwit/taproot sighashes commit to prevout value.
      is_forgery = spend_type.is_witness();
    }
    AttackStrategy::MultisigBelowThreshold => {
      let m = usize::from(spend_type.threshold());
      if m >= 2 {
        sign_input_with_custom_keys(
          &mut to_sign,
          0,
          &to_spend.output,
          &victim,
          &victim.keys[..m - 1],
          &opts,
        );
        is_forgery = true;
      } else {
        sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
      }
    }
    AttackStrategy::MultisigOutOfOrder => {
      let m = usize::from(spend_type.threshold());
      if m >= 2 {
        let mut reversed = victim.keys[..m].to_vec();
        reversed.reverse();
        sign_input_with_custom_keys(&mut to_sign, 0, &to_spend.output, &victim, &reversed, &opts);
        is_forgery = true;
      } else {
        sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
      }
    }
    AttackStrategy::MultisigDuplicateKey => {
      let m = usize::from(spend_type.threshold());
      if m >= 2 {
        let dup = vec![victim.keys[0]; m];
        sign_input_with_custom_keys(&mut to_sign, 0, &to_spend.output, &victim, &dup, &opts);
        is_forgery = true;
      } else {
        sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
      }
    }
    AttackStrategy::UncommittedOpTrueScript => {
      let op_true = Builder::new().push_opcode(OP_PUSHNUM_1).into_script();
      match spend_type {
        SpendType::P2shMultisig { .. } | SpendType::P2shP2wpkh => {
          to_sign.input[0].script_sig = Builder::new()
            .push_slice(PushBytesBuf::try_from(op_true.to_bytes()).unwrap())
            .into_script();
          is_forgery = true;
        }
        SpendType::P2wshMultisig { .. } => {
          to_sign.input[0].witness = Witness::from_slice(&[op_true.as_bytes()]);
          is_forgery = true;
        }
        SpendType::P2shP2wshMultisig { .. } => {
          to_sign.input[0].script_sig = push_script_bytes(victim.redeem_script.as_ref().unwrap());
          to_sign.input[0].witness = Witness::from_slice(&[op_true.as_bytes()]);
          is_forgery = true;
        }
        _ => {
          sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
        }
      }
    }
    AttackStrategy::TaprootKeyPathWithWrongKey { use_leaf_key } => {
      if let Some(info) = victim.taproot_script.as_ref() {
        let secp = Secp256k1::new();
        let kp = if use_leaf_key {
          &info.leaf_keypair
        } else {
          &info.internal_keypair
        };
        let mut cache = SighashCache::new(&to_sign);
        let sighash = cache
          .taproot_signature_hash(
            0,
            &Prevouts::All(&to_spend.output),
            None,
            None,
            opts.tap_sighash,
          )
          .unwrap();
        let msg = Message::from_digest(sighash.to_byte_array());
        let sig = schnorr_sign_keypair_encoded(
          &secp,
          &msg,
          kp,
          opts.tap_sighash,
          opts.explicit_tap_default,
        );
        to_sign.input[0].witness = Witness::from_slice(&[sig]);
        is_forgery = true;
      } else {
        sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
      }
    }
    AttackStrategy::TaprootTamperedControlBlock {
      byte_idx,
      mask,
      truncate,
    } => {
      sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
      if matches!(spend_type, SpendType::P2trScriptPath { .. }) {
        let mut items: Vec<Vec<u8>> = to_sign.input[0]
          .witness
          .iter()
          .map(|i| i.to_vec())
          .collect();
        if truncate {
          items[2].pop();
          is_forgery = true;
        } else {
          let idx = usize::from(byte_idx) % items[2].len();
          items[2][idx] ^= mask | 1;
          // Guard against a subsequent FlipWitnessByte mutation undoing the exact bit flip.
          is_forgery = !case
            .mutations
            .iter()
            .take(MAX_MUTATIONS)
            .any(|m| matches!(m, TxMutation::FlipWitnessByte { .. }));
        }
        to_sign.input[0].witness = Witness::from_slice(&items);
      }
    }
    AttackStrategy::TaprootUncommittedLeaf => {
      if let Some(victim_info) = victim.taproot_script.as_ref() {
        let attacker_prevout = [TxOut {
          value: Amount::ZERO,
          script_pubkey: attacker.script_pubkey.clone(),
        }];
        sign_input_with_options(&mut to_sign, 0, &attacker_prevout, &attacker, &opts);
        let mut items: Vec<Vec<u8>> = to_sign.input[0]
          .witness
          .iter()
          .map(|i| i.to_vec())
          .collect();
        items[2] = victim_info.control_block.serialize();
        to_sign.input[0].witness = Witness::from_slice(&items);
        is_forgery = true;
      } else {
        sign_input_with_options(&mut to_sign, 0, &to_spend.output, &victim, &opts);
      }
    }
  }

  apply_tx_mutations(&mut to_sign, case.mutations);

  let addr_str = victim.address.to_string();
  let verdict = verify_full(&victim.address, message, to_sign.clone());
  let encoded = verify_full_encoded(&addr_str, message, &encode_full(&to_sign));
  assert_verdict_parity(&verdict, &encoded, "attacker_vs_kernel full");

  if is_forgery {
    assert!(!verdict.is_valid(), "FORGERY ACCEPTED (full): {verdict:?}");
  }
  assert_soundness(
    &verdict,
    &to_sign,
    &to_spend.output,
    "attacker_vs_kernel full",
  );

  if spend_type.supports_simple()
    && to_sign.input.len() == 1
    && to_sign.input[0].script_sig.is_empty()
  {
    check_simple_proof(
      &victim.address,
      message,
      &to_spend.output,
      &to_sign.input[0].witness,
      is_forgery,
      "attacker_vs_kernel simple",
    );
  }
}

fn run_pof(message: &str, case: PofCase) {
  let seed = u64::from(case.seed);
  let challenge_type = case.challenge_type.into_spend_type();
  let utxo1_type = case.utxo1_type.into_spend_type();
  let challenge = SpendTarget::from_seed(challenge_type, seed);
  let utxo1 = SpendTarget::from_seed(utxo1_type, seed.wrapping_add(11));
  let mut extra = vec![(
    utxo1.clone(),
    Amount::from_sat(case.amount1 % MAX_MONEY_SATS),
  )];
  if let Some(utxo2_type) = case.utxo2_type {
    let utxo2 = SpendTarget::from_seed(utxo2_type.into_spend_type(), seed.wrapping_add(22));
    extra.push((utxo2, Amount::from_sat(case.amount2 % MAX_MONEY_SATS)));
  }

  let locks = LockParams {
    lock_time: LockTime::from_consensus(case.lock_time),
    sequence: Sequence(case.sequence),
  };
  let opts = case.signing_opts.into_options();
  let pof = build_valid_pof(&challenge, message, &extra, locks, seed);
  let mut psbt = pof.psbt;
  let mut verify_message = message.to_owned();
  let mut is_forgery = false;

  let attacker_seed = seed.wrapping_add(u64::from(case.attacker_offset).max(1) + 100);
  match case.attack {
    PofAttack::Honest { signing_input } => {
      let idx = usize::from(signing_input) % psbt.inputs.len();
      let signer = if idx == 0 {
        &challenge
      } else {
        &extra[idx - 1].0
      };
      resign_pof_input(&mut psbt, &pof.prevouts, idx, signer, false, &opts);
    }
    PofAttack::AttackerSignsExtraUtxo => {
      let attacker = SpendTarget::from_seed(utxo1_type, attacker_seed);
      if attacker.script_pubkey != utxo1.script_pubkey {
        resign_pof_input(&mut psbt, &pof.prevouts, 1, &attacker, true, &opts);
        is_forgery = true;
      }
    }
    PofAttack::AttackerSignsChallenge => {
      let attacker = SpendTarget::from_seed(challenge_type, attacker_seed);
      if attacker.script_pubkey != challenge.script_pubkey {
        resign_pof_input(&mut psbt, &pof.prevouts, 0, &attacker, true, &opts);
        is_forgery = true;
      }
    }
    PofAttack::SwapUtxoFields => {
      if psbt.inputs.len() >= 3 {
        let in1_w = psbt.inputs[1].witness_utxo.clone();
        let in1_nw = psbt.inputs[1].non_witness_utxo.clone();
        psbt.inputs[1].witness_utxo = psbt.inputs[2].witness_utxo.clone();
        psbt.inputs[1].non_witness_utxo = psbt.inputs[2].non_witness_utxo.clone();
        psbt.inputs[2].witness_utxo = in1_w;
        psbt.inputs[2].non_witness_utxo = in1_nw;
        is_forgery = true;
      }
    }
    PofAttack::ConflictingWitnessAndNonWitnessUtxo => {
      let mut wrong = pof.prevouts[1].clone();
      wrong.value = Amount::from_sat(wrong.value.to_sat().wrapping_add(1));
      psbt.inputs[1].non_witness_utxo = Some(pof.funding_txs[1].clone());
      psbt.inputs[1].witness_utxo = Some(wrong);
      is_forgery = true;
    }
    PofAttack::StripNonWitnessUtxo => {
      if !utxo1_type.is_witness() {
        psbt.inputs[1].non_witness_utxo = None;
        psbt.inputs[1].witness_utxo = Some(pof.prevouts[1].clone());
        is_forgery = true;
      }
    }
    PofAttack::WrongGlobalMessage { suffix } => {
      psbt.unknown.insert(
        bitcoin::psbt::raw::Key {
          type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
          key: Vec::new(),
        },
        format!("{message}-bad-{suffix}").into_bytes(),
      );
      is_forgery = true;
    }
    PofAttack::InvalidUtf8GlobalMessage => {
      psbt.unknown.insert(
        bitcoin::psbt::raw::Key {
          type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
          key: Vec::new(),
        },
        vec![0xFF, 0xFE],
      );
      is_forgery = true;
    }
    PofAttack::WrongVerifyMessage { suffix } => {
      verify_message = format!("{message}-wrong-{suffix}");
      is_forgery = true;
    }
  }

  apply_pof_mutations(&mut psbt, case.mutate_input, case.mutations);

  let addr_str = challenge.address.to_string();
  let verdict = verify_pof(&challenge.address, &verify_message, psbt.clone());
  let encoded = verify_pof_encoded(&addr_str, &verify_message, &encode_pof(&psbt));
  assert_verdict_parity(&verdict, &encoded, "attacker_vs_kernel pof");

  if is_forgery {
    assert!(!verdict.is_valid(), "FORGERY ACCEPTED (pof): {verdict:?}");
  }

  let to_sign = psbt.clone().extract_tx_unchecked_fee_rate();
  if let Some(resolved_prevouts) = resolve_pof_prevouts(&challenge.address, &verify_message, &psbt)
  {
    assert_soundness(
      &verdict,
      &to_sign,
      &resolved_prevouts,
      "attacker_vs_kernel pof",
    );
  } else {
    assert!(
      !verdict.is_valid(),
      "SOUNDNESS VIOLATION (pof): bip322 accepted PSBT with unresolvable prevouts: {verdict:?}"
    );
  }
}

fn run_custom_taproot_leaf(message: &str, mut case: CustomTaprootLeafCase) {
  let Ok(leaf_version) = LeafVersion::from_consensus(case.leaf_version_byte & 0xfe) else {
    return;
  };
  case.leaf_script.truncate(MAX_BYTES);
  let script = ScriptBuf::from_bytes(case.leaf_script);
  let (address, control_block) = build_custom_taproot_leaf(
    u64::from(case.seed),
    script.clone(),
    leaf_version,
    case.sibling_leaves % 4,
  );
  let locks = LockParams {
    lock_time: LockTime::from_consensus(case.lock_time),
    sequence: Sequence(case.sequence),
  };
  let (to_spend, mut to_sign) = build_unsigned_to_sign(&address, message, locks);
  to_sign.version = Version(case.version);

  let mut witness = Witness::new();
  for mut item in case.stack_items.into_iter().take(8) {
    item.truncate(MAX_BYTES);
    witness.push(item);
  }
  witness.push(script.as_bytes());
  witness.push(control_block.serialize());
  if let Some(mut tail) = case.annex_tail {
    tail.truncate(32);
    let mut annex = Vec::with_capacity(1 + tail.len());
    annex.push(0x50);
    annex.extend_from_slice(&tail);
    witness.push(annex);
  }
  to_sign.input[0].witness = witness.clone();

  let addr_str = address.to_string();
  let verdict = verify_full(&address, message, to_sign.clone());
  let encoded = verify_full_encoded(&addr_str, message, &encode_full(&to_sign));
  assert_verdict_parity(&verdict, &encoded, "attacker_vs_kernel custom tapleaf full");
  assert_soundness(
    &verdict,
    &to_sign,
    &to_spend.output,
    "attacker_vs_kernel custom tapleaf full",
  );

  check_simple_proof(
    &address,
    message,
    &to_spend.output,
    &witness,
    false,
    "attacker_vs_kernel custom tapleaf simple",
  );
}
