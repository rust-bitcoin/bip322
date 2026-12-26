use super::fixtures::*;
use super::*;

#[test]
fn proof_roundtrips_all_variants_prefixed_and_unprefixed() {
  let segwit = addr(SEGWIT_ADDRESS);
  let legacy_addr = addr(LEGACY_ADDRESS);

  let simple_tx =
    Transaction::try_from(sign_full(&segwit, "hello", &[pk(WIF_PRIVATE_KEY)], None).unwrap())
      .unwrap();
  let simple_witness = simple_tx.input[0].witness.clone();
  let simple_proof = Proof::Simple(simple_witness.clone());
  assert_eq!(simple_proof.variant(), Variant::Simple);
  assert_eq!(simple_proof.variant().prefix(), Some("smp"));
  assert!(simple_proof.to_string().starts_with("smp"));
  assert_eq!(simple_proof.to_base64(), simple_proof.to_string());

  let unprefixed = simple_proof.encode_unprefixed();
  assert!(!unprefixed.starts_with("smp"));
  assert_eq!(
    Proof::from_base64(&simple_proof.to_string()).unwrap(),
    simple_proof
  );
  assert_eq!(
    Proof::from_base64(&unprefixed).unwrap(),
    simple_proof,
    "unprefixed witness should auto-detect as Simple"
  );
  assert_eq!(
    Proof::from_base64_for_variant(&unprefixed, Variant::Simple).unwrap(),
    simple_proof
  );
  assert_valid(simple_proof.verify(&segwit, "hello"));

  let full_proof = Proof::Full(simple_tx.clone());
  assert_eq!(full_proof.variant(), Variant::Full);
  assert!(full_proof.to_string().starts_with("ful"));
  assert_eq!(full_proof.to_string().parse::<Proof>().unwrap(), full_proof);
  assert_eq!(
    Proof::from_base64(&full_proof.encode_unprefixed()).unwrap(),
    full_proof,
    "unprefixed transaction should auto-detect as Full"
  );
  assert_valid(full_proof.verify(&segwit, "hello"));

  let pof_addr = addr(POF_P2TR_ADDRESS);
  let pof_psbt = Psbt::try_from(
    sign_pof(
      &pof_addr,
      POF_P2TR_MESSAGE,
      &[pk(POF_P2TR_CHALLENGE_KEY)],
      None,
      &[pof_p2tr_proof_input()],
    )
    .unwrap(),
  )
  .unwrap();
  let pof_proof = Proof::ProofOfFunds(pof_psbt);
  assert_eq!(pof_proof.variant(), Variant::ProofOfFunds);
  assert_eq!(pof_proof.variant().prefix(), Some("pof"));
  assert!(pof_proof.to_string().starts_with("pof"));
  assert_eq!(
    Proof::from_base64(&pof_proof.to_string()).unwrap(),
    pof_proof
  );
  assert_eq!(
    Proof::from_base64(&pof_proof.encode_unprefixed()).unwrap(),
    pof_proof,
    "unprefixed PSBT should auto-detect via magic bytes as ProofOfFunds"
  );
  assert_valid(pof_proof.verify(&pof_addr, POF_P2TR_MESSAGE));

  let legacy_sig =
    MessageSignature::try_from(sign_legacy(&legacy_addr, "hello", &pk(WIF_PRIVATE_KEY)).unwrap())
      .unwrap();
  let legacy_proof = Proof::Legacy(legacy_sig);
  assert_eq!(legacy_proof.variant(), Variant::Legacy);
  assert_eq!(legacy_proof.variant().prefix(), None);
  assert!(!legacy_proof.to_string().starts_with("smp"));
  assert_eq!(legacy_proof.to_string(), legacy_proof.encode_unprefixed());
  assert_eq!(
    Proof::from_base64(legacy_proof.to_base64().as_str()).unwrap(),
    legacy_proof
  );
  assert_valid(legacy_proof.verify(&legacy_addr, "hello"));

  // Type-safe conversions from typed signing functions into Proof.
  let from_witness: Proof = simple_witness.clone().into();
  assert_eq!(from_witness, simple_proof);
  let from_tx: Proof = simple_tx.clone().into();
  assert_eq!(from_tx, full_proof);
  let from_sig: Proof = legacy_sig.into();
  assert_eq!(from_sig, legacy_proof);
}

