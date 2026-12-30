use super::fixtures::*;
use super::*;

#[test]
fn simple_verify_rejects_p2sh_p2wpkh() {
  assert!(matches!(
    crate::verify::verify_simple(&addr(NESTED_SEGWIT_ADDRESS), "Hello World", "smpAkgwRQIhAMd2wZSY3x0V9Kr/NClochoTXcgDaGl3OObOR17yx3QQAiBVWxqNSS+CKen7bmJTG6YfJjsggQ4Fa2RHKgBKrdQQ+gEhAxa5UDdQCHSQHfKQv14ybcYm1C9y6b12xAuukWzSnS+w"),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
}

#[test]
fn simple_sign_rejects_p2sh_p2wpkh() {
  assert!(matches!(
    crate::sign::sign_simple(
      &addr(NESTED_SEGWIT_ADDRESS),
      "Hello World",
      &[pk(NESTED_SEGWIT_WIF_PRIVATE_KEY)],
      None
    ),
    Err(Error::SimpleFormatUnsupported { .. })
  ));
}

#[test]
fn roundtrip_p2sh_p2wpkh_full() {
  assert_valid(crate::verify::verify_full(
    &addr(NESTED_SEGWIT_ADDRESS),
    "Hello World",
    &crate::sign::sign_full(
      &addr(NESTED_SEGWIT_ADDRESS),
      "Hello World",
      &[pk(NESTED_SEGWIT_WIF_PRIVATE_KEY)],
      None,
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn roundtrip_p2sh_p2wsh_2of2_full() {
  assert_valid(crate::verify::verify_full(
    &addr(P2SH_P2WSH_2OF2_ADDRESS),
    P2SH_P2WSH_2OF2_MESSAGE,
    &crate::sign::sign_full(
      &addr(P2SH_P2WSH_2OF2_ADDRESS),
      P2SH_P2WSH_2OF2_MESSAGE,
      &[
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_1),
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_2),
      ],
      Some(&ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap()),
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn roundtrip_p2sh_p2wsh_2of2_shuffled_keys() {
  assert_valid(crate::verify::verify_full(
    &addr(P2SH_P2WSH_2OF2_ADDRESS),
    P2SH_P2WSH_2OF2_MESSAGE,
    &crate::sign::sign_full(
      &addr(P2SH_P2WSH_2OF2_ADDRESS),
      P2SH_P2WSH_2OF2_MESSAGE,
      &[
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_2),
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_1),
      ],
      Some(&ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap()),
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn p2sh_p2wpkh_rejects_uncompressed_key() {
  assert!(matches!(
    crate::sign::sign_simple(
      &addr(NESTED_SEGWIT_ADDRESS),
      "foo",
      &[pk(UNCOMPRESSED_WIF_PRIVATE_KEY)],
      None
    ),
    Err(Error::SimpleFormatUnsupported { .. })
  ));
  assert!(matches!(
    crate::sign::sign_full(
      &addr(NESTED_SEGWIT_ADDRESS),
      "foo",
      &[pk(UNCOMPRESSED_WIF_PRIVATE_KEY)],
      None
    ),
    Err(Error::UncompressedPublicKey { .. })
  ));
}

#[test]
fn verify_simple_rejects_legacy_p2sh_multisig() {
  assert!(matches!(
    crate::verify::verify_witness(
      &Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
        .unwrap()
        .assume_checked(),
      "foo",
      &Witness::new()
    ),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
}

#[test]
fn sign_p2sh_p2wpkh_rejects_mismatched_key() {
  let victim = Address::from_str(P2SH_P2WSH_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();

  let to_spend = create_to_spend(&victim, "foo");
  let mut to_sign = create_to_sign(&to_spend, None, LockParams::default()).unwrap();

  let secp = Secp256k1::new();
  assert!(matches!(
    create_message_signature_p2sh_p2wpkh(
      &secp,
      &mut to_sign,
      &PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap(),
      &to_spend.output[0],
      0,
    ),
    Err(Error::PublicKeyMismatch)
  ));
  assert!(to_sign.inputs[0].final_script_sig.is_none());
}

#[test]
fn verify_p2sh_p2wpkh_uncompressed_and_hybrid_witness_keys() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(UNCOMPRESSED_WIF_PRIVATE_KEY).unwrap();
  let uncompressed = private_key.public_key(&secp).to_bytes();
  assert_eq!(uncompressed.len(), 65);
  assert_eq!(uncompressed[0], 0x04);

  let redeem = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::hash(&uncompressed));
  let address = Address::p2sh(&redeem, bitcoin::Network::Bitcoin).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut to_sign = create_to_sign(&to_spend, None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  let sighash = SighashCache::new(&mut to_sign)
    .p2wpkh_signature_hash(0, &redeem, Amount::ZERO, EcdsaSighashType::All)
    .unwrap();
  let sig = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(
      &Message::from_digest(sighash.to_byte_array()),
      &private_key.inner,
    ),
    sighash_type: EcdsaSighashType::All,
  };
  to_sign.input[0].script_sig = push_only_script(&redeem);
  to_sign.input[0].witness = Witness::from_slice(&[sig.to_vec(), uncompressed.clone()]);

  // BIP-322 enforces STRICTENC rather than WITNESS_PUBKEYTYPE, so a valid
  // uncompressed witness key verifies.
  assert_valid(verify_transaction(&address, "foo", &to_sign));

  // A hybrid public key (0x06/0x07) violates STRICTENC and must be rejected.
  let mut hybrid = uncompressed;
  hybrid[0] = 0x06 | (hybrid[64] & 1);
  let hybrid_redeem = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::hash(&hybrid));
  let hybrid_address = Address::p2sh(&hybrid_redeem, bitcoin::Network::Bitcoin).unwrap();
  let hybrid_to_spend = create_to_spend(&hybrid_address, "foo");
  let mut hybrid_to_sign = create_to_sign(&hybrid_to_spend, None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  hybrid_to_sign.input[0].script_sig = push_only_script(&hybrid_redeem);
  hybrid_to_sign.input[0].witness = Witness::from_slice(&[sig.to_vec(), hybrid]);
  assert!(matches!(
    verify_transaction(&hybrid_address, "foo", &hybrid_to_sign),
    Verification::Invalid(Error::InvalidPublicKey)
  ));

  // An unrelated uncompressed witness key still fails with PublicKeyMismatch.
  let other_address = Address::from_str(NESTED_SEGWIT_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut other_to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &other_address,
      "foo",
      &[PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap()],
      None,
    )
    .unwrap(),
  )
  .unwrap();
  other_to_sign.input[0].witness =
    Witness::from_slice(&[vec![0; 71], private_key.public_key(&secp).to_bytes()]);
  assert!(matches!(
    verify_transaction(&other_address, "foo", &other_to_sign),
    Verification::Invalid(Error::PublicKeyMismatch)
  ));
}

#[test]
fn sign_simple_rejects_p2sh_p2wsh() {
  assert!(matches!(
    crate::sign::sign_simple(
      &addr(P2SH_P2WSH_2OF2_ADDRESS),
      "foo",
      &[
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_1),
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_2)
      ],
      Some(&ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap())
    ),
    Err(Error::SimpleFormatUnsupported { .. })
  ));
}

#[test]
fn roundtrip_p2sh_multisig_full() {
  assert_valid(crate::verify::verify_full(
    &addr(P2SH_MULTISIG_2OF2_ADDRESS),
    "foo",
    &crate::sign::sign_full(
      &addr(P2SH_MULTISIG_2OF2_ADDRESS),
      "foo",
      &[
        pk(P2SH_MULTISIG_2OF2_PRIVATE_KEY_1),
        pk(P2SH_MULTISIG_2OF2_PRIVATE_KEY_2),
      ],
      Some(&ScriptBuf::from_hex(P2SH_MULTISIG_2OF2_REDEEM_SCRIPT).unwrap()),
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn bare_p2sh_rejects_uncommitted_redeem_script() {
  let victim = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &victim,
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
  assert_valid(verify_transaction(&victim, "foo", &to_sign));

  // The attacker validly signs a 1-of-1 multisig of their own key over the
  // victim's to_sign, but the victim's address does not commit to it.
  let attacker = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let redeem_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .push_key(&attacker.public_key(&Secp256k1::new()))
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .push_opcode(opcodes::all::OP_CHECKMULTISIG)
    .into_script();
  let sighash = SighashCache::new(&to_sign)
    .legacy_signature_hash(0, &redeem_script, EcdsaSighashType::All.to_u32())
    .unwrap();
  to_sign.input[0].script_sig = ScriptBuf::builder()
    .push_opcode(opcodes::OP_0)
    .push_slice(push_bytes(&ecdsa_signature(
      sighash.to_byte_array(),
      &attacker,
    )))
    .push_slice(push_bytes(redeem_script.as_bytes()))
    .into_script();

  assert!(matches!(
    verify_transaction(&victim, "foo", &to_sign),
    Verification::Invalid(Error::ToSignInvalid)
  ));
}

#[test]
fn verify_p2sh_p2wpkh_rejects_mismatched_key() {
  let attacker = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  // The attacker's redeem script is not committed to by the victim's address.
  let victim = Address::from_str(P2SH_P2WSH_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &victim,
      "foo",
      &[
        PrivateKey::from_wif(P2SH_P2WSH_2OF2_PRIVATE_KEY_1).unwrap(),
        PrivateKey::from_wif(P2SH_P2WSH_2OF2_PRIVATE_KEY_2).unwrap(),
      ],
      Some(&ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap()),
    )
    .unwrap(),
  )
  .unwrap();
  assert_valid(verify_transaction(&victim, "foo", &to_sign));

  to_sign.input[0].script_sig = push_only_script(&ScriptBuf::new_p2wpkh(
    &attacker
      .public_key(&Secp256k1::new())
      .wpubkey_hash()
      .unwrap(),
  ));
  to_sign.input[0].witness = p2wpkh_witness(&to_sign, &attacker);
  assert!(matches!(
    verify_transaction(&victim, "foo", &to_sign),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // The victim's redeem script does not commit to the attacker's key.
  let victim = Address::from_str(NESTED_SEGWIT_ADDRESS)
    .unwrap()
    .assume_checked();
  let mut to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &victim,
      "foo",
      &[PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap()],
      None,
    )
    .unwrap(),
  )
  .unwrap();
  assert_valid(verify_transaction(&victim, "foo", &to_sign));

  to_sign.input[0].witness = p2wpkh_witness(&to_sign, &attacker);
  assert!(matches!(
    verify_transaction(&victim, "foo", &to_sign),
    Verification::Invalid(Error::PublicKeyMismatch)
  ));
}

#[test]
fn verify_p2sh_p2wsh_rejects_tampered_script_sig() {
  let address = Address::from_str(P2SH_P2WSH_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();

  let mut to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &address,
      P2SH_P2WSH_2OF2_MESSAGE,
      &[
        PrivateKey::from_wif(P2SH_P2WSH_2OF2_PRIVATE_KEY_1).unwrap(),
        PrivateKey::from_wif(P2SH_P2WSH_2OF2_PRIVATE_KEY_2).unwrap(),
      ],
      Some(&ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap()),
    )
    .unwrap(),
  )
  .unwrap();

  to_sign.input[0].script_sig = ScriptBuf::from_hex("deadbeef").unwrap();

  // Without a redeem script push, the spend is bare P2SH, which takes no
  // witness.
  assert!(matches!(
    crate::verify::verify_transaction(&address, P2SH_P2WSH_2OF2_MESSAGE, &to_sign),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn sign_p2sh_rejects_mismatched_witness_script() {
  assert!(matches!(
    crate::sign::sign_full(
      &addr(P2SH_P2WSH_2OF2_ADDRESS),
      "foo",
      &[
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_1),
        pk(P2SH_P2WSH_2OF2_PRIVATE_KEY_2)
      ],
      Some(&ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap())
    ),
    Err(Error::WitnessScriptMismatch)
  ));
}

#[test]
fn codeseparator_in_p2sh_p2wsh_full_is_invalid() {
  let witness_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_CODESEPARATOR)
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .into_script();

  let address = Address::p2shwsh(&witness_script, bitcoin::Network::Bitcoin);
  let p2wsh_program = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
  let to_spend = create_to_spend(&address, "msg");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();

  let mut witness = Witness::new();
  witness.push(witness_script.as_bytes());
  psbt.inputs[0].final_script_witness = Some(witness);
  psbt.inputs[0].final_script_sig = Some(push_only_script(&p2wsh_program));

  assert!(matches!(
    crate::verify::verify_transaction(&address, "msg", &psbt.extract_tx().unwrap()),
    Verification::Invalid(Error::CodeSeparator)
  ));
}

#[test]
fn verify_p2sh_multisig_rejects_non_minimal_push() {
  let address = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();

  let mut to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &address,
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

  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Valid { .. }
  ));

  let pushes: Vec<Vec<u8>> = to_sign.input[0]
    .script_sig
    .instructions()
    .map(|instruction| match instruction.unwrap() {
      Instruction::PushBytes(b) => b.as_bytes().to_vec(),
      other => panic!("expected a push, got {other:?}"),
    })
    .collect();

  let mut bytes = vec![opcodes::OP_0.to_u8()];
  for (index, push) in pushes.iter().enumerate().skip(1) {
    if index == 1 {
      bytes.push(opcodes::all::OP_PUSHDATA1.to_u8());
    }
    bytes.push(push.len() as u8);
    bytes.extend_from_slice(push);
  }

  to_sign.input[0].script_sig = ScriptBuf::from_bytes(bytes);

  assert!(matches!(
    crate::verify::verify_transaction(&address, "foo", &to_sign),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn bare_p2sh_non_minimal_multisig_pubkey_push_is_invalid() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let multisig = non_minimal_one_of_one_multisig(&private_key.public_key(&secp));
  let address = Address::p2sh(&multisig, bitcoin::Network::Bitcoin).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut tx = create_to_sign(&to_spend, None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  let sighash = SighashCache::new(&mut tx)
    .legacy_signature_hash(0, &multisig, EcdsaSighashType::All.to_u32())
    .unwrap();
  let signature = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(
      &Message::from_digest(sighash.to_byte_array()),
      &private_key.inner,
    ),
    sighash_type: EcdsaSighashType::All,
  };
  tx.input[0].script_sig = ScriptBuf::builder()
    .push_opcode(opcodes::OP_0)
    .push_slice(push_bytes(&signature.to_vec()))
    .push_slice(push_bytes(multisig.as_bytes()))
    .into_script();

  let result = verify_transaction(&address, "foo", &tx);
  assert!(
    matches!(result, Verification::Invalid(Error::InvalidWitness)),
    "got {result:?}"
  );
}

#[test]
fn p2sh_small_integer_push_can_satisfy_if_branch() {
  let redeem_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_IF)
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .push_opcode(opcodes::all::OP_ELSE)
    .push_opcode(opcodes::OP_0)
    .push_opcode(opcodes::all::OP_ENDIF)
    .into_script();
  let address = Address::p2sh(&redeem_script, bitcoin::Network::Bitcoin).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut tx = create_to_sign(&to_spend, None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  tx.input[0].script_sig = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .push_slice(push_bytes(redeem_script.as_bytes()))
    .into_script();

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn p2sh_small_integer_pass_through_is_not_rejected() {
  let redeem_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_DROP)
    .push_opcode(opcodes::all::OP_PUSHNUM_1)
    .into_script();
  let address = Address::p2sh(&redeem_script, bitcoin::Network::Bitcoin).unwrap();
  let to_spend = create_to_spend(&address, "foo");

  for opcode in [
    opcodes::all::OP_PUSHNUM_NEG1,
    opcodes::all::OP_PUSHNUM_1,
    opcodes::all::OP_PUSHNUM_2,
    opcodes::all::OP_PUSHNUM_16,
  ] {
    let mut tx = create_to_sign(&to_spend, None, LockParams::default())
      .unwrap()
      .unsigned_tx;
    tx.input[0].script_sig = ScriptBuf::builder()
      .push_opcode(opcode)
      .push_slice(push_bytes(redeem_script.as_bytes()))
      .into_script();

    let result = verify_transaction(&address, "foo", &tx);
    assert!(
      matches!(result, Verification::Inconclusive),
      "opcode {opcode:?}: {result:?}"
    );
  }
}

#[test]
fn create_p2sh_psbt_sets_utxo_field() {
  let address = Address::from_str(NESTED_SEGWIT_ADDRESS)
    .unwrap()
    .assume_checked();

  let psbt = create_bip322_psbt(&address, "foo", None).unwrap();

  assert!(psbt.inputs[0].witness_utxo.is_some());
  assert!(psbt.inputs[0].non_witness_utxo.is_none());

  // P2SH-P2WSH is a witness spend, so BIP-174 uses witness_utxo.
  let p2sh_p2wsh = Address::from_str(P2SH_P2WSH_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let witness_script = ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap();
  let psbt = create_bip322_psbt(&p2sh_p2wsh, "foo", Some(&witness_script)).unwrap();
  assert!(psbt.inputs[0].witness_utxo.is_some());
  assert!(psbt.inputs[0].non_witness_utxo.is_none());

  // Bare P2SH multisig is a legacy spend, so BIP-174 requires non_witness_utxo.
  let bare_p2sh = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let redeem_script = ScriptBuf::from_hex(P2SH_MULTISIG_2OF2_REDEEM_SCRIPT).unwrap();
  let psbt = create_bip322_psbt(&bare_p2sh, "foo", Some(&redeem_script)).unwrap();
  assert!(psbt.inputs[0].witness_utxo.is_none());
  assert!(psbt.inputs[0].non_witness_utxo.is_some());
}

#[test]
fn interpreter_p2sh_single_key_is_inconclusive() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let redeem_script = ScriptBuf::builder()
    .push_key(&private_key.public_key(&secp))
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let address = Address::p2sh(&redeem_script, bitcoin::Network::Bitcoin).unwrap();

  let to_spend = create_to_spend(&address, "foo");
  let psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let mut tx = psbt.unsigned_tx;

  let sighash = SighashCache::new(tx.clone())
    .legacy_signature_hash(0, &redeem_script, EcdsaSighashType::All.to_u32())
    .unwrap();

  let signature = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(
      &secp256k1::Message::from_digest_slice(sighash.as_ref()).unwrap(),
      &private_key.inner,
    ),
    sighash_type: EcdsaSighashType::All,
  };

  // scriptSig: <sig> <redeemScript>
  tx.input[0].script_sig = ScriptBuf::builder()
    .push_slice(push_bytes(&signature.to_vec()))
    .push_slice(push_bytes(redeem_script.as_bytes()))
    .into_script();

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_p2sh_p2wsh_single_key_is_inconclusive() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = ScriptBuf::builder()
    .push_key(&private_key.public_key(&secp))
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let p2wsh_program = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
  let address = Address::p2sh(&p2wsh_program, bitcoin::Network::Bitcoin).unwrap();

  let to_spend = create_to_spend(&address, "foo");
  let psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let mut tx = psbt.unsigned_tx;

  let sighash = SighashCache::new(tx.clone())
    .p2wsh_signature_hash(0, &witness_script, Amount::ZERO, EcdsaSighashType::All)
    .unwrap();

  let signature = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(
      &secp256k1::Message::from_digest_slice(sighash.as_ref()).unwrap(),
      &private_key.inner,
    ),
    sighash_type: EcdsaSighashType::All,
  };

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;
  tx.input[0].script_sig = push_only_script(&p2wsh_program);

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn oversized_bare_p2sh_redeem_script_is_invalid() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let public_key = private_key.public_key(&secp);
  let mut builder = ScriptBuf::builder().push_opcode(opcodes::all::OP_PUSHNUM_1);
  for _ in 0..16 {
    builder = builder.push_slice(push_bytes(&public_key.to_bytes()));
  }
  let redeem = builder
    .push_opcode(opcodes::all::OP_PUSHNUM_16)
    .push_opcode(opcodes::all::OP_CHECKMULTISIG)
    .into_script();
  assert!(redeem.len() > 520);

  let script_pubkey = ScriptBuf::new_p2sh(&redeem.script_hash());
  let address = Address::from_script(&script_pubkey, bitcoin::Network::Bitcoin).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut tx = create_to_sign(&to_spend, None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  let sighash = SighashCache::new(&mut tx)
    .legacy_signature_hash(0, &redeem, EcdsaSighashType::All.to_u32())
    .unwrap();
  let signature = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(
      &Message::from_digest(sighash.to_byte_array()),
      &private_key.inner,
    ),
    sighash_type: EcdsaSighashType::All,
  };
  tx.input[0].script_sig = ScriptBuf::builder()
    .push_opcode(opcodes::OP_0)
    .push_slice(push_bytes(&signature.to_vec()))
    .push_slice(push_bytes(redeem.as_bytes()))
    .into_script();

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // A 520-byte redeem script is at the consensus element limit and is accepted
  // structurally (inconclusive because it is not a recognized template).
  let mut max_redeem = Vec::with_capacity(MAX_SCRIPT_ELEMENT_SIZE);
  max_redeem.push(opcodes::all::OP_PUSHDATA2.to_u8());
  let payload_len = (MAX_SCRIPT_ELEMENT_SIZE - 5) as u16;
  max_redeem.extend_from_slice(&payload_len.to_le_bytes());
  max_redeem.extend(std::iter::repeat(0x42).take(usize::from(payload_len)));
  max_redeem.push(opcodes::all::OP_DROP.to_u8());
  max_redeem.push(opcodes::all::OP_PUSHNUM_1.to_u8());
  let max_redeem = ScriptBuf::from_bytes(max_redeem);
  assert_eq!(max_redeem.len(), MAX_SCRIPT_ELEMENT_SIZE);

  let max_address = Address::p2sh(&max_redeem, bitcoin::Network::Bitcoin).unwrap();
  let mut max_tx = create_to_sign(
    &create_to_spend(&max_address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  max_tx.input[0].script_sig = push_only_script(&max_redeem);
  assert!(matches!(
    verify_transaction(&max_address, "foo", &max_tx),
    Verification::Inconclusive
  ));
}

/// The data pushes of a push-only scriptSig.
fn script_sig_pushes(script_sig: &Script) -> Vec<Vec<u8>> {
  script_sig
    .instructions()
    .map(|instruction| match instruction.unwrap() {
      Instruction::PushBytes(bytes) => bytes.as_bytes().to_vec(),
      other => panic!("expected a push, got {other:?}"),
    })
    .collect()
}

#[test]
fn bare_p2sh_multisig_requires_null_dummy_and_sighash_all() {
  let address = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let to_sign = Transaction::try_from(
    crate::sign::sign_full(
      &address,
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
  assert_valid(verify_transaction(&address, "foo", &to_sign));

  // `OP_0 <sig_1> <sig_2> <redeem script>`
  let pushes = script_sig_pushes(&to_sign.input[0].script_sig);
  assert!(pushes[0].is_empty());

  // NULLDUMMY: the element CHECKMULTISIG pops beyond the signatures must be
  // empty.
  let mut non_null_dummy = to_sign.clone();
  non_null_dummy.input[0].script_sig = pushes[1..]
    .iter()
    .fold(
      ScriptBuf::builder().push_opcode(opcodes::all::OP_PUSHNUM_1),
      |builder, push| builder.push_slice(push_bytes(push)),
    )
    .into_script();
  assert!(matches!(
    verify_transaction(&address, "foo", &non_null_dummy),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let mut sighash_none = to_sign.clone();
  let mut pushes = pushes;
  *pushes[1].last_mut().unwrap() = EcdsaSighashType::None as u8;
  sighash_none.input[0].script_sig = pushes
    .iter()
    .fold(ScriptBuf::builder(), |builder, push| {
      builder.push_slice(push_bytes(push))
    })
    .into_script();
  assert!(matches!(
    verify_transaction(&address, "foo", &sighash_none),
    Verification::Invalid(Error::SigHashTypeUnsupported { .. })
  ));

  // Small-integer opcodes in a P2SH scriptSig must decode to their exact byte
  // value: OP_2 pushes `[0x02]` (SIGHASH_NONE), not `[0x01]` (SIGHASH_ALL).
  let mut op2_sig = to_sign;
  op2_sig.input[0].script_sig = ScriptBuf::builder()
    .push_opcode(opcodes::OP_0)
    .push_opcode(opcodes::all::OP_PUSHNUM_2)
    .push_slice(push_bytes(&pushes[2]))
    .push_slice(push_bytes(&pushes[3]))
    .into_script();
  assert!(matches!(
    verify_transaction(&address, "foo", &op2_sig),
    Verification::Invalid(Error::SigHashTypeUnsupported { .. })
  ));
}

#[test]
fn producers_reject_oversized_redeem_scripts() {
  // A 1-of-16 multisig of compressed keys is 547 bytes, more than any push
  // can carry, so no scriptSig can reveal it.
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let public_key = private_key.public_key(&Secp256k1::new());
  let redeem = (0..16)
    .fold(
      ScriptBuf::builder().push_opcode(opcodes::all::OP_PUSHNUM_1),
      |builder, _| builder.push_key(&public_key),
    )
    .push_opcode(opcodes::all::OP_PUSHNUM_16)
    .push_opcode(opcodes::all::OP_CHECKMULTISIG)
    .into_script();
  assert!(redeem.len() > MAX_SCRIPT_ELEMENT_SIZE);
  let address = Address::from_script(
    &ScriptBuf::new_p2sh(&redeem.script_hash()),
    bitcoin::Network::Bitcoin,
  )
  .unwrap();

  assert!(matches!(
    crate::sign::sign_full(&address, "foo", &[private_key], Some(&redeem)),
    Err(Error::InvalidWitness)
  ));
  assert!(matches!(
    create_bip322_psbt(&address, "foo", Some(&redeem)),
    Err(Error::InvalidWitness)
  ));

  // A coordinator supplying the script anyway gets neither a signature nor a
  // finalized proof.
  let mut psbt = create_bip322_psbt(&address, "foo", None).unwrap();
  psbt.inputs[0].redeem_script = Some(redeem);
  psbt.inputs[0].non_witness_utxo = Some(create_to_spend(&address, "foo"));
  assert!(matches!(
    sign_bip322_psbt_input(&mut psbt.clone(), &private_key, 0),
    Err(Error::InvalidWitness)
  ));
  assert!(matches!(
    finalize_bip322_psbt(psbt),
    Err(Error::InvalidWitness)
  ));

  // A 520-byte redeem script is at the inclusive limit (passes size checks,
  // failing later on prevout/challenge mismatch rather than InvalidWitness).
  let max_redeem =
    ScriptBuf::from_bytes(vec![opcodes::all::OP_NOP.to_u8(); MAX_SCRIPT_ELEMENT_SIZE]);
  let max_address = Address::p2sh(&max_redeem, bitcoin::Network::Bitcoin).unwrap();
  assert!(create_bip322_psbt(&max_address, "foo", Some(&max_redeem)).is_ok());

  let other_address = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let other_to_spend = create_to_spend(&other_address, "foo");
  let mut other_psbt = create_bip322_psbt(&other_address, "foo", None).unwrap();
  let secp = Secp256k1::new();
  assert!(matches!(
    create_message_signature_p2sh_multisig(
      &secp,
      &mut other_psbt,
      &[private_key],
      &max_redeem,
      &other_to_spend.output[0],
      0,
    ),
    Err(Error::WitnessScriptMismatch)
  ));
  other_psbt.inputs[0].redeem_script = Some(max_redeem);
  other_psbt.inputs[0].non_witness_utxo = Some(other_to_spend);
  assert!(matches!(
    finalize_bip322_psbt(other_psbt),
    Err(Error::WitnessScriptMismatch)
  ));
}
