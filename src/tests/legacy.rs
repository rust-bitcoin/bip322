use super::fixtures::*;
use super::*;
use pretty_assertions::assert_eq;

#[test]
fn signature_decode_error() {
  assert_eq!(
    match crate::verify::verify_simple(
      &addr(TAPROOT_ADDRESS),
      "Hello World",
      "invalid signature not in base64 encoding"
    ) {
      Verification::Invalid(error) => error.to_string(),
      other => panic!("got {other:?}"),
    },
    "Decode error for signature `invalid signature not in base64 encoding`"
  );

  assert_eq!(
    match crate::verify::verify_simple(&addr(TAPROOT_ADDRESS), "Hello World", "smpAkcwRAIgM2gBAQqvZX15ZiysmKmQpDrG83avLIT492QBzLnQIxYCIBaTpOaD20qRlEylyxFSeEA2ba9YOixpX8z46TSDtS40ASECx/EgAxlkQpQ9hYjgGu6EBCPMVPwVIVJqO4XCsMvViH") {
      Verification::Invalid(error) => error.to_string(),
      other => panic!("got {other:?}"),
    },
    "Decode error for signature `AkcwRAIgM2gBAQqvZX15ZiysmKmQpDrG83avLIT492QBzLnQIxYCIBaTpOaD20qRlEylyxFSeEA2ba9YOixpX8z46TSDtS40ASECx/EgAxlkQpQ9hYjgGu6EBCPMVPwVIVJqO4XCsMvViH`"
  )
}

#[test]
fn roundtrip_legacy() {
  assert!(crate::verify::verify_legacy(
    &addr(LEGACY_ADDRESS),
    "Hello World",
    &crate::sign::sign_legacy(&addr(LEGACY_ADDRESS), "Hello World", &pk(WIF_PRIVATE_KEY))
      .unwrap()
      .to_string()
  )
  .is_valid(),);
}

#[test]
fn roundtrip_legacy_typed() {
  let address = Address::from_str(LEGACY_ADDRESS).unwrap().assume_checked();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let signature =
    MessageSignature::try_from(crate::sign::sign_legacy(&address, "foo", &private_key).unwrap())
      .unwrap();

  assert!(crate::verify::verify_legacy_signature(&address, "foo", &signature).is_valid());
}

#[test]
fn verify_legacy_rejects_invalid_proofs() {
  let address = Address::from_str(LEGACY_ADDRESS).unwrap().assume_checked();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let other_key = PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap();
  let other_address = Address::p2pkh(
    other_key.public_key(&Secp256k1::new()),
    bitcoin::Network::Bitcoin,
  );
  let segwit_address = Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked();

  let signature =
    MessageSignature::try_from(crate::sign::sign_legacy(&address, "foo", &private_key).unwrap())
      .unwrap();
  let encoded = crate::sign::sign_legacy(&addr(LEGACY_ADDRESS), "foo", &pk(WIF_PRIVATE_KEY))
    .unwrap()
    .to_string();

  // Wrong message recovers a different public key and fails key matching.
  assert!(matches!(
    crate::verify::verify_legacy_signature(&address, "bar", &signature),
    Verification::Invalid(Error::PublicKeyMismatch)
  ));
  assert!(matches!(
    crate::verify::verify_legacy(&addr(LEGACY_ADDRESS), "bar", &encoded),
    Verification::Invalid(Error::PublicKeyMismatch)
  ));

  // Signature from an unrelated P2PKH key must not verify for the victim address.
  let attacker_sig = MessageSignature::try_from(
    crate::sign::sign_legacy(&other_address, "foo", &other_key).unwrap(),
  )
  .unwrap();
  let attacker_encoded =
    crate::sign::sign_legacy(&other_address, "foo", &pk(NESTED_SEGWIT_WIF_PRIVATE_KEY))
      .unwrap()
      .to_string();
  assert!(matches!(
    crate::verify::verify_legacy_signature(&address, "foo", &attacker_sig),
    Verification::Invalid(Error::PublicKeyMismatch)
  ));
  assert!(matches!(
    crate::verify::verify_legacy(&addr(LEGACY_ADDRESS), "foo", &attacker_encoded),
    Verification::Invalid(Error::PublicKeyMismatch)
  ));

  // Non-P2PKH addresses are unsupported by BIP-137 legacy verification.
  assert!(matches!(
    crate::verify::verify_legacy_signature(&segwit_address, "foo", &signature),
    Verification::Invalid(Error::UnsupportedAddress { .. })
  ));
  assert!(matches!(
    crate::verify::verify_legacy(&addr(SEGWIT_ADDRESS), "foo", &encoded),
    Verification::Invalid(Error::UnsupportedAddress { .. })
  ));
}

