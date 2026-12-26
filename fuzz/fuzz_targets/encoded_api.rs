#![no_main]

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bip322::preflight::{self, Check, MAX_ENCODING_SIZE, MAX_WITNESS_ITEMS};
use bip322::{
  verify_full, verify_full_encoded, verify_legacy, verify_legacy_encoded, verify_pof,
  verify_pof_encoded, verify_simple, verify_simple_encoded, FULL_SIGNATURE_PREFIX,
  MAX_POF_DECODED_SIZE, POF_SIGNATURE_PREFIX, SIMPLE_SIGNATURE_PREFIX,
};
use bip322_differential::generators::{SpendTarget, SpendType};
use bip322_differential::oracle::assert_verdict_parity;
use bitcoin::consensus::Decodable;
use bitcoin::psbt::Psbt;
use bitcoin::sign_message::MessageSignature;
use bitcoin::{Address, Network, Transaction, Witness, WitnessProgram, WitnessVersion};
use libfuzzer_sys::fuzz_target;
use std::str::FromStr;
use std::sync::OnceLock;

/// Valid addresses spanning every script family so the fuzzer can reach decoding and
/// verification even without guessing valid base58check/bech32 checksums.
fn valid_addresses() -> &'static [String] {
  static ADDRESSES: OnceLock<Vec<String>> = OnceLock::new();
  ADDRESSES.get_or_init(|| {
    let future_v2 = Address::from_witness_program(
      WitnessProgram::new(WitnessVersion::V2, &[0x42u8; 32]).unwrap(),
      Network::Bitcoin,
    )
    .to_string();
    vec![
      SpendTarget::from_seed(SpendType::P2pkh, 1)
        .address
        .to_string(),
      SpendTarget::from_seed(SpendType::P2shP2wpkh, 2)
        .address
        .to_string(),
      SpendTarget::from_seed(SpendType::P2wpkhCompressed, 3)
        .address
        .to_string(),
      SpendTarget::from_seed(SpendType::P2wshMultisig { m: 2, n: 2 }, 4)
        .address
        .to_string(),
      SpendTarget::from_seed(SpendType::P2trKeyPath, 5)
        .address
        .to_string(),
      future_v2,
    ]
  })
}

fuzz_target!(|data: &[u8]| {
  let Some((&header, rest)) = data.split_first() else {
    check_all("", "", "", "", "", "");
    return;
  };

  let addrs = valid_addresses();
  match header % 4 {
    // Raw 3-way split on NUL: fuzzes address parsing, prefixes, base64, and UTF-8.
    0 => {
      let mut parts = rest.splitn(3, |&b| b == 0);
      let addr = String::from_utf8_lossy(parts.next().unwrap_or_default());
      let msg = String::from_utf8_lossy(parts.next().unwrap_or_default());
      let payload = String::from_utf8_lossy(parts.next().unwrap_or_default());
      check_all(&addr, &msg, &payload, &payload, &payload, &payload);
    }
    // Valid address + arbitrary UTF-8 message and text payload.
    1 => {
      let addr = &addrs[usize::from(header >> 2) % addrs.len()];
      let mut parts = rest.splitn(2, |&b| b == 0);
      let msg = String::from_utf8_lossy(parts.next().unwrap_or_default());
      let payload = String::from_utf8_lossy(parts.next().unwrap_or_default());
      check_all(addr, &msg, &payload, &payload, &payload, &payload);
    }
    // Valid address + prefixed Base64 encoding of arbitrary binary bytes.
    2 => {
      let addr = &addrs[usize::from(header >> 2) % addrs.len()];
      let mut parts = rest.splitn(2, |&b| b == 0);
      let msg = String::from_utf8_lossy(parts.next().unwrap_or_default());
      let raw = parts.next().unwrap_or_default();
      let b64 = STANDARD.encode(raw);
      let smp = format!("{SIMPLE_SIGNATURE_PREFIX}{b64}");
      let ful = format!("{FULL_SIGNATURE_PREFIX}{b64}");
      let pof = format!("{POF_SIGNATURE_PREFIX}{b64}");
      check_all(addr, &msg, &smp, &ful, &pof, &b64);
    }
    // Valid address + unprefixed Base64 encoding of arbitrary binary bytes.
    _ => {
      let addr = &addrs[usize::from(header >> 2) % addrs.len()];
      let mut parts = rest.splitn(2, |&b| b == 0);
      let msg = String::from_utf8_lossy(parts.next().unwrap_or_default());
      let raw = parts.next().unwrap_or_default();
      let b64 = STANDARD.encode(raw);
      check_all(addr, &msg, &b64, &b64, &b64, &b64);
    }
  }
});