#[test]
fn proof_accessors_and_try_from_work_for_every_variant() {
  let segwit = addr(SEGWIT_ADDRESS);
  let legacy_addr = addr(LEGACY_ADDRESS);
  let pof_addr = addr(POF_P2TR_ADDRESS);

  let simple = sign_simple(&segwit, "hello", &[pk(WIF_PRIVATE_KEY)], None).unwrap();
  assert!(simple.as_witness().is_some());
  assert!(simple.as_transaction().is_none());
  assert!(simple.as_psbt().is_none());
  assert!(simple.as_legacy().is_none());
  let witness = Witness::try_from(simple.clone()).unwrap();
  assert_eq!(simple.as_witness(), Some(&witness));
  assert!(matches!(
    Transaction::try_from(simple),
    Err(Error::SignatureVariantMismatch { .. })
  ));

  let full = sign_full(&segwit, "hello", &[pk(WIF_PRIVATE_KEY)], None).unwrap();
  assert!(full.as_transaction().is_some());
  assert!(full.as_witness().is_none());

  let pof = sign_pof(
    &pof_addr,
    POF_P2TR_MESSAGE,
    &[pk(POF_P2TR_CHALLENGE_KEY)],
    None,
    &[pof_p2tr_proof_input()],
  )
  .unwrap();
  assert!(pof.as_psbt().is_some());
  assert!(pof.as_transaction().is_none());

  let legacy = sign_legacy(&legacy_addr, "hello", &pk(WIF_PRIVATE_KEY)).unwrap();
  assert!(legacy.as_legacy().is_some());
  assert!(legacy.as_psbt().is_none());
}

#[test]
fn proof_from_base64_rejects_wrong_prefix_and_trailing_bytes() {
  let simple = sign_simple(&addr(SEGWIT_ADDRESS), "hello", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();

  assert!(matches!(
    Proof::from_base64_for_variant(&simple, Variant::Full),
    Err(Error::SignatureVariantMismatch { .. })
  ));

  // Parse unprefixed simple and verify trailing garbage is rejected.
  let raw = general_purpose::STANDARD
    .decode(simple.strip_prefix("smp").unwrap())
    .unwrap();
  let mut with_trailing = raw.clone();
  with_trailing.push(0);
  let b64 = general_purpose::STANDARD.encode(&with_trailing);
  assert!(matches!(
    Proof::from_base64(&b64),
    Err(Error::TrailingBytes)
  ));
  assert!(matches!(
    Proof::from_base64_for_variant(&b64, Variant::Simple),
    Err(Error::TrailingBytes)
  ));
}

#[test]
fn sixty_five_byte_witness_and_legacy_are_disambiguated() {
  // 1 item of 63 bytes -> 65-byte witness encoding, first byte is item count 1.
  let witness = Witness::from_slice(&[vec![0xab_u8; 63]]);
  let encoded = general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&witness));
  assert_eq!(encoded.parse::<Proof>().unwrap(), Proof::Simple(witness));

  // A legacy signature starting with header 27 is 65 bytes and picks Legacy.
  let legacy_sig = MessageSignature::try_from(
    sign_legacy(&addr(LEGACY_ADDRESS), "m", &pk(WIF_PRIVATE_KEY)).unwrap(),
  )
  .unwrap();
  assert_eq!(
    Proof::from_base64(&Proof::Legacy(legacy_sig).to_string()).unwrap(),
    Proof::Legacy(legacy_sig)
  );
}

