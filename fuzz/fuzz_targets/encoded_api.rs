#![no_main]

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bip322::preflight::{self, Check, MAX_ENCODING_SIZE, MAX_WITNESS_ITEMS};
use bip322::{
  verify_full, verify_legacy, verify_legacy_signature, verify_pof, verify_psbt, verify_simple,
  verify_transaction, verify_witness, FULL_SIGNATURE_PREFIX, MAX_POF_DECODED_SIZE,
  MAX_PROOF_INPUTS, POF_SIGNATURE_PREFIX, SIMPLE_SIGNATURE_PREFIX,
};
use bip322_differential::generators::{SpendTarget, SpendType};
use bip322_differential::oracle::assert_verdict_parity;
use bitcoin::address::AddressData;
use bitcoin::consensus::Decodable;
use bitcoin::psbt::Psbt;
use bitcoin::sign_message::MessageSignature;
use bitcoin::{Address, Network, Transaction, Witness, WitnessProgram, WitnessVersion};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

const MAX_LEGACY_ENCODED_SIZE: usize = base64_length(65);

const fn base64_length(bytes: usize) -> usize {
  bytes.div_ceil(3) * 4
}

/// Valid addresses spanning every script family so the fuzzer can reach decoding and
/// verification even without guessing valid base58check/bech32 checksums.
fn valid_addresses() -> &'static [Address] {
  static ADDRESSES: OnceLock<Vec<Address>> = OnceLock::new();
  ADDRESSES.get_or_init(|| {
    let future_v2 = Address::from_witness_program(
      WitnessProgram::new(WitnessVersion::V2, &[0x42u8; 32]).unwrap(),
      Network::Bitcoin,
    );
    vec![
      SpendTarget::from_seed(SpendType::P2pkh, 1).address,
      SpendTarget::from_seed(SpendType::P2shP2wpkh, 2).address,
      SpendTarget::from_seed(SpendType::P2wpkhCompressed, 3).address,
      SpendTarget::from_seed(SpendType::P2wshMultisig { m: 2, n: 2 }, 4).address,
      SpendTarget::from_seed(SpendType::P2trKeyPath, 5).address,
      future_v2,
    ]
  })
}

fn split_msg_and_payload(rest: &[u8]) -> (&[u8], &[u8]) {
  let mut parts = rest.splitn(2, |&b| b == 0);
  let msg = parts.next().unwrap_or_default();
  let payload = parts.next().unwrap_or_default();
  (msg, payload)
}

fuzz_target!(|data: &[u8]| {
  let Some((&header, rest)) = data.split_first() else {
    let addr = &valid_addresses()[0];
    check_all(addr, b"", "", "", "", "");
    return;
  };

  let addrs = valid_addresses();
  let addr = &addrs[usize::from(header >> 2) % addrs.len()];
  let mode = header % 4;
  let (msg, raw) = split_msg_and_payload(rest);

  match mode {
    // Valid address + arbitrary binary message and text payload.
    0 => {
      let payload = String::from_utf8_lossy(raw);
      check_all(addr, msg, &payload, &payload, &payload, &payload);
    }
    // Valid address + UTF-8 message and text payload.
    1 => {
      let msg_str = String::from_utf8_lossy(msg);
      let payload = String::from_utf8_lossy(raw);
      check_all(
        addr,
        msg_str.as_bytes(),
        &payload,
        &payload,
        &payload,
        &payload,
      );
    }
    // Valid address + prefixed Base64 encoding of arbitrary binary bytes.
    2 => {
      let b64 = STANDARD.encode(raw);
      let smp = format!("{SIMPLE_SIGNATURE_PREFIX}{b64}");
      let ful = format!("{FULL_SIGNATURE_PREFIX}{b64}");
      let pof = format!("{POF_SIGNATURE_PREFIX}{b64}");
      check_all(addr, msg, &smp, &ful, &pof, &b64);
    }
    // Valid address + unprefixed Base64 encoding of arbitrary binary bytes.
    _ => {
      let b64 = STANDARD.encode(raw);
      check_all(addr, msg, &b64, &b64, &b64, &b64);
    }
  }
});

