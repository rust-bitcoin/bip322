use super::fixtures::*;
use super::*;
use crate::compat::{self, DetectedVariant};

const XVERSE_P2SH_ADDRESS: &str = "3L1h99dovCEBpWR5WxYnnpjQbA2gqTmMdY";
const XVERSE_P2SH_SIMPLE_WITNESS: &str =
  "AkcwRAIgftxN+awUPJMnz+eYHTWjWbAU1f2wiEuKDUp3a3RfyXoCIFEq/kYZ4zHMzxZQ66Tpm2MCAQ6ium54Hu53LeaW/QNlASED40LL6vwbWvyDmQPWBXlvPfrioNoA9teQlW54HJ2IJrc=";

/// Signs `message` as a raw BIP-137 65-byte signature using `base` (27, 31, 35, or 39).
fn bip137_signature(private_key: &PrivateKey, base: u8, message: &[u8]) -> [u8; 65] {
  let secp = Secp256k1::new();
  let hash = crate::message::signed_msg_hash_bytes(message);
  let msg = Message::from_digest(hash.to_byte_array());
  let sig = secp.sign_ecdsa_recoverable(&msg, &private_key.inner);
  let (recid, compact) = sig.serialize_compact();
  let mut out = [0u8; 65];
  out[0] = base + recid.to_i32() as u8;
  out[1..].copy_from_slice(&compact);
  out
}

fn p2sh_p2wpkh_address(private_key: &PrivateKey) -> Address {
  let secp = Secp256k1::new();
  let pubkey = bitcoin::CompressedPublicKey::from_private_key(&secp, private_key).unwrap();
  Address::p2shwpkh(&pubkey, bitcoin::Network::Bitcoin)
}

fn p2wpkh_address(private_key: &PrivateKey) -> Address {
  let secp = Secp256k1::new();
  let pubkey = bitcoin::CompressedPublicKey::from_private_key(&secp, private_key).unwrap();
  Address::p2wpkh(&pubkey, bitcoin::Network::Bitcoin)
}