#[test]
fn verify_detects_variants_and_rejects_cross_format_confusion() {
  let segwit = addr(SEGWIT_ADDRESS);
  let taproot = addr(TAPROOT_ADDRESS);
  let legacy_addr = addr(LEGACY_ADDRESS);
  let pof_addr = addr(POF_P2TR_ADDRESS);

  let simple = sign_simple(&segwit, "msg", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();
  let full = sign_full(&segwit, "msg", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();
  let legacy = sign_legacy(&legacy_addr, "msg", &pk(WIF_PRIVATE_KEY))
    .unwrap()
    .to_string();

  assert_eq!(verify(&segwit, "msg", &simple).0, Variant::Simple);
  assert!(verify(&segwit, "msg", &simple).1.is_valid());
  assert_eq!(verify(&segwit, "msg", &full).0, Variant::Full);
  assert!(verify(&segwit, "msg", &full).1.is_valid());

  // Unprefixed simple and full strings (e.g. from ord or older wallets).
  let simple_raw = simple.strip_prefix("smp").unwrap();
  assert_eq!(verify(&segwit, "msg", simple_raw).0, Variant::Simple);
  assert!(verify(&segwit, "msg", simple_raw).1.is_valid());

  let full_raw = full.strip_prefix("ful").unwrap();
  assert_eq!(verify(&segwit, "msg", full_raw).0, Variant::Full);
  assert!(verify(&segwit, "msg", full_raw).1.is_valid());

  // Legacy signature on P2PKH address.
  assert_eq!(verify(&legacy_addr, "msg", &legacy).0, Variant::Legacy);
  assert!(verify(&legacy_addr, "msg", &legacy).1.is_valid());

  // Legacy signature presented for a segwit address is rejected as Invalid.
  let (variant, verdict) = verify(&segwit, "msg", &legacy);
  assert_eq!(variant, Variant::Legacy);
  assert!(verdict.is_invalid());

  // PoF via prefix and unprefixed.
  let pof = sign_pof(
    &pof_addr,
    POF_P2TR_MESSAGE,
    &[pk(POF_P2TR_CHALLENGE_KEY)],
    None,
    &[pof_p2tr_proof_input()],
  )
  .unwrap()
  .to_string();
  assert_eq!(
    verify(&pof_addr, POF_P2TR_MESSAGE, &pof).0,
    Variant::ProofOfFunds
  );
  assert!(verify(&pof_addr, POF_P2TR_MESSAGE, &pof).1.is_valid());
  assert_eq!(
    verify(
      &pof_addr,
      POF_P2TR_MESSAGE,
      pof.strip_prefix("pof").unwrap()
    )
    .0,
    Variant::ProofOfFunds
  );

  // Explicit variant prefixes never fall back to another variant.
  let wrong_prefix = format!("{FULL_SIGNATURE_PREFIX}{simple_raw}");
  let (variant, verdict) = verify(&segwit, "msg", &wrong_prefix);
  assert_eq!(variant, Variant::Full);
  assert!(verdict.is_invalid());

  // 65-byte witness on segwit is Simple, not Legacy.
  let w = Witness::from_slice(&[vec![0x11_u8; 63]]);
  let w65 = general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&w));
  let (variant, verdict) = verify(&taproot, "msg", &w65);
  assert_eq!(variant, Variant::Simple);
  assert!(!verdict.is_valid());
}

#[test]
fn verify_preserves_inconclusive_for_unknown_and_over_limit() {
  let unknown_segwit = "bc1zw508d6qejxtdg4y5r3zarvaryvaxxpcs";
  let (variant, verdict) = verify(&addr(unknown_segwit), "hello", "AQEA");
  assert_eq!(variant, Variant::Simple);
  assert!(verdict.is_inconclusive(), "got {verdict:?}");

  // A witness exceeding MAX_WITNESS_ITEMS: Invalid on v0, Inconclusive on v1+.
  let items = vec![Vec::new(); MAX_WITNESS_ITEMS + 1];
  let big_witness = Witness::from_slice(&items);
  let b64 = general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&big_witness));

  let v0 = addr(SEGWIT_ADDRESS);
  let (variant, verdict) = verify(&v0, "msg", &b64);
  assert_eq!(variant, Variant::Simple);
  assert!(
    verdict.is_invalid(),
    "v0 over-limit must be Invalid: {verdict:?}"
  );

  // Construct a v2 witness address for upgradeable rules.
  let program = bitcoin::WitnessProgram::new(bitcoin::WitnessVersion::V2, &[0u8; 32]).unwrap();
  let v2_addr = Address::from_witness_program(program, bitcoin::Network::Bitcoin);
  let (variant, verdict) = verify(&v2_addr, "msg", &b64);
  assert_eq!(variant, Variant::Simple);
  assert!(
    verdict.is_inconclusive(),
    "v2 over-limit must be Inconclusive: {verdict:?}"
  );

  // Address-free Proof parsing cannot apply address-specific limits and reports ResourceLimit.
  assert!(matches!(
    Proof::from_base64(&b64),
    Err(Error::ResourceLimit)
  ));
}

