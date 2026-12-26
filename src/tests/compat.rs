use super::fixtures::*;
use super::*;
use crate::compat;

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

  // Wrong message fails verification, and upgrading alone does not panic.
  assert!(compat::verify_p2sh_simple(&address, "wrong", XVERSE_P2SH_SIMPLE_WITNESS).is_invalid());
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
    let (variant, verdict) = compat::verify(&p2pkh, msg, &b64);
    assert_eq!(variant, Variant::Legacy);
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

    // Compat auto-verifier detects it as Legacy and verifies.
    let (variant, verdict) = compat::verify(&p2sh, msg, &b64);
    assert_eq!(variant, Variant::Legacy);
    assert_valid(verdict);
  });

  // P2WPKH (flags 39..42): accepted by compat, rejected by strict legacy.
  exercise_all_flags(&key, 39, |flag, msg, sig| {
    let b64 = general_purpose::STANDARD.encode(sig);
    assert!((39..=42).contains(&flag));
    assert!(verify_legacy(&p2wpkh, msg, &b64).is_invalid());
    assert!(compat::verify_bip137(&p2wpkh, msg, &b64).is_valid());

    let (variant, verdict) = compat::verify(&p2wpkh, msg, &b64);
    assert_eq!(variant, Variant::Legacy);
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

  // Standard simple, full, legacy all verify through compat::verify.
  let simple = sign_simple(&segwit, "m", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();
  assert_eq!(compat::verify(&segwit, "m", &simple).0, Variant::Simple);
  assert_valid(compat::verify(&segwit, "m", &simple).1);

  let full = sign_full(&segwit, "m", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();
  assert_eq!(compat::verify(&segwit, "m", &full).0, Variant::Full);
  assert_valid(compat::verify(&segwit, "m", &full).1);

  let legacy = sign_legacy(&legacy_addr, "m", &pk(WIF_PRIVATE_KEY))
    .unwrap()
    .to_string();
  assert_eq!(
    compat::verify(&legacy_addr, "m", &legacy).0,
    Variant::Legacy
  );
  assert_valid(compat::verify(&legacy_addr, "m", &legacy).1);

  // Non-standard Xverse P2SH simple witness verifies via compat::verify.
  let (variant, verdict) = compat::verify(&xverse_p2sh, "hello", XVERSE_P2SH_SIMPLE_WITNESS);
  assert_eq!(variant, Variant::Simple);
  assert_valid(verdict);

  // Explicit BIP-322 prefixes are rejected by compat::verify_p2sh_simple /
  // upgrade_p2sh_simple_to_full and verified strictly by compat::verify.
  let prefixed_smp = format!("smp{XVERSE_P2SH_SIMPLE_WITNESS}");
  assert!(compat::verify(&xverse_p2sh, "hello", &prefixed_smp)
    .1
    .is_invalid());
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
  let (variant, verdict) = compat::verify(&xverse_p2sh, "hello", "not-base64!!!");
  assert_eq!(variant, Variant::Simple);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::SignatureDecode { .. })
  ));

  // Large unprefixed witness (> 768 bytes) on P2SH is rejected without materializing.
  let huge_p2sh_witness = Witness::from_slice(&[vec![0xaa; 1000], vec![0xbb; 33]]);
  let huge_b64 =
    general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&huge_p2sh_witness));
  let (variant, verdict) = compat::verify(&xverse_p2sh, "hello", &huge_b64);
  assert_eq!(variant, Variant::Simple);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
}