fn check_all(
  addr_str: &str,
  message: &str,
  simple_payload: &str,
  full_payload: &str,
  pof_payload: &str,
  legacy_payload: &str,
) {
  let parsed_addr = Address::from_str(addr_str)
    .ok()
    .map(Address::assume_checked);

  // 1. Simple
  let simple_encoded = verify_simple_encoded(addr_str, message, simple_payload);
  if let (Some(addr), Some(bytes)) = (
    parsed_addr.as_ref(),
    decode_prefixed_base64(simple_payload, SIMPLE_SIGNATURE_PREFIX, MAX_ENCODING_SIZE),
  ) {
    if preflight::witness_with_limit(&bytes, Some(MAX_WITNESS_ITEMS)) == Check::Valid(()) {
      let mut reader = bytes.as_slice();
      if let Ok(witness) = Witness::consensus_decode_from_finite_reader(&mut reader) {
        if reader.is_empty() {
          let typed = verify_simple(addr, message, witness);
          assert_verdict_parity(&typed, &simple_encoded, "encoded_api simple");
        }
      }
    }
  }

  // 2. Full
  let full_encoded = verify_full_encoded(addr_str, message, full_payload);
  if let (Some(addr), Some(bytes)) = (
    parsed_addr.as_ref(),
    decode_prefixed_base64(full_payload, FULL_SIGNATURE_PREFIX, MAX_ENCODING_SIZE),
  ) {
    if preflight::transaction_with_limit(&bytes, Some(MAX_WITNESS_ITEMS)) == Check::Valid(()) {
      let mut reader = bytes.as_slice();
      if let Ok(to_sign) = Transaction::consensus_decode_from_finite_reader(&mut reader) {
        if reader.is_empty() {
          let typed = verify_full(addr, message, to_sign);
          assert_verdict_parity(&typed, &full_encoded, "encoded_api full");
        }
      }
    }
  }

  // 3. Proof of Funds
  let pof_encoded = verify_pof_encoded(addr_str, message, pof_payload);
  if let (Some(addr), Some(bytes)) = (
    parsed_addr.as_ref(),
    decode_prefixed_base64(pof_payload, POF_SIGNATURE_PREFIX, MAX_POF_DECODED_SIZE),
  ) {
    if matches!(preflight::psbt(&bytes), Check::Valid(_)) {
      let mut reader = bytes.as_slice();
      if let Ok(psbt) = Psbt::deserialize_from_reader(&mut reader) {
        if reader.is_empty() {
          let typed = verify_pof(addr, message, psbt);
          assert_verdict_parity(&typed, &pof_encoded, "encoded_api pof");
        }
      }
    }
  }

  // 4. Legacy (BIP-137)
  let legacy_encoded = verify_legacy_encoded(addr_str, message, legacy_payload);
  if let Some(addr) = parsed_addr.as_ref() {
    if let Ok(bytes) = STANDARD.decode(legacy_payload) {
      if bytes.len() == 65 && (27..=34).contains(&bytes[0]) {
        if let Ok(sig) = MessageSignature::from_slice(&bytes) {
          let typed = verify_legacy(addr, message, sig);
          assert_eq!(
            legacy_encoded.is_ok(),
            typed.is_ok(),
            "encoded_api legacy parity mismatch: typed={typed:?}, encoded={legacy_encoded:?}"
          );
        }
      }
    }
  }
}

/// Mirrors `bip322`'s variant prefix stripping and Base64 decoding.
/// Returns `None` if the payload carries a mismatched variant prefix, fails Base64 decoding,
/// or exceeds `max_decoded_bytes`.
fn decode_prefixed_base64(
  payload: &str,
  expected: &str,
  max_decoded_bytes: usize,
) -> Option<Vec<u8>> {
  let mut stripped = payload;
  for prefix in [
    SIMPLE_SIGNATURE_PREFIX,
    FULL_SIGNATURE_PREFIX,
    POF_SIGNATURE_PREFIX,
  ] {
    if let Some(rest) = payload.strip_prefix(prefix) {
      if prefix != expected {
        return None;
      }
      stripped = rest;
      break;
    }
  }
  let bytes = STANDARD.decode(stripped).ok()?;
  (bytes.len() <= max_decoded_bytes).then_some(bytes)
}