#[test]
fn verification_into_result_never_conflates_inconclusive_with_invalid() {
  let valid = Verification::Valid {
    time: LockTime::from_height(800_000).unwrap(),
    age: Sequence(144),
  };
  let locks = valid.into_result().unwrap();
  assert_eq!(locks.lock_time.to_consensus_u32(), 800_000);
  assert_eq!(locks.sequence, Sequence(144));

  assert!(matches!(
    Verification::Inconclusive.into_result(),
    Err(VerifyError::Inconclusive)
  ));
  assert_eq!(
    Verification::Inconclusive
      .into_result()
      .unwrap_err()
      .to_string(),
    "Signature verification inconclusive"
  );

  let invalid_err = Verification::Invalid(Error::SignatureInvalid {
    source: secp256k1::Error::IncorrectSignature,
  })
  .into_result()
  .unwrap_err();
  // Preserves the exact "Invalid signature" message (relied on by `ord` stderr tests).
  assert_eq!(invalid_err.to_string(), "Invalid signature");
  assert!(matches!(invalid_err, VerifyError::Invalid { .. }));

  assert_eq!(
    Verification::valid().lock_params(),
    Some(LockParams::default())
  );
  assert!(Verification::valid().error().is_none());
  assert!(Verification::Inconclusive.error().is_none());
  let invalid = Verification::Invalid(Error::WitnessEmpty);
  assert!(invalid.is_invalid());
  assert!(matches!(invalid.error(), Some(Error::WitnessEmpty)));
}

#[test]
fn binary_non_utf8_messages_work_on_simple_full_and_legacy() {
  let binary = b"\x00\xff\xfe\x18binary\x00message";
  let segwit = addr(SEGWIT_ADDRESS);
  let taproot = addr(TAPROOT_ADDRESS);
  let legacy_addr = addr(LEGACY_ADDRESS);

  let sig =
    Witness::try_from(sign_simple(&segwit, binary, &[pk(WIF_PRIVATE_KEY)], None).unwrap()).unwrap();
  assert_valid(verify_witness(&segwit, binary, &sig));
  let encoded = Proof::Simple(sig).to_string();
  assert_valid(verify_simple(&segwit, binary, &encoded));
  assert!(verify_simple(&segwit, b"different", &encoded).is_invalid());

  let tr_sig =
    Witness::try_from(sign_simple(&taproot, binary, &[pk(WIF_PRIVATE_KEY)], None).unwrap())
      .unwrap();
  assert_valid(verify_witness(&taproot, binary, &tr_sig));

  let tx = Transaction::try_from(sign_full(&segwit, binary, &[pk(WIF_PRIVATE_KEY)], None).unwrap())
    .unwrap();
  assert_valid(verify_transaction(&segwit, binary, &tx));
  let tx_enc = Proof::Full(tx).to_string();
  assert_valid(verify_full(&segwit, binary, &tx_enc));

  let legacy_sig =
    MessageSignature::try_from(sign_legacy(&legacy_addr, binary, &pk(WIF_PRIVATE_KEY)).unwrap())
      .unwrap();
  assert_valid(verify_legacy_signature(&legacy_addr, binary, &legacy_sig));
  let legacy_enc = sign_legacy(&legacy_addr, binary, &pk(WIF_PRIVATE_KEY))
    .unwrap()
    .to_string();
  assert_valid(verify_legacy(&legacy_addr, binary, &legacy_enc));
  assert!(verify_legacy(&legacy_addr, b"other", &legacy_enc).is_invalid());

  // Verify our BIP-137 byte hash helper matches rust-bitcoin's signed_msg_hash for strings.
  assert_eq!(
    crate::message::signed_msg_hash_bytes("Hello World"),
    bitcoin::sign_message::signed_msg_hash("Hello World")
  );
}