#[test]
fn xverse_p2sh_simple_witness_upgrades_and_verifies() {
  let address = addr(XVERSE_P2SH_ADDRESS);

  // Strict verifiers reject non-standard simple proofs on P2SH per BIP-322 v2.2.0.
  assert!(matches!(
    verify_simple(&address, "hello", XVERSE_P2SH_SIMPLE_WITNESS),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
  assert!(matches!(
    verify(&address, "hello", XVERSE_P2SH_SIMPLE_WITNESS).0,
    Variant::Simple
  ));
  assert!(verify(&address, "hello", XVERSE_P2SH_SIMPLE_WITNESS)
    .1
    .is_invalid());

  // Opt-in compat verifier accepts it.
  assert_valid(compat::verify_p2sh_simple(
    &address,
    "hello",
    XVERSE_P2SH_SIMPLE_WITNESS,
  ));

  // Upgrade to a spec-compliant Full proof with canonical `ful` encoding.
  let proof =
    compat::upgrade_p2sh_simple_to_full(&address, "hello", XVERSE_P2SH_SIMPLE_WITNESS).unwrap();
  assert_eq!(proof.variant(), Variant::Full);
  let encoded = proof.to_string();
  assert!(encoded.starts_with(FULL_SIGNATURE_PREFIX));
  assert_valid(verify_full(&address, "hello", &encoded));

  // Re-parsing the canonical string identifies Full and verifies cleanly.
  let reparsed: Proof = encoded.parse().unwrap();
  assert_eq!(reparsed.variant(), Variant::Full);
  assert_valid(reparsed.verify(&address, "hello"));

  // Wrong message fails both verification and upgrade (upgrade verifies before returning Ok).
  assert!(compat::verify_p2sh_simple(&address, "wrong", XVERSE_P2SH_SIMPLE_WITNESS).is_invalid());
  assert!(matches!(
    compat::upgrade_p2sh_simple_to_full(&address, "wrong", XVERSE_P2SH_SIMPLE_WITNESS),
    Err(Error::SignatureInvalid { .. })
  ));

  // Structurally valid 2-item witness with matching pubkey but forged ECDSA signature
  // is rejected by both upgrade_p2sh_simple_to_full and upgrade_p2sh_simple_witness_to_full.
  let mut forged_raw = general_purpose::STANDARD
    .decode(XVERSE_P2SH_SIMPLE_WITNESS)
    .unwrap();
  let forged_witness = {
    let w = crate::verify::decode::witness_from_bytes(&forged_raw).unwrap();
    let mut sig = w[0].to_vec();
    sig[10] ^= 0xff;
    Witness::from_slice(&[sig.as_slice(), &w[1]])
  };
  forged_raw = bitcoin::consensus::serialize(&forged_witness);
  let forged_b64 = general_purpose::STANDARD.encode(&forged_raw);
  assert!(compat::upgrade_p2sh_simple_witness_to_full(&address, "hello", &forged_witness).is_err());
  assert!(compat::upgrade_p2sh_simple_to_full(&address, "hello", &forged_b64).is_err());
  assert!(compat::verify_p2sh_simple(&address, "hello", &forged_b64).is_invalid());
}

#[test]
fn p2sh_simple_upgrade_rejects_non_matching_and_non_p2sh_inputs() {
  let address = addr(XVERSE_P2SH_ADDRESS);
  let segwit = addr(SEGWIT_ADDRESS);

  // Native segwit addresses are never upgraded.
  assert!(matches!(
    compat::upgrade_p2sh_simple_to_full(&segwit, "hello", XVERSE_P2SH_SIMPLE_WITNESS,),
    Err(Error::UnsupportedAddress { .. })
  ));
  assert!(matches!(
    compat::upgrade_p2sh_simple_witness_to_full(&segwit, "hello", &Witness::new()),
    Err(Error::UnsupportedAddress { .. })
  ));

  // Empty / non-2-item witness is rejected.
  assert!(matches!(
    compat::verify_p2sh_simple_witness(&address, "hello", &Witness::new()),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // Valid encoding, but pubkey belongs to another key -> PublicKeyMismatch.
  let wrong_key = pk(WIF_PRIVATE_KEY);
  let mut wrong_witness = Witness::new();
  wrong_witness.push([0u8; 71]); // non-DER sig (won't verify anyway, but hash check runs first)
  wrong_witness.push(wrong_key.public_key(&Secp256k1::new()).to_bytes());
  assert!(matches!(
    compat::upgrade_p2sh_simple_witness_to_full(&address, "hello", &wrong_witness),
    Err(Error::PublicKeyMismatch)
  ));

  // Trailing garbage in encoding is rejected.
  let mut raw = general_purpose::STANDARD
    .decode(XVERSE_P2SH_SIMPLE_WITNESS)
    .unwrap();
  raw.push(0);
  let tampered = general_purpose::STANDARD.encode(raw);
  assert!(matches!(
    compat::upgrade_p2sh_simple_to_full(&address, "hello", &tampered),
    Err(Error::TrailingBytes)
  ));
}

#[test]
fn bip137_segwit_and_p2pkh_flags_verify_in_compat_and_not_strict_legacy() {
  let secp = Secp256k1::new();
  let key = pk(NESTED_SEGWIT_WIF_PRIVATE_KEY);
  let p2pkh = Address::p2pkh(
    bitcoin::CompressedPublicKey::from_private_key(&secp, &key).unwrap(),
    bitcoin::Network::Bitcoin,
  );
  let p2sh = p2sh_p2wpkh_address(&key);
  let p2wpkh = p2wpkh_address(&key);
  let taproot = addr(TAPROOT_ADDRESS);

  // Signs messages with `key` and `base` to observe recovery IDs 0 and 1
  // (libsecp256k1 never emits IDs 2 or 3 for ordinary signatures), running
  // `check` on each distinct flag.
  fn exercise_all_flags(key: &PrivateKey, base: u8, mut check: impl FnMut(u8, &[u8], &[u8])) {
    let secp = Secp256k1::new();
    let mut seen = [false; 2];
    for i in 0..64 {
      let msg = format!("bip137 test message {i}");
      let hash = crate::message::signed_msg_hash_bytes(msg.as_bytes());
      let rec =
        secp.sign_ecdsa_recoverable(&Message::from_digest(hash.to_byte_array()), &key.inner);
      let (recid, _) = rec.serialize_compact();
      let idx = recid.to_i32() as usize;
      assert!(idx < 2);
      if !seen[idx] {
        seen[idx] = true;
        let sig = bip137_signature(key, base, msg.as_bytes());
        assert_eq!(sig[0], base + idx as u8);
        check(sig[0], msg.as_bytes(), &sig);
      }
      if seen.iter().all(|s| *s) {
        break;
      }
    }
    assert!(seen.iter().all(|s| *s), "did not observe both recids");
  }

  // Compressed P2PKH (flags 31..34): valid in both strict legacy and compat.
  exercise_all_flags(&key, 31, |flag, msg, sig| {
    let b64 = general_purpose::STANDARD.encode(sig);
    assert!((31..=34).contains(&flag));
    assert_valid(verify_legacy(&p2pkh, msg, &b64));
    assert_valid(compat::verify_bip137(&p2pkh, msg, &b64));
    let (detected, verdict) = compat::verify(&p2pkh, msg, &b64);
    assert_eq!(detected, DetectedVariant::Standard(Variant::Legacy));
    assert!(detected.is_strict());
    assert_eq!(detected.variant(), Variant::Legacy);
    assert_valid(verdict);
  });

  // Uncompressed P2PKH (flags 27..30): valid for uncompressed P2PKH address.
  let mut uncompressed_key = key;
  uncompressed_key.compressed = false;
  let uncompressed_p2pkh = Address::from_script(
    &ScriptBuf::new_p2pkh(&uncompressed_key.public_key(&secp).pubkey_hash()),
    bitcoin::Network::Bitcoin,
  )
  .unwrap();
  exercise_all_flags(&uncompressed_key, 27, |_flag, msg, sig| {
    let b64 = general_purpose::STANDARD.encode(sig);
    assert_valid(compat::verify_bip137(&uncompressed_p2pkh, msg, &b64));
    assert_valid(verify_legacy(&uncompressed_p2pkh, msg, &b64));
    // Must not match a compressed P2PKH address for the same scalar key.
    assert!(compat::verify_bip137_bytes(&p2pkh, msg, sig).is_invalid());
  });

  // P2SH-P2WPKH (flags 35..38): accepted by compat, rejected by strict legacy.
  exercise_all_flags(&key, 35, |flag, msg, sig| {
    let b64 = general_purpose::STANDARD.encode(sig);
    assert!((35..=38).contains(&flag));
    assert!(verify_legacy(&p2sh, msg, &b64).is_invalid());
    assert!(compat::verify_bip137(&p2sh, msg, &b64).is_valid());
    assert!(compat::verify_bip137_bytes(&p2sh, msg, sig).is_valid());

    // Strict auto-verifier does not fall back to BIP-137 SegWit.
    assert!(verify(&p2sh, msg, &b64).1.is_invalid());

    // Compat auto-verifier reports the specific non-strict BIP-137 P2SH-P2WPKH format.
    let (detected, verdict) = compat::verify(&p2sh, msg, &b64);
    assert_eq!(detected, DetectedVariant::Bip137P2shP2wpkh);
    assert!(!detected.is_strict());
    assert_eq!(detected.variant(), Variant::Legacy);
    assert_valid(verdict);
  });

  // P2WPKH (flags 39..42): accepted by compat, rejected by strict legacy.
  exercise_all_flags(&key, 39, |flag, msg, sig| {
    let b64 = general_purpose::STANDARD.encode(sig);
    assert!((39..=42).contains(&flag));
    assert!(verify_legacy(&p2wpkh, msg, &b64).is_invalid());
    assert!(compat::verify_bip137(&p2wpkh, msg, &b64).is_valid());

    let (detected, verdict) = compat::verify(&p2wpkh, msg, &b64);
    assert_eq!(detected, DetectedVariant::Bip137P2wpkh);
    assert!(!detected.is_strict());
    assert_eq!(detected.variant(), Variant::Legacy);
    assert_valid(verdict);
  });

  // Cross-type header/address mismatches are all rejected.
  let sig35 = bip137_signature(&key, 35, b"m");
  assert!(compat::verify_bip137_bytes(&p2wpkh, b"m", &sig35).is_invalid());
  assert!(compat::verify_bip137_bytes(&p2pkh, b"m", &sig35).is_invalid());
  assert!(compat::verify_bip137_bytes(&taproot, b"m", &sig35).is_invalid());

  let sig39 = bip137_signature(&key, 39, b"m");
  assert!(compat::verify_bip137_bytes(&p2sh, b"m", &sig39).is_invalid());

  let sig31 = bip137_signature(&key, 31, b"m");
  assert!(compat::verify_bip137_bytes(&p2sh, b"m", &sig31).is_invalid());
  assert!(compat::verify_bip137_bytes(&p2wpkh, b"m", &sig31).is_invalid());

  // Out-of-range flags (including BIP-137's unused flag 43+ or <27) are rejected.
  for bad_flag in [0u8, 26, 43, 255] {
    let mut bad = bip137_signature(&key, 31, b"m");
    bad[0] = bad_flag;
    assert!(matches!(
      compat::verify_bip137_bytes(&p2pkh, b"m", &bad),
      Verification::Invalid(Error::InvalidRecoveryFlag { flag }) if flag == bad_flag
    ));
  }

  // Wrong length.
  assert!(matches!(
    compat::verify_bip137_bytes(&p2pkh, b"m", &[0u8; 64]),
    Verification::Invalid(Error::SignatureLength { length: 64, .. })
  ));

  // Wrong message and wrong signer fail.
  assert!(compat::verify_bip137_bytes(&p2sh, b"other message", &sig35).is_invalid());
  let other_key = pk(WIF_PRIVATE_KEY);
  let other_sig = bip137_signature(&other_key, 35, b"m");
  assert!(compat::verify_bip137_bytes(&p2sh, b"m", &other_sig).is_invalid());
}

#[test]
fn compat_verify_handles_all_four_families_and_edge_cases() {
  let segwit = addr(SEGWIT_ADDRESS);
  let legacy_addr = addr(LEGACY_ADDRESS);
  let xverse_p2sh = addr(XVERSE_P2SH_ADDRESS);

  // Standard simple, full, legacy all verify through compat::verify as strict.
  let simple = sign_simple(&segwit, "m", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();
  let (detected, verdict) = compat::verify(&segwit, "m", &simple);
  assert_eq!(detected, DetectedVariant::Standard(Variant::Simple));
  assert!(detected.is_strict());
  assert_valid(verdict);

  let full = sign_full(&segwit, "m", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();
  let (detected, verdict) = compat::verify(&segwit, "m", &full);
  assert_eq!(detected, DetectedVariant::Standard(Variant::Full));
  assert!(detected.is_strict());
  assert_valid(verdict);

  let legacy = sign_legacy(&legacy_addr, "m", &pk(WIF_PRIVATE_KEY))
    .unwrap()
    .to_string();
  let (detected, verdict) = compat::verify(&legacy_addr, "m", &legacy);
  assert_eq!(detected, DetectedVariant::Standard(Variant::Legacy));
  assert!(detected.is_strict());
  assert_valid(verdict);

  // Non-standard Xverse P2SH simple witness verifies via compat::verify as non-strict P2shSimple.
  let (detected, verdict) = compat::verify(&xverse_p2sh, "hello", XVERSE_P2SH_SIMPLE_WITNESS);
  assert_eq!(detected, DetectedVariant::P2shSimple);
  assert!(!detected.is_strict());
  assert_eq!(detected.variant(), Variant::Simple);
  assert_valid(verdict);

  // Explicit BIP-322 prefixes are rejected by compat::verify_p2sh_simple /
  // upgrade_p2sh_simple_to_full and verified strictly by compat::verify.
  let prefixed_smp = format!("smp{XVERSE_P2SH_SIMPLE_WITNESS}");
  let (prefixed_detected, prefixed_verdict) = compat::verify(&xverse_p2sh, "hello", &prefixed_smp);
  assert_eq!(
    prefixed_detected,
    DetectedVariant::Standard(Variant::Simple)
  );
  assert!(prefixed_detected.is_strict());
  assert!(prefixed_verdict.is_invalid());
  assert!(matches!(
    compat::upgrade_p2sh_simple_to_full(&xverse_p2sh, "hello", &prefixed_smp),
    Err(Error::SignatureVariantMismatch { .. })
  ));
  assert!(matches!(
    compat::verify_p2sh_simple(&xverse_p2sh, "hello", &prefixed_smp),
    Verification::Invalid(Error::SignatureVariantMismatch { .. })
  ));

  // Uncompressed public key in witness[1] is rejected cleanly.
  let mut uncomp_key = pk(NESTED_SEGWIT_WIF_PRIVATE_KEY);
  uncomp_key.compressed = false;
  let mut uncomp_witness = Witness::new();
  uncomp_witness.push([0u8; 71]);
  uncomp_witness.push(uncomp_key.public_key(&Secp256k1::new()).to_bytes());
  assert!(matches!(
    compat::upgrade_p2sh_simple_witness_to_full(&xverse_p2sh, "hello", &uncomp_witness),
    Err(Error::UncompressedPublicKey { .. })
  ));

  // Malformed Base64 on a P2SH address reports SignatureDecode, not SimpleFormatUnsupported.
  let (detected, verdict) = compat::verify(&xverse_p2sh, "hello", "not-base64!!!");
  assert_eq!(detected, DetectedVariant::Standard(Variant::Simple));
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::SignatureDecode { .. })
  ));

  // Large unprefixed witness (> 768 bytes) on P2SH falls through to Standard(Simple)
  // with SimpleFormatUnsupported rather than reporting P2shSimple.
  let huge_p2sh_witness = Witness::from_slice(&[vec![0xaa; 1000], vec![0xbb; 33]]);
  let huge_b64 =
    general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&huge_p2sh_witness));
  let (detected, verdict) = compat::verify(&xverse_p2sh, "hello", &huge_b64);
  assert_eq!(detected, DetectedVariant::Standard(Variant::Simple));
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));

  // DetectedVariant::as_str, Display, is_strict, and variant cover every variant consistently.
  for (detected, expected_str, strict, expected_variant) in [
    (
      DetectedVariant::Standard(Variant::Simple),
      "simple",
      true,
      Variant::Simple,
    ),
    (
      DetectedVariant::Standard(Variant::Full),
      "full",
      true,
      Variant::Full,
    ),
    (
      DetectedVariant::Standard(Variant::ProofOfFunds),
      "pof",
      true,
      Variant::ProofOfFunds,
    ),
    (
      DetectedVariant::Standard(Variant::Legacy),
      "legacy",
      true,
      Variant::Legacy,
    ),
    (
      DetectedVariant::P2shSimple,
      "p2sh-simple",
      false,
      Variant::Simple,
    ),
    (
      DetectedVariant::Bip137P2shP2wpkh,
      "bip137-p2sh-p2wpkh",
      false,
      Variant::Legacy,
    ),
    (
      DetectedVariant::Bip137P2wpkh,
      "bip137-p2wpkh",
      false,
      Variant::Legacy,
    ),
  ] {
    assert_eq!(detected.as_str(), expected_str);
    assert_eq!(detected.to_string(), expected_str);
    assert_eq!(detected.is_strict(), strict);
    assert_eq!(detected.variant(), expected_variant);
  }
}

