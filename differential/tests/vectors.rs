//! Cross-checks the vendored official BIP-322 v2.2.0 test vectors in
//! `src/tests/vectors/*.json` against both `bip322` and `bitcoinkernel::verify(..., VERIFY_ALL)`.

use base64::engine::general_purpose;
use base64::Engine;
use bip322::{
  create_to_sign, create_to_spend, verify_full_encoded, verify_pof_encoded, verify_simple_encoded,
  LockParams, Verification, FULL_SIGNATURE_PREFIX, POF_SIGNATURE_PREFIX, SIMPLE_SIGNATURE_PREFIX,
};
use bip322_differential::oracle::{assert_differential, assert_soundness, resolve_pof_prevouts};
use bitcoin::consensus::encode;
use bitcoin::psbt::Psbt;
use bitcoin::{Address, Transaction, TxOut, Witness};
use serde::Deserialize;
use std::str::FromStr;

#[derive(Deserialize)]
struct BasicVectors {
  simple: Vec<MultiSigVector>,
  valid: Vec<SingleVector>,
  error: Vec<ErrorVector>,
}

#[derive(Deserialize)]
struct GeneratedVectors {
  simple: Vec<MultiSigVector>,
  full: Vec<FullVector>,
  proof_of_funds: Vec<MultiSigVector>,
}

#[derive(Deserialize)]
struct NegativeVectors {
  error: Vec<ErrorVector>,
}

#[derive(Deserialize)]
struct MultiSigVector {
  address: String,
  message: String,
  bip322_signatures: Vec<String>,
}

#[derive(Deserialize)]
struct FullVector {
  #[serde(rename = "type")]
  kind: String,
  address: String,
  message: String,
  bip322_signatures: Vec<String>,
}

#[derive(Deserialize)]
struct SingleVector {
  description: String,
  address: String,
  message: String,
  signature: String,
}

#[derive(Deserialize)]
struct ErrorVector {
  description: String,
  address: String,
  message: String,
  signature: String,
  expected_result: String,
}

fn verify_by_prefix(address: &Address, message: &str, signature: &str) -> Verification {
  if signature.starts_with(FULL_SIGNATURE_PREFIX) {
    verify_full_encoded(address, message, signature)
  } else if signature.starts_with(POF_SIGNATURE_PREFIX) {
    verify_pof_encoded(address, message, signature)
  } else {
    verify_simple_encoded(address, message, signature)
  }
}

/// Decodes a prefixed (or unprefixed simple) BIP-322 encoded proof into `(to_sign, prevouts)`
/// suitable for passing directly to `bitcoinkernel::verify`.
///
/// Returns `None` if the address, base64 payload, consensus encoding, or PoF prevouts cannot
/// be decoded (which is expected for malformed negative test vectors).
fn decode_for_kernel(
  address_str: &str,
  message: &str,
  signature: &str,
) -> Option<(Transaction, Vec<TxOut>)> {
  let address = Address::from_str(address_str).ok()?.assume_checked();
  let to_spend = create_to_spend(&address, message);

  if let Some(payload) = signature.strip_prefix(FULL_SIGNATURE_PREFIX) {
    let bytes = general_purpose::STANDARD.decode(payload).ok()?;
    let tx: Transaction = encode::deserialize(&bytes).ok()?;
    Some((tx, to_spend.output))
  } else if let Some(payload) = signature.strip_prefix(POF_SIGNATURE_PREFIX) {
    let bytes = general_purpose::STANDARD.decode(payload).ok()?;
    let psbt = Psbt::deserialize(&bytes).ok()?;
    let prevouts = resolve_pof_prevouts(&address, message, &psbt)?;
    let tx = psbt.extract_tx_unchecked_fee_rate();
    Some((tx, prevouts))
  } else {
    let payload = signature
      .strip_prefix(SIMPLE_SIGNATURE_PREFIX)
      .unwrap_or(signature);
    let bytes = general_purpose::STANDARD.decode(payload).ok()?;
    let witness: Witness = encode::deserialize(&bytes).ok()?;
    let tx = create_to_sign(&to_spend, Some(witness), LockParams::default())
      .ok()?
      .extract_tx()
      .ok()?;
    Some((tx, to_spend.output))
  }
}

#[test]
fn basic_vectors_vs_bitcoinkernel() {
  let vectors: BasicVectors = serde_json::from_str(include_str!(
    "../../src/tests/vectors/basic-test-vectors.json"
  ))
  .expect("parse basic-test-vectors.json");

  let mut valid_checked = 0usize;
  for entry in &vectors.simple {
    for sig in &entry.bip322_signatures {
      let verdict = verify_simple_encoded(
        &Address::from_str(&entry.address).unwrap().assume_checked(),
        &entry.message,
        sig,
      );
      let (tx, prevouts) = decode_for_kernel(&entry.address, &entry.message, sig)
        .expect("basic simple vector should decode");
      let kernel = assert_differential(&verdict, &tx, &prevouts, true, "basic simple vector");
      assert!(
        kernel.is_ok(),
        "kernel rejected basic simple vector: {kernel:?}"
      );
      assert!(
        verdict.is_valid(),
        "bip322 rejected basic simple vector: {verdict:?}"
      );
      valid_checked += 1;
    }
  }

  for entry in &vectors.valid {
    let addr = Address::from_str(&entry.address).unwrap().assume_checked();
    let verdict = verify_by_prefix(&addr, &entry.message, &entry.signature);
    let (tx, prevouts) = decode_for_kernel(&entry.address, &entry.message, &entry.signature)
      .unwrap_or_else(|| panic!("basic valid vector `{}` should decode", entry.description));
    let kernel = assert_differential(&verdict, &tx, &prevouts, true, &entry.description);
    assert!(
      kernel.is_ok(),
      "kernel rejected valid vector `{}`: {kernel:?}",
      entry.description
    );
    valid_checked += 1;
  }
  assert!(valid_checked >= 10, "expected >= 10 basic valid vectors");

  let mut error_kernel_checked = 0usize;
  for entry in &vectors.error {
    let addr = Address::from_str(&entry.address).unwrap().assume_checked();
    let verdict = verify_by_prefix(&addr, &entry.message, &entry.signature);
    assert!(
      !verdict.is_valid(),
      "basic error vector `{}` was falsely accepted: {verdict:?}",
      entry.description
    );
    if let Some((tx, prevouts)) =
      decode_for_kernel(&entry.address, &entry.message, &entry.signature)
    {
      let kernel = assert_soundness(&verdict, &tx, &prevouts, &entry.description);
      if entry.expected_result == "inconclusive" && kernel.is_ok() {
        assert!(
          verdict.is_inconclusive(),
          "basic inconclusive vector `{}` passed kernel but got {verdict:?}",
          entry.description
        );
      }
      error_kernel_checked += 1;
    }
  }
  assert!(
    error_kernel_checked > 0,
    "expected decodable basic error vectors to be exercised against bitcoinkernel"
  );
}