#[test]
fn sign_legacy_rejects_mismatched_key_and_unsupported_address() {
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  assert!(matches!(
    crate::sign::sign_legacy(
      &Address::from_str(LEGACY_ADDRESS).unwrap().assume_checked(),
      "foo",
      &PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap(),
    ),
    Err(Error::PublicKeyMismatch)
  ));
  assert!(matches!(
    crate::sign::sign_legacy(
      &Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked(),
      "foo",
      &private_key,
    ),
    Err(Error::UnsupportedAddress { .. })
  ));
}

#[test]
fn legacy_address_rejects_simple_proof() {
  assert!(matches!(
    crate::verify::verify_simple(&addr(LEGACY_ADDRESS), "", "AkcwRAIgM2gBAQqvZX15ZiysmKmQpDrG83avLIT492QBzLnQIxYCIBaTpOaD20qRlEylyxFSeEA2ba9YOixpX8z46TSDtS40ASECx/EgAxlkQpQ9hYjgGu6EBCPMVPwVIVJqO4XCsMvViHI="),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
}

#[test]
fn legacy_and_v0_opcode_limit_is_enforced() {
  let script_with_ops = |non_push_ops| {
    // Use OP_16 (the highest push-only opcode) to ensure push opcodes do not
    // count toward MAX_OPS_PER_SCRIPT.
    let mut builder = ScriptBuf::builder().push_opcode(opcodes::all::OP_PUSHNUM_16);
    for _ in 0..non_push_ops {
      builder = builder.push_opcode(opcodes::all::OP_0NOTEQUAL);
    }
    builder.into_script()
  };

  for (non_push_ops, within_limit) in [(MAX_OPS_PER_SCRIPT, true), (MAX_OPS_PER_SCRIPT + 1, false)]
  {
    let script = script_with_ops(non_push_ops);
    let p2wsh = Address::p2wsh(&script, bitcoin::Network::Bitcoin);
    let to_spend = create_to_spend(&p2wsh, "foo");
    let mut tx = create_to_sign(&to_spend, None, LockParams::default())
      .unwrap()
      .unsigned_tx;
    tx.input[0].witness = Witness::from_slice(&[script.as_bytes().to_vec()]);
    let result = verify_transaction(&p2wsh, "foo", &tx);
    if within_limit {
      assert!(
        matches!(result, Verification::Inconclusive),
        "P2WSH with {non_push_ops} ops: {result:?}"
      );
    } else {
      assert!(
        matches!(result, Verification::Invalid(Error::InvalidWitness)),
        "P2WSH with {non_push_ops} ops: {result:?}"
      );
    }

    let p2sh = Address::p2sh(&script, bitcoin::Network::Bitcoin).unwrap();
    let to_spend = create_to_spend(&p2sh, "foo");
    let mut tx = create_to_sign(&to_spend, None, LockParams::default())
      .unwrap()
      .unsigned_tx;
    tx.input[0].script_sig = push_only_script(&script);
    let result = verify_transaction(&p2sh, "foo", &tx);
    if within_limit {
      assert!(
        matches!(result, Verification::Inconclusive),
        "P2SH with {non_push_ops} ops: {result:?}"
      );
    } else {
      assert!(
        matches!(result, Verification::Invalid(Error::InvalidWitness)),
        "P2SH with {non_push_ops} ops: {result:?}"
      );
    }
  }
}

#[test]
fn legacy_and_nested_spends_enforce_consensus_structure() {
  let legacy_address = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut legacy = Transaction::try_from(
    crate::sign::sign_full(
      &legacy_address,
      "foo",
      &[
        PrivateKey::from_wif(P2SH_MULTISIG_2OF2_PRIVATE_KEY_1).unwrap(),
        PrivateKey::from_wif(P2SH_MULTISIG_2OF2_PRIVATE_KEY_2).unwrap(),
      ],
      Some(&ScriptBuf::from_hex(P2SH_MULTISIG_2OF2_REDEEM_SCRIPT).unwrap()),
    )
    .unwrap(),
  )
  .unwrap();
  legacy.input[0].witness.push([1]);
  assert!(matches!(
    verify_transaction(&legacy_address, "foo", &legacy),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let nested_address = Address::from_str(NESTED_SEGWIT_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut nested = Transaction::try_from(
    crate::sign::sign_full(
      &nested_address,
      "foo",
      &[PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap()],
      None,
    )
    .unwrap(),
  )
  .unwrap();
  // Without the redeem script in its scriptSig, the spend is bare P2SH, which
  // takes no witness.
  nested.input[0].script_sig = ScriptBuf::new();
  assert!(matches!(
    verify_transaction(&nested_address, "foo", &nested),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // P2PKH takes no witness, and exactly a signature and key in its scriptSig.
  let p2pkh_address = Address::from_str(LEGACY_ADDRESS).unwrap().assume_checked();
  let p2pkh = Transaction::try_from(
    crate::sign::sign_full(
      &p2pkh_address,
      "foo",
      &[PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap()],
      None,
    )
    .unwrap(),
  )
  .unwrap();
  assert_valid(verify_transaction(&p2pkh_address, "foo", &p2pkh));

  let mut with_witness = p2pkh.clone();
  with_witness.input[0].witness.push([1]);
  assert!(matches!(
    verify_transaction(&p2pkh_address, "foo", &with_witness),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let mut signature_only = p2pkh;
  let signature = match signature_only.input[0].script_sig.instructions().next() {
    Some(Ok(Instruction::PushBytes(signature))) => signature.as_bytes().to_vec(),
    other => panic!("expected a push, got {other:?}"),
  };
  signature_only.input[0].script_sig = ScriptBuf::builder()
    .push_slice(push_bytes(&signature))
    .into_script();
  assert!(matches!(
    verify_transaction(&p2pkh_address, "foo", &signature_only),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn witness_spends_enforce_consensus_structure() {
  // A P2WSH spend needs at least its witness script.
  let witness_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .into_script();
  let address = Address::p2wsh(&witness_script, bitcoin::Network::Bitcoin);
  let to_sign = create_to_sign(
    &create_to_spend(&address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // A nested spend's scriptSig must be exactly the push of its program.
  let address = Address::from_str(NESTED_SEGWIT_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut nested = Transaction::try_from(
    crate::sign::sign_full(
      &address,
      "foo",
      &[PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap()],
      None,
    )
    .unwrap(),
  )
  .unwrap();
  assert_valid(verify_transaction(&address, "foo", &nested));

  let mut script_sig = vec![opcodes::OP_0.to_u8()];
  script_sig.extend_from_slice(nested.input[0].script_sig.as_bytes());
  nested.input[0].script_sig = ScriptBuf::from_bytes(script_sig);
  assert!(matches!(
    verify_transaction(&address, "foo", &nested),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // A P2WPKH witness is exactly a signature and a key, and an empty
  // signature is no signature.
  let (address, to_sign) = full_p2wpkh_to_sign();
  let items = to_sign.input[0].witness.to_vec();
  for (witness, empty_signature) in [
    (vec![items[0].clone()], false),
    (vec![items[0].clone(), items[1].clone(), Vec::new()], false),
    (vec![Vec::new(), items[1].clone()], true),
  ] {
    let mut tampered = to_sign.clone();
    tampered.input[0].witness = Witness::from_slice(&witness);
    let result = verify_transaction(&address, "foo", &tampered);
    if empty_signature {
      assert!(
        matches!(
          result,
          Verification::Invalid(Error::SignatureLength { length: 0, .. })
        ),
        "got {result:?}"
      );
    } else {
      assert!(
        matches!(result, Verification::Invalid(Error::InvalidWitness)),
        "got {result:?}"
      );
    }
  }
}