fn check_all(
  addr: &Address,
  message: &[u8],
  simple_payload: &str,
  full_payload: &str,
  pof_payload: &str,
  legacy_payload: &str,
) {
  let simple_encoded = verify_simple(addr, message, simple_payload);
  let full_encoded = verify_full(addr, message, full_payload);
  let pof_encoded = verify_pof(addr, message, pof_payload);
  let legacy_encoded = verify_legacy(addr, message, legacy_payload);

  let is_v0 = addr.script_pubkey().witness_version() == Some(WitnessVersion::V0);
  check_simple(addr, is_v0, message, simple_payload, &simple_encoded);
  check_full(addr, is_v0, message, full_payload, &full_encoded);
  check_pof(addr, message, pof_payload, &pof_encoded);
  check_legacy(addr, message, legacy_payload, &legacy_encoded);

  // Check auto-detection, Proof round-trip, and compat parity invariants.
  let spk = addr.script_pubkey();
  let is_non_compat_addr = !spk.is_p2sh() && !spk.is_p2wpkh() && !spk.is_p2pkh();

  for s in [simple_payload, full_payload, pof_payload, legacy_payload] {
    let (variant, verdict) = bip322::verify(addr, message, s);
    let detailed = bip322::verify_detailed(addr, message, s);
    assert_eq!(
      detailed.variant, variant,
      "verify_detailed variant mismatch"
    );
    assert_verdict_parity(&verdict, &detailed.verification, "verify_detailed parity");
    if variant != bip322::Variant::ProofOfFunds || !verdict.is_valid() {
      assert!(
        detailed.claimed_utxos.is_empty(),
        "claimed_utxos must be empty unless valid PoF"
      );
    }

    let (c_variant, c_verdict) = bip322::compat::verify(addr, message, s);
    let c_detailed = bip322::compat::verify_detailed(addr, message, s);
    assert_eq!(
      c_detailed.variant, c_variant,
      "compat verify_detailed variant mismatch"
    );
    assert_verdict_parity(
      &c_verdict,
      &c_detailed.verification,
      "compat verify_detailed parity",
    );
    assert_eq!(
      c_variant.variant(),
      variant,
      "compat detected variant family must match strict verify"
    );

    // On non-compat addresses (P2TR, P2WSH, future witness versions), strict and
    // compat auto-detection must agree on both variant family and verdict for all payloads.
    if is_non_compat_addr {
      assert_verdict_parity(&verdict, &c_verdict, "non-compat address verdict parity");
    }

    // Explicit BIP-322 prefixes must match both strict and compat verifiers and remain strict.
    if s.starts_with(SIMPLE_SIGNATURE_PREFIX) {
      assert_eq!(variant, bip322::Variant::Simple);
      assert_eq!(
        c_variant,
        bip322::compat::DetectedVariant::Standard(bip322::Variant::Simple)
      );
      assert!(c_variant.is_strict());
      assert_verdict_parity(&verdict, &c_verdict, "compat smp prefix parity");
    } else if s.starts_with(FULL_SIGNATURE_PREFIX) {
      assert_eq!(variant, bip322::Variant::Full);
      assert_eq!(
        c_variant,
        bip322::compat::DetectedVariant::Standard(bip322::Variant::Full)
      );
      assert!(c_variant.is_strict());
      assert_verdict_parity(&verdict, &c_verdict, "compat ful prefix parity");
    } else if s.starts_with(POF_SIGNATURE_PREFIX) {
      assert_eq!(variant, bip322::Variant::ProofOfFunds);
      assert_eq!(
        c_variant,
        bip322::compat::DetectedVariant::Standard(bip322::Variant::ProofOfFunds)
      );
      assert!(c_variant.is_strict());
      assert_verdict_parity(&verdict, &c_verdict, "compat pof prefix parity");
    }

    if let Ok(proof) = bip322::Proof::from_base64(s) {
      assert_eq!(proof.variant(), variant, "Proof vs verify variant mismatch");
      let typed = proof.verify(addr, message);
      assert_verdict_parity(&typed, &verdict, "Proof::from_base64 vs verify parity");
      let claimed = proof.claimed_utxos();
      if proof.variant() != bip322::Variant::ProofOfFunds {
        assert!(
          claimed.as_ref().is_ok_and(Vec::is_empty),
          "non-PoF claimed_utxos must be Ok(empty): {claimed:?}"
        );
      } else if typed.is_valid() {
        let utxos = claimed.expect("valid PoF must resolve claimed_utxos");
        assert!(!utxos.is_empty(), "valid PoF must claim at least one UTXO");
        assert_eq!(
          detailed.claimed_utxos, utxos,
          "verify_detailed claimed_utxos must match Proof::claimed_utxos"
        );
        assert_eq!(
          c_detailed.claimed_utxos, utxos,
          "compat::verify_detailed claimed_utxos must match Proof::claimed_utxos"
        );
        let total = utxos
          .iter()
          .try_fold(bitcoin::Amount::ZERO, |acc, utxo| {
            acc.checked_add(utxo.prevout.value)
          })
          .expect("valid PoF total must not overflow");
        assert!(
          total <= bitcoin::Amount::MAX_MONEY,
          "valid PoF total must not exceed MAX_MONEY"
        );
      }
      let canonical = proof.to_string();
      assert_eq!(
        canonical.parse::<bip322::Proof>().ok(),
        Some(proof),
        "Proof canonical round-trip failed"
      );
    }

    let p2sh_direct = bip322::compat::verify_p2sh_simple(addr, message, s);
    let p2sh_upgraded = match bip322::compat::upgrade_p2sh_simple_to_full(addr, message, s) {
      Ok(proof) => {
        let verified = proof.verify(addr, message);
        assert!(
          verified.is_valid(),
          "upgrade_p2sh_simple_to_full must only return Ok for valid proofs"
        );
        verified
      }
      Err(err) => bip322::Verification::Invalid(err),
    };
    assert_verdict_parity(
      &p2sh_direct,
      &p2sh_upgraded,
      "compat verify_p2sh_simple vs upgrade parity",
    );

    let bip137 = bip322::compat::verify_bip137(addr, message, s);
    if spk.is_p2pkh() {
      let strict_legacy = verify_legacy(addr, message, s);
      assert_verdict_parity(&bip137, &strict_legacy, "compat bip137 vs legacy on P2PKH");
    }
  }
}