#[test]
fn sign_options_timelocks_and_explicit_p2sh_redeem_script() {
  let segwit = addr(SEGWIT_ADDRESS);
  let locks = LockParams {
    lock_time: LockTime::from_height(900_000).unwrap(),
    sequence: Sequence(12),
  };
  let options = SignOptions::new()
    .lock_time(locks.lock_time)
    .sequence(locks.sequence);
  assert_eq!(options.locks, locks);

  let tx = Transaction::try_from(
    sign_full_with_options(&segwit, "timelocked", &[pk(WIF_PRIVATE_KEY)], options).unwrap(),
  )
  .unwrap();
  assert_eq!(tx.lock_time, locks.lock_time);
  assert_eq!(tx.input[0].sequence, locks.sequence);
  assert_valid(verify_transaction(&segwit, "timelocked", &tx));
  assert_eq!(
    verify_transaction(&segwit, "timelocked", &tx).lock_params(),
    Some(locks)
  );

  // Passing a P2WPKH redeem script explicitly for a P2SH-P2WPKH address also works.
  let nested = addr(NESTED_SEGWIT_ADDRESS);
  let key = pk(NESTED_SEGWIT_WIF_PRIVATE_KEY);
  let redeem = ScriptBuf::new_p2wpkh(&key.public_key(&Secp256k1::new()).wpubkey_hash().unwrap());
  let tx =
    Transaction::try_from(sign_full(&nested, "explicit redeem", &[key], Some(&redeem)).unwrap())
      .unwrap();
  assert_valid(verify_transaction(&nested, "explicit redeem", &tx));

  // create_to_sign_tx builds a transaction with script_sig without PSBT surgery.
  let to_spend = create_to_spend(&nested, "direct tx");
  let full_tx =
    Transaction::try_from(sign_full(&nested, "direct tx", &[key], None).unwrap()).unwrap();
  let direct = create_to_sign_tx(
    &to_spend,
    full_tx.input[0].script_sig.clone(),
    full_tx.input[0].witness.clone(),
    LockParams::default(),
  )
  .unwrap();
  assert_eq!(direct, full_tx);
  assert_valid(verify_transaction(&nested, "direct tx", &direct));
}

#[test]
fn psbt_front_door_sets_0x09_and_finalizer_handles_external_finalization() {
  use bitcoin::psbt::raw::Key;

  let segwit = addr(SEGWIT_ADDRESS);
  let psbt = create_bip322_psbt(&segwit, "wallet message", None).unwrap();
  assert_eq!(
    psbt.unknown.get(&Key {
      type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
      key: Vec::new(),
    }),
    Some(&b"wallet message".to_vec())
  );
  let detected = detect_bip322_psbt(&psbt).unwrap();
  assert_eq!(detected.message, "wallet message");
  assert_eq!(detected.message_challenge, segwit.script_pubkey());

  // Simulate an external wallet (e.g. Xverse / Bitcoin Core) finalizing the PSBT
  // directly into final_script_witness with no partial_sigs left behind.
  let witness = Witness::try_from(
    sign_simple(&segwit, "wallet message", &[pk(WIF_PRIVATE_KEY)], None).unwrap(),
  )
  .unwrap();
  let mut ext_psbt = psbt.clone();
  ext_psbt.inputs[0].final_script_witness = Some(witness.clone());
  ext_psbt.inputs[0].partial_sigs.clear();
  ext_psbt.inputs[0].redeem_script = Some(ScriptBuf::new_p2wpkh(
    &pk(WIF_PRIVATE_KEY)
      .public_key(&Secp256k1::new())
      .wpubkey_hash()
      .unwrap(),
  ));

  let proof = finalize_bip322_psbt(ext_psbt).unwrap();
  assert_eq!(proof.variant(), Variant::Full);
  assert!(proof.to_string().starts_with("ful"));
  assert_valid(proof.verify(&segwit, "wallet message"));

  // External wallet finalizing P2SH-P2WPKH sets both script_sig and witness.
  let nested = addr(NESTED_SEGWIT_ADDRESS);
  let nested_psbt = create_bip322_psbt(&nested, "nested wallet", None).unwrap();
  let full_nested = Transaction::try_from(
    sign_full(
      &nested,
      "nested wallet",
      &[pk(NESTED_SEGWIT_WIF_PRIVATE_KEY)],
      None,
    )
    .unwrap(),
  )
  .unwrap();
  let mut ext_nested = nested_psbt;
  ext_nested.inputs[0].final_script_witness = Some(full_nested.input[0].witness.clone());
  ext_nested.inputs[0].final_script_sig = Some(full_nested.input[0].script_sig.clone());

  let proof = finalize_bip322_psbt(ext_nested).unwrap();
  assert_eq!(proof, Proof::Full(full_nested));
  assert_valid(proof.verify(&nested, "nested wallet"));

  // Conflicting state (final witness + partial sigs still present) is rejected.
  let mut signed_psbt = create_bip322_psbt(&segwit, "wallet message", None).unwrap();
  sign_bip322_psbt_input(&mut signed_psbt, &pk(WIF_PRIVATE_KEY), 0).unwrap();
  signed_psbt.inputs[0].final_script_witness = Some(witness);
  assert!(matches!(
    finalize_bip322_psbt(signed_psbt),
    Err(Error::ToSignInvalid)
  ));

  // Empty placeholder final_script_witness is not treated as finalized.
  let mut empty_final = create_bip322_psbt(&segwit, "wallet message", None).unwrap();
  empty_final.inputs[0].final_script_witness = Some(Witness::new());
  assert!(finalize_bip322_psbt(empty_final).is_err());

  // Final witness alongside leftover tap_script_sigs is rejected.
  let taproot = addr(TAPROOT_ADDRESS);
  let mut tap_conflict = create_bip322_psbt(&taproot, "wallet message", None).unwrap();
  let tr_witness = Witness::try_from(
    sign_simple(&taproot, "wallet message", &[pk(WIF_PRIVATE_KEY)], None).unwrap(),
  )
  .unwrap();
  tap_conflict.inputs[0].final_script_witness = Some(tr_witness);
  let xonly = XOnlyPublicKey::from_slice(&[2u8; 32]).unwrap();
  let leaf_hash = bitcoin::taproot::TapLeafHash::from_byte_array([3u8; 32]);
  let dummy_sig = bitcoin::taproot::Signature::from_slice(&[1u8; 64]).unwrap();
  tap_conflict.inputs[0]
    .tap_script_sigs
    .insert((xonly, leaf_hash), dummy_sig);
  assert!(matches!(
    finalize_bip322_psbt(tap_conflict),
    Err(Error::ToSignInvalid)
  ));
}