#[test]
fn compat_bip137_and_p2sh_edge_cases() {
  let xverse_p2sh = addr(XVERSE_P2SH_ADDRESS);
  let nested_p2sh = addr(NESTED_SEGWIT_ADDRESS);
  let nested_key = pk(NESTED_SEGWIT_WIF_PRIVATE_KEY);
  let segwit = addr(SEGWIT_ADDRESS);
  let legacy_addr = addr(LEGACY_ADDRESS);

  // compat::verify_bip137 rejects explicit BIP-322 prefixes with normalized variant names,
  // oversized Base64, and invalid Base64.
  for (prefix, found_name) in [
    (SIMPLE_SIGNATURE_PREFIX, "simple"),
    (FULL_SIGNATURE_PREFIX, "full"),
    (POF_SIGNATURE_PREFIX, "pof"),
  ] {
    let prefixed = format!("{prefix}AAAA");
    assert!(matches!(
      compat::verify_bip137(&legacy_addr, "m", &prefixed),
      Verification::Invalid(Error::SignatureVariantMismatch { expected, found })
        if expected == "legacy" && found == found_name
    ));
  }
  assert!(matches!(
    compat::verify_bip137(&legacy_addr, "m", &"A".repeat(MAX_LEGACY_ENCODED_SIZE + 4)),
    Verification::Invalid(Error::EncodedSignatureTooLong { .. })
  ));
  assert!(matches!(
    compat::verify_bip137(&legacy_addr, "m", "not-base64!!!"),
    Verification::Invalid(Error::SignatureDecode { .. })
  ));

  // Valid BIP-137 recovery flags with unrecoverable all-zero compact ECDSA bytes -> LegacyRecover.
  let mut zero_35 = [0u8; 65];
  zero_35[0] = 35;
  assert!(matches!(
    compat::verify_bip137_bytes(&nested_p2sh, "m", &zero_35),
    Verification::Invalid(Error::LegacyRecover { .. })
  ));
  let mut zero_39 = [0u8; 65];
  zero_39[0] = 39;
  assert!(matches!(
    compat::verify_bip137_bytes(&segwit, "m", &zero_39),
    Verification::Invalid(Error::LegacyRecover { .. })
  ));

  // Non-P2SH-P2WPKH P2SH addresses (P2SH multisig and P2SH-P2WSH) reject flags 35..=38.
  let sig35 = bip137_signature(&nested_key, 35, b"hello");
  for non_p2sh_p2wpkh in [
    addr(P2SH_MULTISIG_2OF2_ADDRESS),
    addr(P2SH_P2WSH_2OF2_ADDRESS),
  ] {
    assert!(matches!(
      compat::verify_bip137_bytes(&non_p2sh_p2wpkh, "hello", &sig35),
      Verification::Invalid(Error::PublicKeyMismatch)
    ));
  }

  // compat::try_verify_p2sh_simple_bytes: non-2-item witness and malformed
  // witness bytes return None so compat::verify reports Standard(Simple) with
  // SimpleFormatUnsupported rather than P2shSimple.
  let one_item_bytes = bitcoin::consensus::serialize(&Witness::from_slice(&[b"only-one"]));
  assert!(compat::try_verify_p2sh_simple_bytes(&xverse_p2sh, b"hello", &one_item_bytes).is_none());
  assert!(compat::try_verify_p2sh_simple_bytes(&xverse_p2sh, b"hello", &[0x02, 0x10]).is_none());
  let one_item_b64 = general_purpose::STANDARD.encode(&one_item_bytes);
  let (detected, verdict) = compat::verify(&xverse_p2sh, "hello", &one_item_b64);
  assert_eq!(detected, DetectedVariant::Standard(Variant::Simple));
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));

  // compat::verify_p2sh_simple: non-P2SH rejects before Base64/prefix decoding, while
  // P2SH checks prefix mismatch, oversized Base64, and invalid Base64.
  assert!(matches!(
    compat::verify_p2sh_simple(&segwit, "hello", "not-base64!!!"),
    Verification::Invalid(Error::UnsupportedAddress { .. })
  ));
  assert!(matches!(
    compat::upgrade_p2sh_simple_to_full(&segwit, "hello", "not-base64!!!"),
    Err(Error::UnsupportedAddress { .. })
  ));
  assert!(matches!(
    compat::verify_p2sh_simple(&xverse_p2sh, "hello", "smpAAAA"),
    Verification::Invalid(Error::SignatureVariantMismatch { expected, found })
      if expected == "unprefixed" && found == "simple"
  ));
  assert!(matches!(
    compat::verify_p2sh_simple(&xverse_p2sh, "hello", &"A".repeat(1028)),
    Verification::Invalid(Error::EncodedSignatureTooLong { .. })
  ));
  assert!(matches!(
    compat::verify_p2sh_simple(&xverse_p2sh, "hello", "not-base64!!!"),
    Verification::Invalid(Error::SignatureDecode { .. })
  ));

  // Exact MAX_P2SH_SIMPLE_DECODED_SIZE (768 decoded bytes / 1024 Base64 chars) boundary
  // passes the size guards in both compat::verify and compat::verify_p2sh_simple.
  let matching_pubkey = nested_key.public_key(&Secp256k1::new()).to_bytes();
  let exact_768_witness = Witness::from_slice(&[vec![0u8; 730], matching_pubkey.clone()]);
  let exact_768_bytes = bitcoin::consensus::serialize(&exact_768_witness);
  assert_eq!(exact_768_bytes.len(), 768);
  let exact_768_b64 = general_purpose::STANDARD.encode(&exact_768_bytes);
  assert_eq!(exact_768_b64.len(), 1024);
  assert!(matches!(
    compat::verify_p2sh_simple(&nested_p2sh, "hello", &exact_768_b64),
    Verification::Invalid(Error::InvalidWitness)
  ));
  let (detected, verdict) = compat::verify(&nested_p2sh, "hello", &exact_768_b64);
  assert_eq!(detected, DetectedVariant::P2shSimple);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::InvalidWitness)
  ));

  // Oversized typed 2-item witness with a matching compressed pubkey fails weight validation.
  let mut oversized_witness = Witness::new();
  oversized_witness.push(vec![0u8; MAX_ENCODING_SIZE]);
  oversized_witness.push(matching_pubkey);
  assert!(matches!(
    compat::upgrade_p2sh_simple_witness_to_full(&nested_p2sh, "oversized", &oversized_witness),
    Err(Error::ToSignInvalid)
  ));

  // compat::verify handles unprefixed Full and unprefixed PoF on P2SH addresses.
  let full_p2sh = sign_full(&nested_p2sh, "p2sh full", &[nested_key], None).unwrap();
  let (detected, verdict) =
    compat::verify(&nested_p2sh, "p2sh full", &full_p2sh.to_unprefixed_base64());
  assert_eq!(detected, DetectedVariant::Standard(Variant::Full));
  assert!(detected.is_strict());
  assert_valid(verdict);

  let proof_input = pof_p2tr_proof_input();
  let pof_p2sh = sign_pof(
    &nested_p2sh,
    "p2sh pof",
    &[nested_key],
    None,
    std::slice::from_ref(&proof_input),
  )
  .unwrap();
  let pof_unprefixed = pof_p2sh.to_unprefixed_base64();
  let (detected, verdict) = compat::verify(&nested_p2sh, "p2sh pof", &pof_unprefixed);
  assert_eq!(detected, DetectedVariant::Standard(Variant::ProofOfFunds));
  assert!(detected.is_strict());
  assert_valid(verdict);

  // compat::verify_detailed surfaces claimed UTXOs for valid PoF without re-decoding,
  // and leaves claimed_utxos empty for invalid PoF or non-PoF proofs.
  let report = compat::verify_detailed(&nested_p2sh, "p2sh pof", &pof_unprefixed);
  assert_eq!(
    report.variant,
    DetectedVariant::Standard(Variant::ProofOfFunds)
  );
  assert_valid(report.verification);
  assert_eq!(
    report.claimed_utxos,
    vec![ClaimedUtxo {
      outpoint: proof_input.outpoint,
      prevout: proof_input.prevout,
    }]
  );

  let bad_pof = compat::verify_detailed(&nested_p2sh, "wrong message", &pof_unprefixed);
  assert_eq!(
    bad_pof.variant,
    DetectedVariant::Standard(Variant::ProofOfFunds)
  );
  assert!(bad_pof.verification.is_invalid());
  assert!(bad_pof.claimed_utxos.is_empty());

  let compat_report = compat::verify_detailed(&xverse_p2sh, "hello", XVERSE_P2SH_SIMPLE_WITNESS);
  assert_eq!(compat_report.variant, DetectedVariant::P2shSimple);
  assert!(!compat_report.variant.is_strict());
  assert_valid(compat_report.verification);
  assert!(compat_report.claimed_utxos.is_empty());
}