#[test]
fn generated_valid_vectors_vs_bitcoinkernel() {
  let vectors: GeneratedVectors = serde_json::from_str(include_str!(
    "../../src/tests/vectors/generated-test-vectors.json"
  ))
  .expect("parse generated-test-vectors.json");

  let mut checked = 0usize;

  for entry in &vectors.simple {
    for sig in &entry.bip322_signatures {
      let verdict = verify_simple_encoded(
        &Address::from_str(&entry.address).unwrap().assume_checked(),
        &entry.message,
        sig,
      );
      let (tx, prevouts) = decode_for_kernel(&entry.address, &entry.message, sig)
        .expect("generated simple vector should decode");
      let kernel = assert_differential(&verdict, &tx, &prevouts, true, "generated simple vector");
      assert!(
        kernel.is_ok(),
        "kernel rejected generated simple vector: {kernel:?}"
      );
      assert!(
        verdict.is_valid(),
        "bip322 rejected generated simple vector: {verdict:?}"
      );
      checked += 1;
    }
  }

  for entry in &vectors.full {
    for sig in &entry.bip322_signatures {
      let verdict = verify_full_encoded(
        &Address::from_str(&entry.address).unwrap().assume_checked(),
        &entry.message,
        sig,
      );
      let (tx, prevouts) = decode_for_kernel(&entry.address, &entry.message, sig)
        .unwrap_or_else(|| panic!("generated full vector `{}` should decode", entry.kind));
      let kernel = assert_differential(&verdict, &tx, &prevouts, true, &entry.kind);
      assert!(
        kernel.is_ok(),
        "kernel rejected generated full vector `{}`: {kernel:?}",
        entry.kind
      );
      checked += 1;
    }
  }

  for entry in &vectors.proof_of_funds {
    for sig in &entry.bip322_signatures {
      let verdict = verify_pof_encoded(
        &Address::from_str(&entry.address).unwrap().assume_checked(),
        &entry.message,
        sig,
      );
      let (tx, prevouts) = decode_for_kernel(&entry.address, &entry.message, sig)
        .expect("generated PoF vector should decode");
      let kernel = assert_differential(&verdict, &tx, &prevouts, true, "generated PoF vector");
      assert!(
        kernel.is_ok(),
        "kernel rejected generated PoF vector: {kernel:?}"
      );
      assert!(
        verdict.is_valid(),
        "bip322 rejected generated PoF vector: {verdict:?}"
      );
      checked += 1;
    }
  }

  assert!(checked >= 15, "expected >= 15 generated valid vectors");
}

#[test]
fn generated_negative_vectors_vs_bitcoinkernel() {
  let vectors: NegativeVectors = serde_json::from_str(include_str!(
    "../../src/tests/vectors/generated-negative-test-vectors.json"
  ))
  .expect("parse generated-negative-test-vectors.json");

  let mut kernel_checked = 0usize;
  let mut kernel_rejected = 0usize;
  let mut strict_only_rejected = 0usize;

  for entry in &vectors.error {
    let addr = Address::from_str(&entry.address).unwrap().assume_checked();
    let verdict = verify_by_prefix(&addr, &entry.message, &entry.signature);
    assert!(
      !verdict.is_valid(),
      "negative vector `{}` was falsely accepted: {verdict:?}",
      entry.description
    );

    if let Some((tx, prevouts)) =
      decode_for_kernel(&entry.address, &entry.message, &entry.signature)
    {
      let kernel = assert_soundness(&verdict, &tx, &prevouts, &entry.description);
      kernel_checked += 1;
      if !kernel.is_ok() {
        kernel_rejected += 1;
      } else if verdict.is_invalid() {
        // Proof passed consensus VERIFY_ALL but failed BIP-322's stricter rules
        // (e.g., SIGHASH_NONE/SINGLE, LOW_S, MINIMALDATA, OP_CODESEPARATOR, tx structure).
        strict_only_rejected += 1;
      } else if entry.expected_result == "inconclusive" {
        assert!(
          verdict.is_inconclusive(),
          "negative vector `{}` passed kernel and expected inconclusive, got {verdict:?}",
          entry.description
        );
      }
    }
  }

  assert!(
    kernel_checked >= 20,
    "expected >= 20 decodable negative vectors checked against kernel, got {kernel_checked}"
  );
  assert!(
    kernel_rejected > 0,
    "expected at least some negative vectors to fail bitcoinkernel consensus"
  );
  assert!(
    strict_only_rejected > 0,
    "expected at least some negative vectors to exercise BIP-322 stricter rules beyond VERIFY_ALL"
  );
}