#[test]
fn verify_handles_unprefixed_oversized_pof_over_limit_tx_and_bip137_flags() {
  let segwit = addr(SEGWIT_ADDRESS);
  let program = bitcoin::WitnessProgram::new(bitcoin::WitnessVersion::V2, &[0u8; 32]).unwrap();
  let v2_addr = Address::from_witness_program(program, bitcoin::Network::Bitcoin);

  // 5-byte padded truncated unprefixed PSBT ("cHNidP8=") still classifies as ProofOfFunds.
  let truncated_pof = general_purpose::STANDARD.encode(b"psbt\xff");
  assert_eq!(truncated_pof, "cHNidP8=");
  let (variant, verdict) = verify(&segwit, "m", &truncated_pof);
  assert_eq!(variant, Variant::ProofOfFunds);
  assert!(verdict.is_invalid());

  // Unprefixed oversized PSBT starts with Base64 PSBT magic -> (ProofOfFunds, Inconclusive).
  let mut oversized_pof = general_purpose::STANDARD.encode(b"psbt\xff\x00");
  oversized_pof.push_str(&"A".repeat(MAX_POF_ENCODED_SIZE));
  let (variant, verdict) = verify(&segwit, "m", &oversized_pof);
  assert_eq!(variant, Variant::ProofOfFunds);
  assert!(verdict.is_inconclusive(), "got {verdict:?}");
  assert!(matches!(
    Proof::from_base64(&oversized_pof),
    Err(Error::ResourceLimit)
  ));

  // Unprefixed transaction with > MAX_WITNESS_ITEMS witness items is classified
  // without materializing the witness: Invalid on v0, Inconclusive on v2.
  let mut over_limit_tx =
    Transaction::try_from(sign_full(&segwit, "m", &[pk(WIF_PRIVATE_KEY)], None).unwrap()).unwrap();
  over_limit_tx.input[0].witness = Witness::from_slice(&vec![Vec::new(); MAX_WITNESS_ITEMS + 1]);
  let over_limit_tx_b64 =
    general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&over_limit_tx));
  let (v0_variant, v0_verdict) = verify(&segwit, "m", &over_limit_tx_b64);
  assert_eq!(v0_variant, Variant::Full);
  assert!(v0_verdict.is_invalid(), "got {v0_verdict:?}");

  let (v2_variant, v2_verdict) = verify(&v2_addr, "m", &over_limit_tx_b64);
  assert_eq!(v2_variant, Variant::Full);
  assert!(v2_verdict.is_inconclusive(), "got {v2_verdict:?}");
  assert!(matches!(
    Proof::from_base64(&over_limit_tx_b64),
    Err(Error::ResourceLimit)
  ));

  // Strict verify() classifies 65-byte BIP-137 SegWit flags (35..=42) as
  // Variant::Legacy and rejects them with InvalidRecoveryFlag.
  let mut flag35 = [0u8; 65];
  flag35[0] = 35;
  let flag35_b64 = general_purpose::STANDARD.encode(flag35);
  let (variant, verdict) = verify(&addr(NESTED_SEGWIT_ADDRESS), "hello", &flag35_b64);
  assert_eq!(variant, Variant::Legacy);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::InvalidRecoveryFlag { flag: 35 })
  ));
  assert!(matches!(
    Proof::from_base64(&flag35_b64),
    Err(Error::InvalidRecoveryFlag { flag: 35 })
  ));

  // verify_legacy rejects explicit BIP-322 prefixes with SignatureVariantMismatch.
  for prefix in [
    SIMPLE_SIGNATURE_PREFIX,
    FULL_SIGNATURE_PREFIX,
    POF_SIGNATURE_PREFIX,
  ] {
    let prefixed = format!("{prefix}AAAA");
    assert!(matches!(
      verify_legacy(&addr(LEGACY_ADDRESS), "hello", &prefixed),
      Verification::Invalid(Error::SignatureVariantMismatch { .. })
    ));
  }
}

