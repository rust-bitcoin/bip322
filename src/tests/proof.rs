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

  let unprefixed = simple_proof.to_unprefixed_base64();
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
    Proof::from_base64(&full_proof.to_unprefixed_base64()).unwrap(),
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
  let pof_proof = Proof::ProofOfFunds(pof_psbt.clone());
  assert_eq!(Proof::from(pof_psbt), pof_proof);
  assert_eq!(pof_proof.variant(), Variant::ProofOfFunds);
  assert_eq!(pof_proof.variant().prefix(), Some("pof"));
  assert!(pof_proof.to_string().starts_with("pof"));
  assert_eq!(
    Proof::from_base64(&pof_proof.to_string()).unwrap(),
    pof_proof
  );
  assert_eq!(
    Proof::from_base64(&pof_proof.to_unprefixed_base64()).unwrap(),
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
  assert_eq!(
    legacy_proof.to_string(),
    legacy_proof.to_unprefixed_base64()
  );
  assert_eq!(
    Proof::from_base64(&legacy_proof.to_string()).unwrap(),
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

  // Variant::as_str and Display cover all four variants consistently.
  for (variant, expected) in [
    (Variant::Simple, "simple"),
    (Variant::Full, "full"),
    (Variant::ProofOfFunds, "pof"),
    (Variant::Legacy, "legacy"),
  ] {
    assert_eq!(variant.as_str(), expected);
    assert_eq!(variant.to_string(), expected);
  }

  let simple = sign_simple(&segwit, "hello", &[pk(WIF_PRIVATE_KEY)], None).unwrap();
  assert!(simple.as_witness().is_some());
  assert!(simple.as_transaction().is_none());
  assert!(simple.as_psbt().is_none());
  assert!(simple.as_legacy().is_none());
  let witness = Witness::try_from(simple.clone()).unwrap();
  assert_eq!(simple.as_witness(), Some(&witness));
  assert!(matches!(
    Transaction::try_from(simple.clone()),
    Err(Error::SignatureVariantMismatch { expected, found }) if expected == "full" && found == "simple"
  ));

  let full = sign_full(&segwit, "hello", &[pk(WIF_PRIVATE_KEY)], None).unwrap();
  assert!(full.as_transaction().is_some());
  assert!(full.as_witness().is_none());
  assert!(matches!(
    Witness::try_from(full.clone()),
    Err(Error::SignatureVariantMismatch { expected, found }) if expected == "simple" && found == "full"
  ));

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
  assert!(matches!(
    MessageSignature::try_from(pof.clone()),
    Err(Error::SignatureVariantMismatch { expected, found }) if expected == "legacy" && found == "pof"
  ));

  let legacy = sign_legacy(&legacy_addr, "hello", &pk(WIF_PRIVATE_KEY)).unwrap();
  assert!(legacy.as_legacy().is_some());
  assert!(legacy.as_psbt().is_none());
  assert!(matches!(
    Psbt::try_from(legacy),
    Err(Error::SignatureVariantMismatch { expected, found }) if expected == "pof" && found == "legacy"
  ));
}

#[test]
fn proof_from_base64_rejects_wrong_prefix_and_trailing_bytes() {
  let simple = sign_simple(&addr(SEGWIT_ADDRESS), "hello", &[pk(WIF_PRIVATE_KEY)], None)
    .unwrap()
    .to_string();

  assert!(matches!(
    Proof::from_base64_for_variant(&simple, Variant::Full),
    Err(Error::SignatureVariantMismatch { expected, found }) if expected == "full" && found == "simple"
  ));
  assert!(matches!(
    Proof::from_base64_for_variant(&simple, Variant::Legacy),
    Err(Error::SignatureVariantMismatch { expected, found }) if expected == "legacy" && found == "simple"
  ));
  assert!(matches!(
    Proof::from_base64_for_variant(&"A".repeat(MAX_LEGACY_ENCODED_SIZE + 4), Variant::Legacy),
    Err(Error::EncodedSignatureTooLong { .. })
  ));
  assert!(matches!(
    Proof::from_base64("not-base64!!!"),
    Err(Error::SignatureDecode { .. })
  ));
  assert!(matches!(
    Proof::from_base64_for_variant("not-base64!!!", Variant::Simple),
    Err(Error::SignatureDecode { .. })
  ));
  assert!(matches!(
    Proof::from_base64_for_variant("not-base64!!!", Variant::Full),
    Err(Error::TransactionBase64Decode { .. })
  ));
  assert!(matches!(
    Proof::from_base64_for_variant("not-base64!!!", Variant::ProofOfFunds),
    Err(Error::TransactionBase64Decode { .. })
  ));
  assert!(matches!(
    Proof::from_base64_for_variant("not-base64!!!", Variant::Legacy),
    Err(Error::SignatureDecode { .. })
  ));
  assert!(matches!(
    verify_full(&addr(SEGWIT_ADDRESS), "hello", "not-base64!!!"),
    Verification::Invalid(Error::TransactionBase64Decode { .. })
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

  // 26 empty items + one 37-byte item -> 65-byte exact witness starting with byte 27
  // (inside BIP-137's 27..=42 range). Exact-witness precedence classifies it as Simple.
  let mut items = vec![Vec::new(); 26];
  items.push(vec![0xcd_u8; 37]);
  let witness_27 = Witness::from_slice(&items);
  let serialized_27 = bitcoin::consensus::serialize(&witness_27);
  assert_eq!(serialized_27.len(), 65);
  assert_eq!(serialized_27[0], 27);
  let encoded_27 = general_purpose::STANDARD.encode(&serialized_27);
  assert_eq!(
    Proof::from_base64(&encoded_27).unwrap(),
    Proof::Simple(witness_27)
  );
  let (variant, _) = verify(&addr(SEGWIT_ADDRESS), "m", &encoded_27);
  assert_eq!(variant, Variant::Simple);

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
fn unprefixed_valid_simple_witness_colliding_with_transaction_classifies_as_simple() {
  // An empty-tapscript P2TR script-path witness `[stack_item, "", control_block]` is
  // cryptographically valid when `stack_item` is script-true (BIP-342). Craft `stack_item`
  // so the exact serialized witness bytes also parse as a non-empty non-segwit Transaction:
  //   bytes[0..4]   = nVersion = [0x03, 0x36, stack[0], stack[1]]
  //   bytes[4]      = vin_count = stack[2] = 0x01
  //   bytes[5..41]  = prevout = stack[3..39] (36 bytes)
  //   bytes[41]     = script_sig_len = stack[39] = 0x00
  //   bytes[42..46] = sequence = stack[40..44] (4 bytes)
  //   bytes[46]     = vout_count = stack[44] = 0x01
  //   bytes[47..55] = value = stack[45..53] (8 bytes)
  //   bytes[55]     = script_pubkey_len = stack[53] = 31 (covers empty tapscript + control block minus 4-byte locktime)
  //   bytes[56..87] = script_pubkey (31 bytes)
  //   bytes[87..91] = nLockTime (last 4 bytes of the 33-byte control block)
  let secp = Secp256k1::new();
  let internal_key = pk(WIF_PRIVATE_KEY)
    .public_key(&secp)
    .inner
    .x_only_public_key()
    .0;
  let empty_script = ScriptBuf::new();
  let spend_info = bitcoin::taproot::TaprootBuilder::new()
    .add_leaf(0, empty_script.clone())
    .unwrap()
    .finalize(&secp, internal_key)
    .unwrap();
  let p2tr_addr = Address::p2tr(
    &secp,
    internal_key,
    spend_info.merkle_root(),
    bitcoin::Network::Bitcoin,
  );
  let control_block = spend_info
    .control_block(&(
      empty_script.clone(),
      bitcoin::taproot::LeafVersion::TapScript,
    ))
    .unwrap()
    .serialize();
  assert_eq!(control_block.len(), 33);

  let mut stack_item = vec![0u8; 54];
  stack_item[2] = 1; // vin_count = 1 (also makes stack_item script-true)
  stack_item[39] = 0; // script_sig_len = 0
  stack_item[44] = 1; // vout_count = 1
  stack_item[53] = 31; // script_pubkey_len = 31 -> total 91 bytes

  let witness = Witness::from_slice(&[
    stack_item.as_slice(),
    empty_script.as_bytes(),
    &control_block,
  ]);
  let raw = bitcoin::consensus::serialize(&witness);
  assert_eq!(raw.len(), 91);
  assert!(crate::verify::preflight::is_exact_witness(&raw));
  assert!(
    crate::verify::preflight::is_exact_non_empty_transaction(&raw),
    "witness bytes must also parse as a non-empty transaction"
  );

  let unprefixed = general_purpose::STANDARD.encode(&raw);
  assert_eq!(
    Proof::from_base64(&unprefixed).unwrap(),
    Proof::Simple(witness.clone())
  );

  let (variant, verdict) = verify(&p2tr_addr, "collision test", &unprefixed);
  assert_eq!(variant, Variant::Simple);
  assert_valid(verdict);

  let (compat_variant, compat_verdict) =
    crate::compat::verify(&p2tr_addr, "collision test", &unprefixed);
  assert_eq!(
    compat_variant,
    crate::compat::DetectedVariant::Standard(Variant::Simple)
  );
  assert!(compat_variant.is_strict());
  assert_valid(compat_verdict);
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
  // Non-P2TR v1 / v2+ addresses are rejected for Simple (BIP-322 restricts
  // Simple to P2WPKH, P2WSH, P2TR) and Inconclusive for Full.
  let unknown_segwit = addr("bc1zw508d6qejxtdg4y5r3zarvaryvaxxpcs");
  let (variant, verdict) = verify(&unknown_segwit, "hello", "AQEA");
  assert_eq!(variant, Variant::Simple);
  assert!(
    matches!(
      verdict,
      Verification::Invalid(Error::SimpleFormatUnsupported { .. })
    ),
    "got {verdict:?}"
  );

  let mut v1_tx = create_to_sign(
    &create_to_spend(&unknown_segwit, "hello"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  v1_tx.input[0].witness = Witness::from_slice(&[vec![1]]);
  let v1_full = Proof::Full(v1_tx).to_string();
  let (variant, verdict) = verify(&unknown_segwit, "hello", &v1_full);
  assert_eq!(variant, Variant::Full);
  assert!(verdict.is_inconclusive(), "got {verdict:?}");

  // A witness exceeding MAX_WITNESS_ITEMS: Invalid on v0 (stack limit) and
  // rejected as SimpleFormatUnsupported on v2, while Proof::from_base64 parses
  // and matches verify() parity.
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

  let program = bitcoin::WitnessProgram::new(bitcoin::WitnessVersion::V2, &[0u8; 32]).unwrap();
  let v2_addr = Address::from_witness_program(program, bitcoin::Network::Bitcoin);
  let (variant, verdict) = verify(&v2_addr, "msg", &b64);
  assert_eq!(variant, Variant::Simple);
  assert!(
    matches!(
      verdict,
      Verification::Invalid(Error::SimpleFormatUnsupported { .. })
    ),
    "v2 simple must be Invalid: {verdict:?}"
  );

  let parsed = Proof::from_base64(&b64).unwrap();
  assert_eq!(parsed.variant(), Variant::Simple);
  assert!(parsed.verify(&v0, "msg").is_invalid());
  assert!(parsed.verify(&v2_addr, "msg").is_invalid());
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

  use std::error::Error as _;

  let invalid_err = Verification::Invalid(Error::SignatureInvalid {
    source: secp256k1::Error::IncorrectSignature,
  })
  .into_result()
  .unwrap_err();
  // Preserves the exact "Invalid signature" message (relied on by `ord` stderr tests)
  // and transparently forwards source() without duplicating Display text.
  assert_eq!(invalid_err.to_string(), "Invalid signature");
  assert!(matches!(invalid_err, VerifyError::Invalid { .. }));
  assert_eq!(
    invalid_err.source().map(ToString::to_string),
    Some(secp256k1::Error::IncorrectSignature.to_string())
  );

  // An Error with no inner source has source() == None under #[snafu(transparent)].
  let leaf_err = Verification::Invalid(Error::WitnessEmpty)
    .into_result()
    .unwrap_err();
  assert_eq!(leaf_err.to_string(), "Witness empty");
  assert!(leaf_err.source().is_none());

  assert_eq!(
    Verification::valid().lock_params(),
    Some(LockParams::default())
  );
  assert_eq!(Verification::Inconclusive.lock_params(), None);
  assert_eq!(
    Verification::Invalid(Error::WitnessEmpty).lock_params(),
    None
  );
  assert!(Verification::valid().error().is_none());
  assert!(Verification::valid().into_error().is_none());
  assert!(Verification::Inconclusive.error().is_none());
  assert!(Verification::Inconclusive.into_error().is_none());
  let invalid = Verification::Invalid(Error::WitnessEmpty);
  assert!(invalid.is_invalid());
  assert!(matches!(invalid.error(), Some(Error::WitnessEmpty)));
  assert!(matches!(invalid.into_error(), Some(Error::WitnessEmpty)));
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

  // Verify our BIP-137 byte hash helper matches rust-bitcoin's signed_msg_hash on
  // empty, short, and >= 253-byte (multi-byte VarInt) messages.
  let long_msg = "x".repeat(300);
  for msg in ["", "Hello World", long_msg.as_str()] {
    assert_eq!(
      crate::message::signed_msg_hash_bytes(msg),
      bitcoin::sign_message::signed_msg_hash(msg)
    );
  }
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
  assert_eq!(SignOptions::new().locks(locks).locks, locks);

  let witness_script = ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap();
  let ws_options = SignOptions::new()
    .witness_script(&witness_script)
    .locks(locks);
  assert_eq!(ws_options.witness_script, Some(&witness_script));
  let ws_proof = sign_full_with_options(
    &addr(P2WSH_2OF2_ADDRESS),
    P2WSH_2OF2_MESSAGE,
    &[pk(P2WSH_2OF2_PRIVATE_KEY_1), pk(P2WSH_2OF2_PRIVATE_KEY_2)],
    ws_options,
  )
  .unwrap();
  assert_eq!(
    ws_proof
      .verify(&addr(P2WSH_2OF2_ADDRESS), P2WSH_2OF2_MESSAGE)
      .lock_params(),
    Some(locks)
  );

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
  tap_conflict.inputs[0].final_script_witness = Some(tr_witness.clone());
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

  // Final witness alongside leftover tap_key_sig is rejected.
  let mut tap_key_conflict = create_bip322_psbt(&taproot, "wallet message", None).unwrap();
  tap_key_conflict.inputs[0].final_script_witness = Some(tr_witness.clone());
  tap_key_conflict.inputs[0].tap_key_sig = Some(dummy_sig);
  assert!(matches!(
    finalize_bip322_psbt(tap_key_conflict),
    Err(Error::ToSignInvalid)
  ));

  // External final_script_sig-only works for P2PKH and bare P2SH multisig, and
  // normalizes empty final_script_witness placeholders to None.
  let legacy_addr = addr(LEGACY_ADDRESS);
  let full_p2pkh = Transaction::try_from(
    sign_full(&legacy_addr, "p2pkh ext", &[pk(WIF_PRIVATE_KEY)], None).unwrap(),
  )
  .unwrap();
  let mut ext_p2pkh = create_bip322_psbt(&legacy_addr, "p2pkh ext", None).unwrap();
  ext_p2pkh.inputs[0].final_script_sig = Some(full_p2pkh.input[0].script_sig.clone());
  ext_p2pkh.inputs[0].final_script_witness = Some(Witness::new());
  let p2pkh_proof = finalize_bip322_psbt(ext_p2pkh).unwrap();
  assert_eq!(p2pkh_proof, Proof::Full(full_p2pkh));
  assert_valid(p2pkh_proof.verify(&legacy_addr, "p2pkh ext"));

  let bare_p2sh = addr(P2SH_MULTISIG_2OF2_ADDRESS);
  let bare_redeem = ScriptBuf::from_hex(P2SH_MULTISIG_2OF2_REDEEM_SCRIPT).unwrap();
  let full_bare_p2sh = Transaction::try_from(
    sign_full(
      &bare_p2sh,
      "p2sh ext",
      &[
        pk(P2SH_MULTISIG_2OF2_PRIVATE_KEY_1),
        pk(P2SH_MULTISIG_2OF2_PRIVATE_KEY_2),
      ],
      Some(&bare_redeem),
    )
    .unwrap(),
  )
  .unwrap();
  let mut ext_bare_p2sh = create_bip322_psbt(&bare_p2sh, "p2sh ext", Some(&bare_redeem)).unwrap();
  ext_bare_p2sh.inputs[0].final_script_sig = Some(full_bare_p2sh.input[0].script_sig.clone());
  let bare_p2sh_proof = finalize_bip322_psbt(ext_bare_p2sh).unwrap();
  assert_eq!(bare_p2sh_proof, Proof::Full(full_bare_p2sh));
  assert_valid(bare_p2sh_proof.verify(&bare_p2sh, "p2sh ext"));

  // Empty final_script_sig placeholder alongside valid witness on P2WPKH is normalized to None;
  // an empty final_script_sig alone with no signatures is rejected.
  let mut norm_segwit = create_bip322_psbt(&segwit, "wallet message", None).unwrap();
  let segwit_witness = Witness::try_from(
    sign_simple(&segwit, "wallet message", &[pk(WIF_PRIVATE_KEY)], None).unwrap(),
  )
  .unwrap();
  norm_segwit.inputs[0].final_script_witness = Some(segwit_witness.clone());
  norm_segwit.inputs[0].final_script_sig = Some(ScriptBuf::new());
  let norm_proof = finalize_bip322_psbt(norm_segwit).unwrap();
  assert_valid(norm_proof.verify(&segwit, "wallet message"));

  let mut empty_sig_only = create_bip322_psbt(&legacy_addr, "p2pkh ext", None).unwrap();
  empty_sig_only.inputs[0].final_script_sig = Some(ScriptBuf::new());
  assert!(finalize_bip322_psbt(empty_sig_only).is_err());

  // Script-type mismatches on externally finalized inputs are rejected:
  // 1) Native SegWit with non-empty final_script_sig.
  let mut segwit_with_scriptsig = create_bip322_psbt(&segwit, "wallet message", None).unwrap();
  segwit_with_scriptsig.inputs[0].final_script_witness = Some(segwit_witness);
  segwit_with_scriptsig.inputs[0].final_script_sig = Some(ScriptBuf::from_bytes(vec![0x51]));
  assert!(matches!(
    finalize_bip322_psbt(segwit_with_scriptsig),
    Err(Error::ToSignInvalid)
  ));

  // 2) P2PKH with non-empty final_script_witness.
  let mut p2pkh_with_witness = create_bip322_psbt(&legacy_addr, "p2pkh ext", None).unwrap();
  p2pkh_with_witness.inputs[0].final_script_sig = Some(ScriptBuf::from_bytes(vec![0x51]));
  p2pkh_with_witness.inputs[0].final_script_witness = Some(tr_witness.clone());
  assert!(matches!(
    finalize_bip322_psbt(p2pkh_with_witness),
    Err(Error::ToSignInvalid)
  ));

  // 3) P2SH without final_script_sig (only final_script_witness).
  let mut p2sh_no_scriptsig = create_bip322_psbt(&nested, "nested wallet", None).unwrap();
  p2sh_no_scriptsig.inputs[0].final_script_witness = Some(tr_witness);
  assert!(matches!(
    finalize_bip322_psbt(p2sh_no_scriptsig),
    Err(Error::ToSignInvalid)
  ));

  // Multi-input PoF external finalization: fully external and mixed with partial_sigs.
  let pof_addr = addr(POF_P2TR_ADDRESS);
  let proof_input = pof_p2tr_proof_input();
  let signed_pof = Psbt::try_from(
    sign_pof(
      &pof_addr,
      POF_P2TR_MESSAGE,
      &[pk(POF_P2TR_CHALLENGE_KEY)],
      None,
      std::slice::from_ref(&proof_input),
    )
    .unwrap(),
  )
  .unwrap();

  // Fully external PoF (both inputs carry final_script_witness, plus empty final_script_sig placeholder).
  let mut ext_pof = create_bip322_psbt_with_options(
    &pof_addr,
    POF_P2TR_MESSAGE,
    std::slice::from_ref(&proof_input),
    SignOptions::new(),
  )
  .unwrap();
  ext_pof.inputs[0].final_script_witness = signed_pof.inputs[0].final_script_witness.clone();
  ext_pof.inputs[0].final_script_sig = Some(ScriptBuf::new());
  ext_pof.inputs[1].final_script_witness = signed_pof.inputs[1].final_script_witness.clone();
  let ext_pof_proof = finalize_bip322_psbt(ext_pof).unwrap();
  assert_eq!(ext_pof_proof.variant(), Variant::ProofOfFunds);
  assert_eq!(
    ext_pof_proof.as_psbt().unwrap().inputs[0].final_script_sig,
    None,
    "empty placeholder final_script_sig should be normalized to None"
  );
  assert_valid(ext_pof_proof.verify(&pof_addr, POF_P2TR_MESSAGE));

  // Mixed PoF: input 0 externally finalized, input 1 signed via sign_bip322_psbt_input.
  let mut mixed_pof = create_bip322_psbt_with_options(
    &pof_addr,
    POF_P2TR_MESSAGE,
    std::slice::from_ref(&proof_input),
    SignOptions::new(),
  )
  .unwrap();
  mixed_pof.inputs[0].final_script_witness = signed_pof.inputs[0].final_script_witness.clone();
  sign_bip322_psbt_input(&mut mixed_pof, &pk(POF_P2TR_PROVEN_KEY_1), 1).unwrap();
  let mixed_pof_proof = finalize_bip322_psbt(mixed_pof).unwrap();
  assert_eq!(mixed_pof_proof.variant(), Variant::ProofOfFunds);
  assert_valid(mixed_pof_proof.verify(&pof_addr, POF_P2TR_MESSAGE));

  // Externally finalized P2SH-P2WSH PSBT (external BIP-174 finalizer cleared redeem_script
  // and witness_script, leaving only witness_utxo + final_script_sig + final_script_witness).
  let p2sh_p2wsh = addr(P2SH_P2WSH_2OF2_ADDRESS);
  let p2sh_p2wsh_ws = ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap();
  let full_p2sh_p2wsh = Transaction::try_from(
    sign_full(
      &p2sh_p2wsh,
      P2SH_P2WSH_2OF2_MESSAGE,
      &[
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_1),
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_2),
      ],
      Some(&p2sh_p2wsh_ws),
    )
    .unwrap(),
  )
  .unwrap();
  let mut ext_p2sh_p2wsh =
    create_bip322_psbt(&p2sh_p2wsh, P2SH_P2WSH_2OF2_MESSAGE, Some(&p2sh_p2wsh_ws)).unwrap();
  assert!(ext_p2sh_p2wsh.inputs[0].non_witness_utxo.is_none());
  ext_p2sh_p2wsh.inputs[0].redeem_script = None;
  ext_p2sh_p2wsh.inputs[0].witness_script = None;
  ext_p2sh_p2wsh.inputs[0].final_script_sig = Some(full_p2sh_p2wsh.input[0].script_sig.clone());
  ext_p2sh_p2wsh.inputs[0].final_script_witness = Some(full_p2sh_p2wsh.input[0].witness.clone());
  let ext_p2sh_p2wsh_proof = finalize_bip322_psbt(ext_p2sh_p2wsh).unwrap();
  assert_eq!(ext_p2sh_p2wsh_proof, Proof::Full(full_p2sh_p2wsh));
  assert_valid(ext_p2sh_p2wsh_proof.verify(&p2sh_p2wsh, P2SH_P2WSH_2OF2_MESSAGE));

  // Externally finalized bare P2SH PoF input missing non_witness_utxo (only witness_utxo,
  // with redeem_script cleared) is rejected per BIP-174 rather than producing an unverifiable PoF.
  let bare_p2sh_prevout = TxOut {
    value: Amount::from_sat(100_000),
    script_pubkey: bare_p2sh.script_pubkey(),
  };
  let mut bare_p2sh_pof = create_bip322_psbt_with_options(
    &pof_addr,
    POF_P2TR_MESSAGE,
    &[ProofInput {
      outpoint: OutPoint {
        txid: "3333333333333333333333333333333333333333333333333333333333333333"
          .parse()
          .unwrap(),
        vout: 0,
      },
      prevout: bare_p2sh_prevout,
      prev_tx: None,
      private_keys: Vec::new(),
      witness_script: None,
    }],
    SignOptions::new(),
  )
  .unwrap();
  bare_p2sh_pof.inputs[0].final_script_witness = signed_pof.inputs[0].final_script_witness.clone();
  bare_p2sh_pof.inputs[1].final_script_sig = Some(ScriptBuf::from_bytes(vec![0x51]));
  assert!(matches!(
    finalize_bip322_psbt(bare_p2sh_pof),
    Err(Error::ToSignInvalid)
  ));

  // Externally finalized bare non-witness/non-P2SH script (OP_TRUE) carrying a witness is rejected.
  let (_, mut bare_script_pof) =
    pof_with_bare_proof_input(ScriptBuf::from_bytes(vec![opcodes::OP_TRUE.to_u8()]));
  bare_script_pof.inputs[1].final_script_sig = Some(ScriptBuf::from_bytes(vec![0x51]));
  bare_script_pof.inputs[1].final_script_witness = Some(Witness::from_slice(&[b"stray"]));
  assert!(matches!(
    finalize_bip322_psbt(bare_script_pof),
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

  // Unprefixed transaction with > MAX_WITNESS_ITEMS witness items runs Basic
  // validation before returning Inconclusive: wrong prevout -> Invalid even on
  // v2, matching v2 to_spend -> Inconclusive.
  let mut over_limit_tx =
    Transaction::try_from(sign_full(&segwit, "m", &[pk(WIF_PRIVATE_KEY)], None).unwrap()).unwrap();
  over_limit_tx.input[0].witness = Witness::from_slice(&vec![Vec::new(); MAX_WITNESS_ITEMS + 1]);
  let over_limit_tx_b64 =
    general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&over_limit_tx));
  let (v0_variant, v0_verdict) = verify(&segwit, "m", &over_limit_tx_b64);
  assert_eq!(v0_variant, Variant::Full);
  assert!(v0_verdict.is_invalid(), "got {v0_verdict:?}");

  // Wrong to_spend for v2_addr -> Invalid (Basic validation runs before upgradeable rules).
  let (v2_variant, v2_wrong_verdict) = verify(&v2_addr, "m", &over_limit_tx_b64);
  assert_eq!(v2_variant, Variant::Full);
  assert!(v2_wrong_verdict.is_invalid(), "got {v2_wrong_verdict:?}");

  // Matching to_spend for v2_addr -> Inconclusive (unknown witness version).
  let mut v2_tx = create_to_sign(&create_to_spend(&v2_addr, "m"), None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  v2_tx.input[0].witness = Witness::from_slice(&vec![Vec::new(); MAX_WITNESS_ITEMS + 1]);
  let v2_tx_b64 = general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&v2_tx));
  let (v2_variant, v2_verdict) = verify(&v2_addr, "m", &v2_tx_b64);
  assert_eq!(v2_variant, Variant::Full);
  assert!(v2_verdict.is_inconclusive(), "got {v2_verdict:?}");
  let parsed = Proof::from_base64(&v2_tx_b64).unwrap();
  assert!(parsed.verify(&v2_addr, "m").is_inconclusive());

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

  // Empty input and non-65-byte non-witness inputs starting with a BIP-137 flag byte
  // classify as Variant::Simple (never panicking or misrouting to Variant::Legacy).
  assert!(matches!(Proof::from_base64(""), Err(Error::InvalidWitness)));
  let (empty_variant, empty_verdict) = verify(&segwit, "hello", "");
  assert_eq!(empty_variant, Variant::Simple);
  assert!(matches!(
    empty_verdict,
    Verification::Invalid(Error::InvalidWitness)
  ));

  let short_flag_b64 = general_purpose::STANDARD.encode([27u8, 0xff]);
  assert!(matches!(
    Proof::from_base64(&short_flag_b64),
    Err(Error::InvalidWitness)
  ));
  let (short_variant, short_verdict) = verify(&segwit, "hello", &short_flag_b64);
  assert_eq!(short_variant, Variant::Simple);
  assert!(matches!(
    short_verdict,
    Verification::Invalid(Error::InvalidWitness)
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

  // Multi-byte UTF-8 straddling byte 256 in truncate_for_error backs off to a valid char boundary.
  let utf8_straddle = format!("{}\u{1F600}tail", "a".repeat(255));
  let truncated = crate::error::truncate_for_error(&utf8_straddle);
  assert!(truncated.starts_with(&"a".repeat(255)));
  assert!(!truncated.contains('\u{1F600}'));
  assert!(truncated.ends_with(&format!("... ({} bytes)", utf8_straddle.len())));

  // Pre-decode length check runs before Base64 decoding: oversized invalid Base64 returns
  // ToSignInvalid rather than SignatureDecode.
  let oversized_invalid_b64 = "!".repeat(MAX_ENCODED_SIZE + 1);
  assert!(matches!(
    Proof::from_base64(&oversized_invalid_b64),
    Err(Error::ToSignInvalid)
  ));
  let (variant, verdict) = verify(&addr(SEGWIT_ADDRESS), "m", &oversized_invalid_b64);
  assert_eq!(variant, Variant::Simple);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // Exact MAX_ENCODING_SIZE (4_000_000 decoded bytes / MAX_ENCODED_SIZE Base64 chars)
  // passes both size guards and reaches consensus decoding (failing with TrailingBytes).
  let exact_limit_bytes = vec![0u8; MAX_ENCODING_SIZE];
  let exact_limit_b64 = general_purpose::STANDARD.encode(&exact_limit_bytes);
  assert_eq!(exact_limit_b64.len(), MAX_ENCODED_SIZE);
  assert!(matches!(
    Proof::from_base64(&exact_limit_b64),
    Err(Error::TrailingBytes)
  ));
  let (variant, verdict) = verify(&addr(SEGWIT_ADDRESS), "m", &exact_limit_b64);
  assert_eq!(variant, Variant::Simple);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::TrailingBytes)
  ));

  // Post-decode bytes.len() > MAX_ENCODING_SIZE guard: MAX_ENCODED_SIZE 'A' chars decode to
  // 4_000_002 bytes (> MAX_ENCODING_SIZE = 4_000_000) while passing the encoded-length check.
  let post_decode_over = "A".repeat(MAX_ENCODED_SIZE);
  assert_eq!(
    general_purpose::STANDARD
      .decode(&post_decode_over)
      .unwrap()
      .len(),
    MAX_ENCODING_SIZE + 2
  );
  assert!(matches!(
    Proof::from_base64(&post_decode_over),
    Err(Error::ToSignInvalid)
  ));
  let (variant, verdict) = verify(&addr(SEGWIT_ADDRESS), "m", &post_decode_over);
  assert_eq!(variant, Variant::Simple);
  assert!(matches!(
    verdict,
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // has_base64_psbt_magic: < 8 chars returns false, and all 4 top-2-bit patterns of the 6th byte
  // (00, 01, 10, 11) match Base64-encoded "psbt\xff".
  assert!(!crate::message::has_base64_psbt_magic("cHNidP8"));
  for sixth in [0x00_u8, 0x40, 0x80, 0xc0] {
    let encoded = general_purpose::STANDARD.encode([b'p', b's', b'b', b't', 0xff, sixth]);
    assert!(
      crate::message::has_base64_psbt_magic(&encoded),
      "expected PSBT magic match for 6th byte 0x{sixth:02x} ({encoded})"
    );
  }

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

#[test]
fn proof_claimed_utxos_resolves_segwit_legacy_and_inherited_non_witness_utxos() {
  // Non-PoF variants return an empty list.
  let simple = sign_simple(&addr(SEGWIT_ADDRESS), "msg", &[pk(WIF_PRIVATE_KEY)], None).unwrap();
  let full = sign_full(&addr(SEGWIT_ADDRESS), "msg", &[pk(WIF_PRIVATE_KEY)], None).unwrap();
  let legacy = sign_legacy(&addr(LEGACY_ADDRESS), "msg", &pk(WIF_PRIVATE_KEY)).unwrap();
  assert!(simple.claimed_utxos().unwrap().is_empty());
  assert!(full.claimed_utxos().unwrap().is_empty());
  assert!(legacy.claimed_utxos().unwrap().is_empty());

  // PoF with a SegWit UTXO and two legacy UTXOs from the same previous transaction.
  let legacy_addr = addr(LEGACY_ADDRESS);
  let prev_tx = Transaction {
    version: Version::TWO,
    lock_time: LockTime::ZERO,
    input: vec![TxIn {
      previous_output: OutPoint {
        txid: "1111111111111111111111111111111111111111111111111111111111111111"
          .parse()
          .unwrap(),
        vout: 0,
      },
      script_sig: ScriptBuf::new(),
      sequence: Sequence::MAX,
      witness: Witness::new(),
    }],
    output: vec![
      TxOut {
        value: Amount::from_sat(12_000),
        script_pubkey: legacy_addr.script_pubkey(),
      },
      TxOut {
        value: Amount::from_sat(34_000),
        script_pubkey: legacy_addr.script_pubkey(),
      },
    ],
  };
  let prev_txid = prev_tx.compute_txid();
  let segwit_input = pof_p2tr_proof_input();
  let legacy_in_0 = ProofInput {
    outpoint: OutPoint {
      txid: prev_txid,
      vout: 0,
    },
    prevout: prev_tx.output[0].clone(),
    prev_tx: Some(prev_tx.clone()),
    private_keys: vec![pk(WIF_PRIVATE_KEY)],
    witness_script: None,
  };
  let legacy_in_1 = ProofInput {
    outpoint: OutPoint {
      txid: prev_txid,
      vout: 1,
    },
    prevout: prev_tx.output[1].clone(),
    prev_tx: Some(prev_tx),
    private_keys: vec![pk(WIF_PRIVATE_KEY)],
    witness_script: None,
  };

  // Minimum 2-input PoF (challenge + 1 proven UTXO) succeeds in claimed_utxos.
  let two_input_pof = sign_pof(
    &addr(POF_P2TR_ADDRESS),
    POF_P2TR_MESSAGE,
    &[pk(POF_P2TR_CHALLENGE_KEY)],
    None,
    std::slice::from_ref(&segwit_input),
  )
  .unwrap();
  assert_eq!(
    two_input_pof.claimed_utxos().unwrap(),
    vec![ClaimedUtxo {
      outpoint: segwit_input.outpoint,
      prevout: segwit_input.prevout.clone(),
    }]
  );

  let proof = sign_pof(
    &addr(POF_P2TR_ADDRESS),
    POF_P2TR_MESSAGE,
    &[pk(POF_P2TR_CHALLENGE_KEY)],
    None,
    &[
      segwit_input.clone(),
      legacy_in_0.clone(),
      legacy_in_1.clone(),
    ],
  )
  .unwrap();
  assert!(proof
    .verify(&addr(POF_P2TR_ADDRESS), POF_P2TR_MESSAGE)
    .is_valid());

  let expected = vec![
    ClaimedUtxo {
      outpoint: segwit_input.outpoint,
      prevout: segwit_input.prevout,
    },
    ClaimedUtxo {
      outpoint: legacy_in_0.outpoint,
      prevout: legacy_in_0.prevout,
    },
    ClaimedUtxo {
      outpoint: legacy_in_1.outpoint,
      prevout: legacy_in_1.prevout,
    },
  ];
  assert_eq!(proof.claimed_utxos().unwrap(), expected);

  // Drop the duplicate non_witness_utxo on input 3 so it must inherit from input 2.
  let mut inherited_psbt = proof.as_psbt().unwrap().clone();
  inherited_psbt.inputs[3].non_witness_utxo = None;
  let inherited_proof = Proof::ProofOfFunds(inherited_psbt);
  assert!(inherited_proof
    .verify(&addr(POF_P2TR_ADDRESS), POF_P2TR_MESSAGE)
    .is_valid());
  assert_eq!(inherited_proof.claimed_utxos().unwrap(), expected);

  // Missing prevout on a claimed input is rejected.
  let mut missing_utxo = proof.as_psbt().unwrap().clone();
  missing_utxo.inputs[1].witness_utxo = None;
  assert!(matches!(
    Proof::ProofOfFunds(missing_utxo).claimed_utxos(),
    Err(Error::ToSignInvalid)
  ));

  // Single-input PSBT is not a valid PoF.
  let single = create_bip322_psbt(&addr(SEGWIT_ADDRESS), "msg", None).unwrap();
  assert!(matches!(
    Proof::ProofOfFunds(single).claimed_utxos(),
    Err(Error::ToSignInvalid)
  ));

  // verify_detailed, verify_pof_with_utxos, and verify_psbt_with_utxos return
  // the exact claimed UTXOs in a single pass when Valid, and empty otherwise.
  let pof_addr = addr(POF_P2TR_ADDRESS);
  let pof_str = inherited_proof.to_string();

  let report = verify_detailed(&pof_addr, POF_P2TR_MESSAGE, &pof_str);
  assert_eq!(report.variant, Variant::ProofOfFunds);
  assert_valid(report.verification);
  assert_eq!(report.claimed_utxos, expected);

  let (verdict, utxos) = verify_pof_with_utxos(&pof_addr, POF_P2TR_MESSAGE, &pof_str);
  assert_valid(verdict);
  assert_eq!(utxos, expected);

  let (verdict, utxos) = verify_psbt_with_utxos(
    &pof_addr,
    POF_P2TR_MESSAGE,
    inherited_proof.as_psbt().unwrap(),
  );
  assert_valid(verdict);
  assert_eq!(utxos, expected);

  // Invalid PoF (wrong message) returns empty claimed_utxos.
  let invalid_report = verify_detailed(&pof_addr, "wrong message", &pof_str);
  assert_eq!(invalid_report.variant, Variant::ProofOfFunds);
  assert!(invalid_report.verification.is_invalid());
  assert!(invalid_report.claimed_utxos.is_empty());
  let (invalid_verdict, invalid_utxos) = verify_pof_with_utxos(&pof_addr, "wrong", &pof_str);
  assert!(invalid_verdict.is_invalid());
  assert!(invalid_utxos.is_empty());

  // Inconclusive PoF (unknown witness version on a proven input) returns empty claimed_utxos.
  let (inc_addr, mut inc_psbt) = pof_with_p2wpkh_challenge(&[pof_p2tr_proof_input()]);
  inc_psbt.inputs[1]
    .witness_utxo
    .as_mut()
    .unwrap()
    .script_pubkey =
    ScriptBuf::from_hex("52200000000000000000000000000000000000000000000000000000000000000000")
      .unwrap();
  let (inc_verdict, inc_utxos) = verify_psbt_with_utxos(&inc_addr, POF_P2TR_MESSAGE, &inc_psbt);
  assert!(inc_verdict.is_inconclusive());
  assert!(inc_utxos.is_empty());
  let inc_report = verify_detailed(
    &inc_addr,
    POF_P2TR_MESSAGE,
    &Proof::ProofOfFunds(inc_psbt).to_string(),
  );
  assert_eq!(inc_report.variant, Variant::ProofOfFunds);
  assert!(inc_report.verification.is_inconclusive());
  assert!(inc_report.claimed_utxos.is_empty());

  // Non-PoF proofs return empty claimed_utxos from verify_detailed.
  let simple_report = verify_detailed(&addr(SEGWIT_ADDRESS), "msg", &simple.to_string());
  assert_eq!(simple_report.variant, Variant::Simple);
  assert_valid(simple_report.verification);
  assert!(simple_report.claimed_utxos.is_empty());
}

#[test]
fn lock_params_verification_and_verify_report_timelock_helpers() {
  // Default (0, 0) is both zero and unconstrained.
  let zero = LockParams::default();
  assert!(zero.is_zero());
  assert!(zero.is_unconstrained());

  // BIP-68 disabled sequences (Sequence::MAX, ENABLE_LOCKTIME_NO_RBF) with
  // lock_time == 0 are unconstrained (not zero).
  for seq in [
    Sequence::MAX,
    Sequence::ENABLE_LOCKTIME_NO_RBF,
    Sequence::ENABLE_RBF_NO_LOCKTIME,
    Sequence(0x0040_0000), // time-based flag set, 0 seconds
  ] {
    let locks = LockParams {
      lock_time: LockTime::ZERO,
      sequence: seq,
    };
    assert!(!locks.is_zero(), "{seq:?}");
    assert!(locks.is_unconstrained(), "{seq:?} should be unconstrained");
  }

  // Active absolute or relative timelocks are neither zero nor unconstrained.
  for locks in [
    LockParams {
      lock_time: LockTime::from_height(800_000).unwrap(),
      sequence: Sequence::ZERO,
    },
    LockParams {
      lock_time: LockTime::from_height(800_000).unwrap(),
      sequence: Sequence::MAX,
    },
    LockParams {
      lock_time: LockTime::ZERO,
      sequence: Sequence(1),
    },
    LockParams {
      lock_time: LockTime::ZERO,
      sequence: Sequence(0x0040_0001),
    },
  ] {
    assert!(!locks.is_zero(), "{locks:?}");
    assert!(!locks.is_unconstrained(), "{locks:?} should be timelocked");
  }

  let valid_unconstrained = Verification::valid();
  assert!(valid_unconstrained.is_valid());
  assert!(valid_unconstrained.is_valid_unconstrained());
  assert!(valid_unconstrained.into_unconstrained_result().is_ok());

  let valid_timelocked = Verification::Valid {
    time: LockTime::from_height(850_000).unwrap(),
    age: Sequence(144),
  };
  assert!(valid_timelocked.is_valid());
  assert!(!valid_timelocked.is_valid_unconstrained());
  assert!(matches!(
    valid_timelocked.into_unconstrained_result(),
    Err(VerifyError::Invalid {
      source: Error::Timelocked {
        lock_time,
        sequence: Sequence(144),
      }
    }) if lock_time == LockTime::from_height(850_000).unwrap()
  ));

  assert!(!Verification::Inconclusive.is_valid_unconstrained());
  assert!(matches!(
    Verification::Inconclusive.into_unconstrained_result(),
    Err(VerifyError::Inconclusive)
  ));

  // VerifyReport forwarding helpers.
  let segwit = addr(SEGWIT_ADDRESS);
  let key = pk(WIF_PRIVATE_KEY);
  let simple = sign_simple(&segwit, "hello", &[key], None)
    .unwrap()
    .to_string();
  let report = verify_detailed(&segwit, "hello", &simple);
  assert!(report.is_valid());
  assert!(report.is_valid_unconstrained());
  assert!(!report.is_inconclusive());
  assert!(!report.is_invalid());
  assert!(report.lock_params().unwrap().is_zero());
  assert!(report.error().is_none());
  assert!(report.into_unconstrained_result().is_ok());

  let bad_report = verify_detailed(&segwit, "wrong", &simple);
  assert!(!bad_report.is_valid());
  assert!(!bad_report.is_valid_unconstrained());
  assert!(!bad_report.is_inconclusive());
  assert!(bad_report.is_invalid());
  assert_eq!(bad_report.lock_params(), None);
  assert!(bad_report.error().is_some());
  assert!(matches!(
    bad_report.into_unconstrained_result(),
    Err(VerifyError::Invalid { .. })
  ));

  let bad_report_res = verify_detailed(&segwit, "wrong", &simple);
  assert!(matches!(
    bad_report_res.into_result(),
    Err(VerifyError::Invalid { .. })
  ));

  // Timelocked VerifyReport forwards non-default LockParams and rejects unconstrained checks.
  let timelocks = LockParams {
    lock_time: LockTime::from_height(850_000).unwrap(),
    sequence: Sequence(144),
  };
  let timelocked_full = sign_full_with_options(
    &segwit,
    "locked-report",
    &[key],
    SignOptions::new().locks(timelocks),
  )
  .unwrap()
  .to_string();
  let locked_report = verify_detailed(&segwit, "locked-report", &timelocked_full);
  assert!(locked_report.is_valid());
  assert!(!locked_report.is_valid_unconstrained());
  assert_eq!(locked_report.lock_params(), Some(timelocks));
  assert!(matches!(
    locked_report.into_unconstrained_result(),
    Err(VerifyError::Invalid {
      source: Error::Timelocked {
        lock_time,
        sequence: Sequence(144),
      }
    }) if lock_time == timelocks.lock_time
  ));
}

#[test]
fn verifier_policy_rejects_pof_pre_decode_enforces_timelocks_and_selective_compat() {
  use crate::compat::DetectedVariant;

  let segwit = addr(SEGWIT_ADDRESS);
  let nested = addr(NESTED_SEGWIT_ADDRESS);
  let key = pk(WIF_PRIVATE_KEY);
  let nested_key = pk(NESTED_SEGWIT_WIF_PRIVATE_KEY);

  // Pre-decode PoF opt-out: rejects both `pof` prefix (even with invalid/huge
  // Base64) and unprefixed Base64 PSBT magic before decoding.
  let auth = Verifier::new()
    .allow_compat(true)
    .allow_proof_of_funds(false)
    .require_unconstrained(true);

  for pof_payload in [
    "pof!!!not-valid-base64!!!".to_owned(),
    format!("pof{}", "A".repeat(MAX_POF_ENCODED_SIZE + 100)),
    format!("{}AAAA", general_purpose::STANDARD.encode(b"psbt\xff\x00")),
    sign_pof(
      &addr(POF_P2TR_ADDRESS),
      POF_P2TR_MESSAGE,
      &[pk(POF_P2TR_CHALLENGE_KEY)],
      None,
      &[pof_p2tr_proof_input()],
    )
    .unwrap()
    .to_string(),
  ] {
    let report = auth.verify(&segwit, "msg", &pof_payload);
    assert_eq!(
      report.variant,
      DetectedVariant::Standard(Variant::ProofOfFunds)
    );
    assert!(matches!(
      report.error(),
      Some(Error::VariantNotAllowed {
        variant: Variant::ProofOfFunds
      })
    ));
    assert!(report.claimed_utxos.is_empty());
  }

  // Timelock enforcement on Full and PoF (and clearing claimed_utxos on timelocked PoF).
  let timelocked_full = sign_full_with_options(
    &segwit,
    "locked",
    &[key],
    SignOptions::new().lock_time(LockTime::from_height(900_000).unwrap()),
  )
  .unwrap()
  .to_string();
  assert!(verify(&segwit, "locked", &timelocked_full).1.is_valid());
  let locked_report = auth.verify(&segwit, "locked", &timelocked_full);
  assert!(matches!(
    locked_report.error(),
    Some(Error::Timelocked { .. })
  ));
  assert!(locked_report.into_result().is_err());

  let timelocked_pof = sign_pof_with_options(
    &addr(POF_P2TR_ADDRESS),
    POF_P2TR_MESSAGE,
    &[pk(POF_P2TR_CHALLENGE_KEY)],
    &[pof_p2tr_proof_input()],
    SignOptions::new().sequence(Sequence(10)),
  )
  .unwrap()
  .to_string();
  let pof_locked_report = Verifier::new().require_unconstrained(true).verify(
    &addr(POF_P2TR_ADDRESS),
    POF_P2TR_MESSAGE,
    &timelocked_pof,
  );
  assert!(matches!(
    pof_locked_report.error(),
    Some(Error::Timelocked {
      sequence: Sequence(10),
      ..
    })
  ));
  assert!(pof_locked_report.claimed_utxos.is_empty());

  // Sequence::MAX with LockTime::ZERO is accepted under require_unconstrained(true).
  let seq_max_full = sign_full_with_options(
    &segwit,
    "seq-max",
    &[key],
    SignOptions::new().sequence(Sequence::MAX),
  )
  .unwrap()
  .to_string();
  let seq_max_report = auth.verify(&segwit, "seq-max", &seq_max_full);
  assert!(seq_max_report.is_valid_unconstrained());
  assert!(seq_max_report.into_result().is_ok());

  // Selective compat flags: enable BIP-137 SegWit without Xverse P2shSimple,
  // and vice versa.
  let secp = Secp256k1::new();
  let msg = Message::from_digest(signed_msg_hash_bytes("hi").to_byte_array());
  let (recid, compact) = secp
    .sign_ecdsa_recoverable(&msg, &nested_key.inner)
    .serialize_compact();
  let mut bip137_35 = [0u8; 65];
  bip137_35[0] = 35 + u8::try_from(recid.to_i32()).unwrap();
  bip137_35[1..].copy_from_slice(&compact);
  let bip137_35_b64 = general_purpose::STANDARD.encode(bip137_35);

  let p2sh_simple_sig = sign_full(&nested, "hi", &[nested_key], None)
    .unwrap()
    .as_transaction()
    .unwrap()
    .input[0]
    .witness
    .clone();
  let p2sh_simple_b64 =
    general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&p2sh_simple_sig));

  let only_bip137 = Verifier::new().allow_bip137_segwit(true);
  assert!(only_bip137.verify(&nested, "hi", &bip137_35_b64).is_valid());
  assert!(only_bip137
    .verify(&nested, "hi", &p2sh_simple_b64)
    .is_invalid());

  let only_p2sh_simple = Verifier::new().allow_p2sh_simple(true);
  assert!(only_p2sh_simple
    .verify(&nested, "hi", &p2sh_simple_b64)
    .is_valid());
  assert!(only_p2sh_simple
    .verify(&nested, "hi", &bip137_35_b64)
    .is_invalid());

  // Compat flags are gated by their parent variant family (`allow_simple` /
  // `allow_legacy`).
  assert!(matches!(
    Verifier::new()
      .allow_simple(false)
      .allow_p2sh_simple(true)
      .verify(&nested, "hi", &p2sh_simple_b64)
      .error(),
    Some(Error::VariantNotAllowed {
      variant: Variant::Simple
    })
  ));
  assert!(matches!(
    Verifier::new()
      .allow_legacy(false)
      .allow_bip137_segwit(true)
      .verify(&nested, "hi", &bip137_35_b64)
      .error(),
    Some(Error::VariantNotAllowed {
      variant: Variant::Legacy
    })
  ));

  // Disallowing Simple / Full / Legacy individually (both prefixed and unprefixed).
  let simple_proof = sign_simple(&segwit, "m", &[key], None).unwrap();
  let full_proof = sign_full(&segwit, "m", &[key], None).unwrap();
  let legacy_addr = addr(LEGACY_ADDRESS);
  let legacy_str = sign_legacy(&legacy_addr, "m", &key).unwrap().to_string();
  for sig in [
    simple_proof.to_string(),
    simple_proof.to_unprefixed_base64(),
  ] {
    assert!(matches!(
      Verifier::new()
        .allow_simple(false)
        .verify(&segwit, "m", &sig)
        .error(),
      Some(Error::VariantNotAllowed {
        variant: Variant::Simple
      })
    ));
  }
  for sig in [full_proof.to_string(), full_proof.to_unprefixed_base64()] {
    assert!(matches!(
      Verifier::new()
        .allow_full(false)
        .verify(&segwit, "m", &sig)
        .error(),
      Some(Error::VariantNotAllowed {
        variant: Variant::Full
      })
    ));
  }
  assert!(matches!(
    Verifier::new()
      .allow_legacy(false)
      .verify(&legacy_addr, "m", &legacy_str)
      .error(),
    Some(Error::VariantNotAllowed {
      variant: Variant::Legacy
    })
  ));

  // Pre-decode policy bounds for restrictive verifiers:
  // 1) PoF-only verifier rejects unprefixed invalid Base64 before decoding.
  let pof_only = Verifier::new()
    .allow_simple(false)
    .allow_full(false)
    .allow_legacy(false);
  assert!(matches!(
    pof_only.verify(&segwit, "m", "!!!not-base64!!!").error(),
    Some(Error::VariantNotAllowed {
      variant: Variant::Simple
    })
  ));
  // 2) Legacy-only verifier accepts 88-char legacy signatures and rejects > MAX_LEGACY_ENCODED_SIZE
  //    before Base64 decoding.
  let legacy_only = Verifier::new()
    .allow_simple(false)
    .allow_full(false)
    .allow_proof_of_funds(false);
  assert_eq!(legacy_str.len(), MAX_LEGACY_ENCODED_SIZE);
  assert!(legacy_only
    .verify(&legacy_addr, "m", &legacy_str)
    .is_valid());
  let over_legacy_b64 = "!".repeat(MAX_LEGACY_ENCODED_SIZE + 1);
  let over_legacy_report = legacy_only.verify(&legacy_addr, "m", &over_legacy_b64);
  assert_eq!(
    over_legacy_report.variant,
    DetectedVariant::Standard(Variant::Legacy)
  );
  assert!(matches!(
    over_legacy_report.error(),
    Some(Error::EncodedSignatureTooLong {
      length,
      max: MAX_LEGACY_ENCODED_SIZE,
    }) if *length == MAX_LEGACY_ENCODED_SIZE + 1
  ));

  assert_eq!(Verifier::default(), Verifier::new());

  // Unprefixed Base64 witness with 166 items starts with "pof" (0xa6 0x87 0xc0...)
  // and has len % 4 == 0: must NOT be misclassified as a `pof` prefix.
  let mut w166 = Witness::new();
  w166.push(vec![0xc0u8; 0x87]);
  for _ in 1..166 {
    w166.push::<&[u8]>(&[]);
  }
  let w166_b64 = general_purpose::STANDARD.encode(bitcoin::consensus::serialize(&w166));
  assert!(w166_b64.starts_with(POF_SIGNATURE_PREFIX));
  assert_eq!(w166_b64.len() % 4, 0);
  let report = Verifier::new()
    .allow_proof_of_funds(false)
    .verify(&segwit, "m", &w166_b64);
  assert_eq!(report.variant, DetectedVariant::Standard(Variant::Simple));
  assert!(matches!(report.error(), Some(Error::InvalidWitness)));
  // Also exercise strip_variant_prefix directly via verify_simple and Proof::from_base64_for_variant.
  assert!(matches!(
    verify_simple(&segwit, "m", &w166_b64),
    Verification::Invalid(Error::InvalidWitness)
  ));
  assert!(Proof::from_base64_for_variant(&w166_b64, Variant::Simple).is_ok());
}

#[test]
fn verifier_allow_interpreter_false_skips_miniscript_while_keeping_templates() {
  let secp = Secp256k1::new();
  let key = pk(WIF_PRIVATE_KEY);
  let pubkey = key.public_key(&secp);

  // Non-template P2WSH `<pk> OP_CHECKSIG` with an invalid signature:
  // default Verifier runs miniscript::Interpreter and returns Invalid,
  // while allow_interpreter(false) skips miniscript and returns Inconclusive
  // across prefixed & unprefixed Simple and Full proofs.
  let pk_script = ScriptBuf::builder()
    .push_key(&pubkey)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();
  let p2wsh_addr = Address::p2wsh(&pk_script, bitcoin::Network::Bitcoin);
  let bad_sig = [0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x01, 0x01];
  let bad_witness = Witness::from_slice(&[bad_sig.as_slice(), pk_script.as_bytes()]);
  let bad_simple = Proof::Simple(bad_witness.clone());
  let bad_full = Proof::Full(
    create_to_sign_tx(
      &create_to_spend(&p2wsh_addr, "no-interp"),
      ScriptBuf::new(),
      bad_witness,
      LockParams::default(),
    )
    .unwrap(),
  );

  let with_interp = Verifier::new();
  let no_interp = Verifier::new().allow_interpreter(false);

  for sig in [
    bad_simple.to_string(),
    bad_simple.to_unprefixed_base64(),
    bad_full.to_string(),
    bad_full.to_unprefixed_base64(),
  ] {
    assert!(with_interp
      .verify(&p2wsh_addr, "no-interp", &sig)
      .is_invalid());
    assert!(no_interp
      .verify(&p2wsh_addr, "no-interp", &sig)
      .is_inconclusive());
  }

  // Annexed non-template tapscript with SIGHASH_NONE: default verifier catches
  // the bad sighash via verify_taproot_annex_required_rules -> Invalid, while
  // allow_interpreter(false) skips miniscript -> Inconclusive.
  let keypair = Keypair::from_secret_key(&secp, &key.inner);
  let (xonly, _) = XOnlyPublicKey::from_keypair(&keypair);
  let tapscript = ScriptBuf::builder()
    .push_x_only_key(&xonly)
    .push_opcode(opcodes::all::OP_CHECKSIGVERIFY)
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .into_script();
  let (p2tr_addr, mut tx, sig, cb) = p2tr_script_path_spend(&tapscript, &key, TapSighashType::None);
  tx.input[0].witness =
    Witness::from_slice(&[sig.to_vec(), tapscript.as_bytes().to_vec(), cb, vec![0x50]]);
  let annexed_full = Proof::Full(tx).to_string();
  assert!(with_interp
    .verify(&p2tr_addr, "foo", &annexed_full)
    .is_invalid());
  assert!(no_interp
    .verify(&p2tr_addr, "foo", &annexed_full)
    .is_inconclusive());

  // Proof of Funds with a non-template P2WSH proof input carrying an invalid
  // signature: default Verifier -> Invalid via interpreter,
  // allow_interpreter(false) -> Inconclusive.
  let (pof_addr, mut pof_psbt) = pof_with_p2wpkh_challenge(&[pof_p2tr_proof_input()]);
  pof_psbt.inputs[1]
    .witness_utxo
    .as_mut()
    .unwrap()
    .script_pubkey = ScriptBuf::new_p2wsh(&pk_script.wscript_hash());
  pof_psbt.inputs[1].final_script_witness = Some(Witness::from_slice(&[
    bad_sig.as_slice(),
    pk_script.as_bytes(),
  ]));
  let pof_str = Proof::ProofOfFunds(pof_psbt).to_string();
  assert!(with_interp
    .verify(&pof_addr, POF_P2TR_MESSAGE, &pof_str)
    .is_invalid());
  assert!(no_interp
    .verify(&pof_addr, POF_P2TR_MESSAGE, &pof_str)
    .is_inconclusive());

  // Standard templates still verify normally when allow_interpreter(false).
  let segwit = addr(SEGWIT_ADDRESS);
  let valid_simple = sign_simple(&segwit, "ok", &[key], None)
    .unwrap()
    .to_string();
  assert!(no_interp
    .verify(&segwit, "ok", &valid_simple)
    .is_valid_unconstrained());
  assert!(no_interp
    .verify(&segwit, "wrong", &valid_simple)
    .is_invalid());

  // Static checks (e.g. OP_CODESEPARATOR) still reject as Invalid even when
  // allow_interpreter(false).
  let codesep_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_CODESEPARATOR)
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .into_script();
  let codesep_addr = Address::p2wsh(&codesep_script, bitcoin::Network::Bitcoin);
  let codesep_simple = Proof::Simple(Witness::from_slice(&[codesep_script.as_bytes()])).to_string();
  assert!(matches!(
    no_interp
      .verify(&codesep_addr, "m", &codesep_simple)
      .error(),
    Some(Error::CodeSeparator)
  ));
}