fn check_simple(
  addr: &Address,
  is_v0: bool,
  message: &[u8],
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
              let typed = verify_witness(addr, message, &witness);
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
  message: &[u8],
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
              let typed = verify_transaction(addr, message, &to_sign);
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

fn check_pof(addr: &Address, message: &[u8], payload: &str, encoded: &bip322::Verification) {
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
            let typed = verify_psbt(addr, message, &psbt);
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

fn check_legacy(addr: &Address, message: &[u8], payload: &str, encoded: &bip322::Verification) {
  if payload.starts_with(SIMPLE_SIGNATURE_PREFIX)
    || payload.starts_with(FULL_SIGNATURE_PREFIX)
    || payload.starts_with(POF_SIGNATURE_PREFIX)
  {
    assert!(
      encoded.is_invalid(),
      "BIP-322 prefixed legacy sig must be Invalid"
    );
    return;
  }
  if payload.len() > MAX_LEGACY_ENCODED_SIZE {
    assert!(encoded.is_invalid(), "oversized legacy sig must be Invalid");
    return;
  }
  match STANDARD.decode(payload) {
    Ok(bytes) if bytes.len() == 65 && (27..=34).contains(&bytes[0]) => {
      match MessageSignature::from_slice(&bytes) {
        Ok(sig) => {
          let typed = verify_legacy_signature(addr, message, &sig);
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
