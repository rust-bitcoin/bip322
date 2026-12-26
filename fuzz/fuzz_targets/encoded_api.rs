#![no_main]

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bip322::preflight::{self, Check, MAX_ENCODING_SIZE, MAX_WITNESS_ITEMS};
use bip322::{
  verify_full, verify_full_encoded, verify_legacy, verify_legacy_encoded, verify_pof,
  verify_pof_encoded, verify_simple, verify_simple_encoded, FULL_SIGNATURE_PREFIX,
  MAX_POF_DECODED_SIZE, MAX_PROOF_INPUTS, POF_SIGNATURE_PREFIX, SIMPLE_SIGNATURE_PREFIX,
};
use bip322_differential::generators::{SpendTarget, SpendType};
use bip322_differential::oracle::assert_verdict_parity;
use bitcoin::address::AddressData;
use bitcoin::consensus::Decodable;
use bitcoin::psbt::Psbt;
use bitcoin::sign_message::MessageSignature;
use bitcoin::{Address, Network, Transaction, Witness, WitnessProgram, WitnessVersion};
use libfuzzer_sys::fuzz_target;
use std::borrow::Cow;
use std::str::FromStr;
use std::sync::OnceLock;

const MAX_LEGACY_ENCODED_SIZE: usize = base64_length(65);

const fn base64_length(bytes: usize) -> usize {
  bytes.div_ceil(3) * 4
}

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

fn split_msg_and_payload(rest: &[u8]) -> (Cow<'_, str>, &[u8]) {
  let mut parts = rest.splitn(2, |&b| b == 0);
  let msg = String::from_utf8_lossy(parts.next().unwrap_or_default());
  let payload = parts.next().unwrap_or_default();
  (msg, payload)
}