#[test]
fn proof_and_decode_errors_bound_oversized_inputs_and_distinguish_limits() {
  // Multi-kilobyte malformed Base64 is truncated inside Error Display/Debug.
  let huge_bad = format!("{}!!!", "A".repeat(100_000));
  let err = verify(&addr(SEGWIT_ADDRESS), "m", &huge_bad)
    .1
    .into_error()
    .unwrap();
  assert!(
    err.to_string().len() < 512,
    "got len {}",
    err.to_string().len()
  );
  assert!(format!("{err:?}").len() < 512);

  // Oversized Simple/Full payloads exceed the consensus weight limit -> ToSignInvalid.
  let over_weight = "A".repeat(MAX_ENCODED_SIZE + 4);
  assert!(matches!(
    Proof::from_base64(&over_weight),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    Proof::from_base64_for_variant(&over_weight, Variant::Simple),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    Proof::from_base64_for_variant(&over_weight, Variant::Full),
    Err(Error::ToSignInvalid)
  ));

  // create_to_sign_tx validates to_spend and applies non-default LockParams.
  let invalid_to_spend = Transaction {
    version: Version(2),
    lock_time: LockTime::ZERO,
    input: Vec::new(),
    output: Vec::new(),
  };
  assert!(matches!(
    create_to_sign_tx(
      &invalid_to_spend,
      ScriptBuf::new(),
      Witness::new(),
      LockParams::default(),
    ),
    Err(Error::ToSpendInvalid)
  ));
  let locks = LockParams {
    lock_time: LockTime::from_height(840_000).unwrap(),
    sequence: Sequence(10),
  };
  let valid_to_spend = create_to_spend(&addr(SEGWIT_ADDRESS), "m");
  let tx = create_to_sign_tx(&valid_to_spend, ScriptBuf::new(), Witness::new(), locks).unwrap();
  assert_eq!(tx.version, Version(2));
  assert_eq!(tx.lock_time, locks.lock_time);
  assert_eq!(tx.input[0].sequence, locks.sequence);
}

#[test]
fn error_display_omits_source_so_sources_chain_without_duplication() {
  use std::error::Error as _;

  let bad_recover = MessageSignature::from_slice(&[0xff; 65]).unwrap_err();
  let err = Error::LegacyRecover {
    source: bad_recover,
  };
  assert_eq!(err.to_string(), "Invalid legacy signature");
  assert!(err.source().is_some());
}

#[test]
fn errors_are_std_error_send_sync_for_anyhow_and_cli_callers() {
  fn assert_error_bounds<E: std::error::Error + Send + Sync + 'static>() {}
  assert_error_bounds::<Error>();
  assert_error_bounds::<VerifyError>();

  fn into_anyhow_style(e: VerifyError) -> Box<dyn std::error::Error + Send + Sync + 'static> {
    Box::new(e)
  }
  let boxed = into_anyhow_style(
    verify_simple(&addr(SEGWIT_ADDRESS), "m", "not base64")
      .into_result()
      .unwrap_err(),
  );
  assert!(boxed.to_string().starts_with("Decode error for signature"));
}