fuzz_target!(|data: &[u8]| {
  let Some((&header, rest)) = data.split_first() else {
    check_all("", "", "", "", "", "");
    return;
  };

  let mode = header % 4;
  if mode == 0 {
    // Raw 3-way split on NUL: fuzzes address parsing, prefixes, base64, and UTF-8.
    let mut parts = rest.splitn(3, |&b| b == 0);
    let addr = String::from_utf8_lossy(parts.next().unwrap_or_default());
    let msg = String::from_utf8_lossy(parts.next().unwrap_or_default());
    let payload = String::from_utf8_lossy(parts.next().unwrap_or_default());
    check_all(&addr, &msg, &payload, &payload, &payload, &payload);
    return;
  }

  let addrs = valid_addresses();
  let addr = &addrs[usize::from(header >> 2) % addrs.len()];
  let (msg, raw) = split_msg_and_payload(rest);

  match mode {
    // Valid address + arbitrary UTF-8 message and text payload.
    1 => {
      let payload = String::from_utf8_lossy(raw);
      check_all(addr, &msg, &payload, &payload, &payload, &payload);
    }
    // Valid address + prefixed Base64 encoding of arbitrary binary bytes.
    2 => {
      let b64 = STANDARD.encode(raw);
      let smp = format!("{SIMPLE_SIGNATURE_PREFIX}{b64}");
      let ful = format!("{FULL_SIGNATURE_PREFIX}{b64}");
      let pof = format!("{POF_SIGNATURE_PREFIX}{b64}");
      check_all(addr, &msg, &smp, &ful, &pof, &b64);
    }
    // Valid address + unprefixed Base64 encoding of arbitrary binary bytes.
    _ => {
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
  let Some(addr) = Address::from_str(addr_str)
    .ok()
    .map(Address::assume_checked)
  else {
    // Address parsing is performed by the caller; encoded verifiers take &Address.
    return;
  };

  let simple_encoded = verify_simple_encoded(&addr, message, simple_payload);
  let full_encoded = verify_full_encoded(&addr, message, full_payload);
  let pof_encoded = verify_pof_encoded(&addr, message, pof_payload);
  let legacy_encoded = verify_legacy_encoded(&addr, message, legacy_payload);

  let is_v0 = addr.script_pubkey().witness_version() == Some(WitnessVersion::V0);
  check_simple(&addr, is_v0, message, simple_payload, &simple_encoded);
  check_full(&addr, is_v0, message, full_payload, &full_encoded);
  check_pof(&addr, message, pof_payload, &pof_encoded);
  check_legacy(&addr, message, legacy_payload, &legacy_encoded);

  // Smoke-check auto-detection and typed Proof parsing on untrusted strings.
  for s in [simple_payload, full_payload, pof_payload, legacy_payload] {
    let (_variant, _verdict) = bip322::verify_encoded(&addr, message, s);
    if let Ok(proof) = bip322::Proof::from_base64(s) {
      let _ = proof.verify(&addr, message);
      let _ = proof.to_string();
      let _ = proof.encode_unprefixed();
    }
    let (_c_variant, c_verdict) = bip322::compat::verify_encoded(&addr, message, s);
    let _ = c_verdict.is_valid();
    let _ = bip322::compat::verify_p2sh_simple_encoded(&addr, message, s).is_valid();
    let _ = bip322::compat::verify_bip137_encoded(&addr, message, s).is_valid();
  }
}

fn check_simple(
  addr: &Address,
  is_v0: bool,
  message: &str,
  payload: &str,
  encoded: &bip322::Verification,
) {
  if !matches!(addr.to_address_data(), AddressData::Segwit { .. }) {
    assert!(
      encoded.is_invalid(),
      "non-segwit simple proof must be Invalid: {encoded:?}"
    );
    return;
  }

  match decode_prefixed_base64(payload, SIMPLE_SIGNATURE_PREFIX, MAX_ENCODING_SIZE) {
    PayloadDecode::PrefixMismatch | PayloadDecode::Oversized | PayloadDecode::InvalidBase64 => {
      assert!(
        encoded.is_invalid(),
        "malformed simple must be Invalid: {encoded:?}"
      );
    }
    PayloadDecode::Ok(bytes) => {
      match preflight::witness_with_limit(&bytes, Some(MAX_WITNESS_ITEMS)) {
        Check::Malformed => assert!(encoded.is_invalid(), "malformed witness must be Invalid"),
        Check::OverLimit => assert_over_limit_verdict(is_v0, encoded, "simple"),
        Check::Valid(()) => {
          let mut reader = bytes.as_slice();
          match Witness::consensus_decode_from_finite_reader(&mut reader) {
            Ok(witness) if reader.is_empty() => {
              let typed = verify_simple(addr, message, &witness);
              assert_verdict_parity(&typed, encoded, "encoded_api simple");
            }
            _ => assert!(
              encoded.is_invalid(),
              "undecodable/trailing simple must be Invalid"
            ),
          }
        }
      }
    }
  }
}

fn check_full(
  addr: &Address,
  is_v0: bool,
  message: &str,
  payload: &str,
  encoded: &bip322::Verification,
) {
  match decode_prefixed_base64(payload, FULL_SIGNATURE_PREFIX, MAX_ENCODING_SIZE) {
    PayloadDecode::PrefixMismatch | PayloadDecode::Oversized | PayloadDecode::InvalidBase64 => {
      assert!(
        encoded.is_invalid(),
        "malformed full must be Invalid: {encoded:?}"
      );
    }
    PayloadDecode::Ok(bytes) => {
      match preflight::transaction_with_limit(&bytes, Some(MAX_WITNESS_ITEMS)) {
        Check::Malformed => assert!(encoded.is_invalid(), "malformed tx must be Invalid"),
        Check::OverLimit => assert_over_limit_verdict(is_v0, encoded, "full"),
        Check::Valid(()) => {
          let mut reader = bytes.as_slice();
          match Transaction::consensus_decode_from_finite_reader(&mut reader) {
            Ok(to_sign) if reader.is_empty() => {
              let typed = verify_full(addr, message, &to_sign);
              assert_verdict_parity(&typed, encoded, "encoded_api full");
            }
            _ => assert!(
              encoded.is_invalid(),
              "undecodable/trailing full must be Invalid"
            ),
          }
        }
      }
    }
  }
}

fn check_pof(addr: &Address, message: &str, payload: &str, encoded: &bip322::Verification) {
  match decode_prefixed_base64(payload, POF_SIGNATURE_PREFIX, MAX_POF_DECODED_SIZE) {
    PayloadDecode::PrefixMismatch | PayloadDecode::InvalidBase64 => {
      assert!(
        encoded.is_invalid(),
        "malformed pof must be Invalid: {encoded:?}"
      );
    }
    PayloadDecode::Oversized => {
      assert!(
        encoded.is_inconclusive(),
        "oversized pof must be Inconclusive: {encoded:?}"
      );
    }
    PayloadDecode::Ok(bytes) => match preflight::psbt(&bytes) {
      Check::Malformed => assert!(encoded.is_invalid(), "malformed psbt must be Invalid"),
      Check::OverLimit => {
        assert!(
          encoded.is_inconclusive(),
          "over-limit psbt must be Inconclusive"
        );
      }
      Check::Valid(shape) if shape.inputs > MAX_PROOF_INPUTS => {
        assert!(
          encoded.is_inconclusive(),
          "excessive pof inputs must be Inconclusive"
        );
      }
      Check::Valid(shape) if shape.outputs != 1 => {
        assert!(
          encoded.is_invalid(),
          "pof with outputs != 1 must be Invalid"
        );
      }
      Check::Valid(_) => {
        let mut reader = bytes.as_slice();
        match Psbt::deserialize_from_reader(&mut reader) {
          Ok(psbt) if reader.is_empty() => {
            let typed = verify_pof(addr, message, &psbt);
            assert_verdict_parity(&typed, encoded, "encoded_api pof");
          }
          _ => assert!(
            encoded.is_invalid(),
            "undecodable/trailing pof must be Invalid"
          ),
        }
      }
    },
  }
}

fn check_legacy(addr: &Address, message: &str, payload: &str, encoded: &bip322::Verification) {
  if payload.len() > MAX_LEGACY_ENCODED_SIZE {
    assert!(encoded.is_invalid(), "oversized legacy sig must be Invalid");
    return;
  }
  match STANDARD.decode(payload) {
    Ok(bytes) if bytes.len() == 65 && (27..=34).contains(&bytes[0]) => {
      match MessageSignature::from_slice(&bytes) {
        Ok(sig) => {
          let typed = verify_legacy(addr, message, &sig);
          assert_verdict_parity(&typed, encoded, "encoded_api legacy");
        }
        Err(_) => assert!(
          encoded.is_invalid(),
          "undecodable legacy sig must be Invalid"
        ),
      }
    }
    _ => assert!(encoded.is_invalid(), "malformed legacy sig must be Invalid"),
  }
}

fn assert_over_limit_verdict(is_v0: bool, encoded: &bip322::Verification, kind: &str) {
  if is_v0 {
    assert!(encoded.is_invalid(), "V0 over-limit {kind} must be Invalid");
  } else {
    assert!(
      encoded.is_inconclusive(),
      "non-V0 over-limit {kind} must be Inconclusive"
    );
  }
}

enum PayloadDecode {
  PrefixMismatch,
  Oversized,
  InvalidBase64,
  Ok(Vec<u8>),
}

/// Mirrors `bip322`'s variant prefix stripping, size bounds, and Base64 decoding.
fn decode_prefixed_base64(
  payload: &str,
  expected: &str,
  max_decoded_bytes: usize,
) -> PayloadDecode {
  let mut stripped = payload;
  for prefix in [
    SIMPLE_SIGNATURE_PREFIX,
    FULL_SIGNATURE_PREFIX,
    POF_SIGNATURE_PREFIX,
  ] {
    if let Some(rest) = payload.strip_prefix(prefix) {
      if prefix != expected {
        return PayloadDecode::PrefixMismatch;
      }
      stripped = rest;
      break;
    }
  }
  if stripped.len() > base64_length(max_decoded_bytes) {
    return PayloadDecode::Oversized;
  }
  let Ok(bytes) = STANDARD.decode(stripped) else {
    return PayloadDecode::InvalidBase64;
  };
  if bytes.len() > max_decoded_bytes {
    return PayloadDecode::Oversized;
  }
  PayloadDecode::Ok(bytes)
}
