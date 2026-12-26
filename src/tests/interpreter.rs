use super::fixtures::*;
use super::*;

fn p2tr_timelock_spend(
  tapscript: &ScriptBuf,
  private_key: &PrivateKey,
  locks: LockParams,
  version: Version,
) -> (Address, Transaction) {
  let secp = Secp256k1::new();
  let (address, mut tx, _signature, control_block) =
    p2tr_script_path_spend(tapscript, private_key, TapSighashType::Default);
  tx.version = version;
  tx.lock_time = locks.lock_time;
  tx.input[0].sequence = locks.sequence;

  let prevout = TxOut {
    value: Amount::ZERO,
    script_pubkey: address.script_pubkey(),
  };
  let sighash = SighashCache::new(&tx)
    .taproot_script_spend_signature_hash(
      0,
      &sighash::Prevouts::All(&[prevout]),
      bitcoin::taproot::TapLeafHash::from_script(
        tapscript,
        bitcoin::taproot::LeafVersion::TapScript,
      ),
      TapSighashType::Default,
    )
    .unwrap();
  let signature = bitcoin::taproot::Signature {
    signature: secp.sign_schnorr_no_aux_rand(
      &Message::from_digest(sighash.to_byte_array()),
      &Keypair::from_secret_key(&secp, &private_key.inner),
    ),
    sighash_type: TapSighashType::Default,
  };
  tx.input[0].witness =
    Witness::from_slice(&[signature.to_vec(), tapscript.to_bytes(), control_block]);

  (address, tx)
}

#[test]
fn interpreter_inexpressible_script_is_inconclusive() {
  // A bare hashlock without miniscript's OP_SIZE 32 OP_EQUALVERIFY prefix
  // is not an expressible fragment, so the interpreter cannot parse it.
  let witness_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_SHA256)
    .push_slice(sha256::Hash::hash(&[7u8; 32]).to_byte_array())
    .push_opcode(opcodes::all::OP_EQUAL)
    .into_script();

  let address = Address::p2wsh(&witness_script, bitcoin::Network::Bitcoin);

  let to_spend = create_to_spend(&address, "msg");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();

  let mut witness = Witness::new();
  witness.push::<&[u8]>(&[]);
  witness.push([7u8; 32]);
  witness.push(witness_script.as_bytes());
  psbt.inputs[0].final_script_witness = Some(witness);

  assert!(matches!(
    verify_transaction(&address, "msg", &psbt.extract_tx().unwrap()),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_p2wsh_single_key_is_inconclusive() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let pub_key = private_key.public_key(&secp);

  let witness_script = ScriptBuf::builder()
    .push_key(&pub_key)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let (address, mut tx, signature) = p2wsh_interpreter_spend(
    &witness_script,
    &private_key,
    EcdsaSighashType::All,
    LockParams::default(),
  );

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_p2wsh_unsatisfied_rejected() {
  let secp = Secp256k1::new();
  // the script names private_key; wrong_key signs, so the spend is well-formed but unsatisfied
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let wrong_key = PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap();

  let pub_key = private_key.public_key(&secp);

  let witness_script = ScriptBuf::builder()
    .push_key(&pub_key)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let (address, mut tx, signature) = p2wsh_interpreter_spend(
    &witness_script,
    &wrong_key,
    EcdsaSighashType::All,
    LockParams::default(),
  );

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  let result = verify_transaction(&address, "foo", &tx);

  assert!(
    matches!(
      result,
      Verification::Invalid(Error::SignatureInvalid { .. })
    ),
    "got {result:?}"
  );
}

#[test]
fn interpreter_p2wsh_hashlock_is_inconclusive() {
  let preimage = [7u8; 32];

  let witness_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_SIZE)
    .push_int(32)
    .push_opcode(opcodes::all::OP_EQUALVERIFY)
    .push_opcode(opcodes::all::OP_SHA256)
    .push_slice(sha256::Hash::hash(&preimage).to_byte_array())
    .push_opcode(opcodes::all::OP_EQUAL)
    .into_script();

  let address = Address::p2wsh(&witness_script, bitcoin::Network::Bitcoin);

  // no signature, so this builds the spend directly rather than via p2wsh_interpreter_spend
  let to_spend = create_to_spend(&address, "foo");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();

  let mut witness = Witness::new();
  witness.push(preimage);
  witness.push(witness_script.as_bytes());
  psbt.inputs[0].final_script_witness = Some(witness);

  assert!(matches!(
    verify_transaction(&address, "foo", &psbt.extract_tx().unwrap()),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_rejects_non_sighash_all() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = ScriptBuf::builder()
    .push_key(&private_key.public_key(&secp))
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let (address, mut tx, signature) = p2wsh_interpreter_spend(
    &witness_script,
    &private_key,
    EcdsaSighashType::None,
    LockParams::default(),
  );

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::SigHashTypeUnsupported { .. })
  ));
}

#[test]
fn interpreter_rejects_high_s() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = ScriptBuf::builder()
    .push_key(&private_key.public_key(&secp))
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let (address, mut tx, signature) = p2wsh_interpreter_spend(
    &witness_script,
    &private_key,
    EcdsaSighashType::All,
    LockParams::default(),
  );

  assert!(require_low_s(&signature.signature).is_ok());

  // s' = CURVE_ORDER - s, big-endian with borrow propagation
  let mut compact = signature.signature.serialize_compact();
  let mut borrow = 0i16;
  for i in (0..32).rev() {
    let diff = secp256k1::constants::CURVE_ORDER[i] as i16 - compact[32 + i] as i16 - borrow;
    compact[32 + i] = diff.rem_euclid(256) as u8;
    borrow = i16::from(diff < 0);
  }

  let high_s = secp256k1::ecdsa::Signature::from_compact(&compact).unwrap();
  assert!(require_low_s(&high_s).is_err());

  let mut der = high_s.serialize_der().to_vec();
  der.push(EcdsaSighashType::All as u8);

  let mut witness = Witness::new();
  witness.push(der);
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::SignatureInvalid { .. })
  ));
}

#[test]
fn interpreter_cltv_satisfied_is_inconclusive() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  // Let miniscript emit the script so the interpreter is guaranteed to
  // parse it: hand-assembling the v: wrapper around after() is fiddly.
  let witness_script = format!("and_v(v:after(100),pk({}))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  let locks = LockParams {
    lock_time: LockTime::from_height(100).unwrap(),
    sequence: Sequence(0),
  };

  let (address, mut tx, signature) =
    p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_cltv_final_sequence_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = format!("and_v(v:after(100),pk({}))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  let locks = LockParams {
    lock_time: LockTime::from_height(100).unwrap(),
    sequence: Sequence::MAX,
  };

  let (address, mut tx, signature) =
    p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
}

#[test]
fn interpreter_cltv_unsatisfied_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = format!("and_v(v:after(100),pk({}))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  // the script requires height 100; to_sign is locked to 50
  let locks = LockParams {
    lock_time: LockTime::from_height(50).unwrap(),
    sequence: Sequence(0),
  };

  let (address, mut tx, signature) =
    p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
}

#[test]
fn interpreter_csv_satisfied_is_inconclusive() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = format!("and_v(v:pk({}),older(10))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  let locks = LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(10),
  };

  let (address, mut tx, signature) =
    p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_csv_version_zero_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = format!("and_v(v:pk({}),older(10))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  let locks = LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(10),
  };

  let (address, mut tx, _signature) =
    p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);
  tx.version = Version(0);

  let sighash = SighashCache::new(&tx)
    .p2wsh_signature_hash(0, &witness_script, Amount::ZERO, EcdsaSighashType::All)
    .unwrap();
  let signature = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(
      &Message::from_digest(sighash.to_byte_array()),
      &private_key.inner,
    ),
    sighash_type: EcdsaSighashType::All,
  };

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
}

#[test]
fn interpreter_csv_unsatisfied_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let witness_script = format!("and_v(v:pk({}),older(10))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  // the script requires a relative age of 10; to_sign's input is 5
  let locks = LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(5),
  };

  let (address, mut tx, signature) =
    p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);

  let mut witness = Witness::new();
  witness.push(signature.to_vec());
  witness.push(witness_script.as_bytes());
  tx.input[0].witness = witness;

  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
}

#[test]
fn interpreter_tapscript_cltv_final_sequence_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let x_only = private_key.public_key(&secp).inner.x_only_public_key().0;
  let tapscript = format!("and_v(v:after(100),pk({x_only}))")
    .parse::<miniscript::Miniscript<XOnlyPublicKey, miniscript::Tap>>()
    .unwrap()
    .encode();

  let final_sequence = LockParams {
    lock_time: LockTime::from_height(100).unwrap(),
    sequence: Sequence::MAX,
  };
  let (address, tx) = p2tr_timelock_spend(&tapscript, &private_key, final_sequence, Version(2));
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));

  let satisfied = LockParams {
    lock_time: LockTime::from_height(100).unwrap(),
    sequence: Sequence(1),
  };
  let (address, tx) = p2tr_timelock_spend(&tapscript, &private_key, satisfied, Version(2));
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_tapscript_csv_version_zero_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let x_only = private_key.public_key(&secp).inner.x_only_public_key().0;
  let tapscript = format!("and_v(v:pk({x_only}),older(10))")
    .parse::<miniscript::Miniscript<XOnlyPublicKey, miniscript::Tap>>()
    .unwrap()
    .encode();

  let locks = LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(10),
  };
  let (address, tx) = p2tr_timelock_spend(&tapscript, &private_key, locks, Version(0));
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));

  let (address, tx) = p2tr_timelock_spend(&tapscript, &private_key, locks, Version(2));
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_tapscript_annex_timelocks_rejected() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let x_only = private_key.public_key(&secp).inner.x_only_public_key().0;

  let cltv = format!("and_v(v:after(100),pk({x_only}))")
    .parse::<miniscript::Miniscript<XOnlyPublicKey, miniscript::Tap>>()
    .unwrap()
    .encode();
  let final_sequence = LockParams {
    lock_time: LockTime::from_height(100).unwrap(),
    sequence: Sequence::MAX,
  };
  let (address, mut tx) = p2tr_timelock_spend(&cltv, &private_key, final_sequence, Version(2));
  tx.input[0].witness.push([0x50]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));

  let satisfied = LockParams {
    lock_time: LockTime::from_height(100).unwrap(),
    sequence: Sequence(1),
  };
  let (address, mut tx) = p2tr_timelock_spend(&cltv, &private_key, satisfied, Version(2));
  tx.input[0].witness.push([0x50]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));

  let csv = format!("and_v(v:pk({x_only}),older(10))")
    .parse::<miniscript::Miniscript<XOnlyPublicKey, miniscript::Tap>>()
    .unwrap()
    .encode();
  let locks = LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(10),
  };
  let (address, mut tx) = p2tr_timelock_spend(&csv, &private_key, locks, Version(0));
  tx.input[0].witness.push([0x50]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));

  let (address, mut tx) = p2tr_timelock_spend(&csv, &private_key, locks, Version(2));
  tx.input[0].witness.push([0x50]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));

  // Negative nVersion casts to u32 >= 2 under BIP-68 / BIP-112.
  let (address, mut tx) = p2tr_timelock_spend(&csv, &private_key, locks, Version(-1));
  tx.input[0].witness.push([0x50]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_csv_unsigned_version_comparison() {
  let secp = Secp256k1::new();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let witness_script = format!("and_v(v:pk({}),older(10))", private_key.public_key(&secp))
    .parse::<miniscript::Miniscript<bitcoin::PublicKey, miniscript::Segwitv0>>()
    .unwrap()
    .encode();

  let locks = LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(10),
  };

  let sign_with_version = |version: Version| {
    let (address, mut tx, _sig) =
      p2wsh_interpreter_spend(&witness_script, &private_key, EcdsaSighashType::All, locks);
    tx.version = version;
    let sighash = SighashCache::new(&tx)
      .p2wsh_signature_hash(0, &witness_script, Amount::ZERO, EcdsaSighashType::All)
      .unwrap();
    let signature = bitcoin::ecdsa::Signature {
      signature: secp.sign_ecdsa(
        &Message::from_digest(sighash.to_byte_array()),
        &private_key.inner,
      ),
      sighash_type: EcdsaSighashType::All,
    };
    tx.input[0].witness = Witness::from_slice(&[signature.to_vec(), witness_script.to_bytes()]);
    verify_transaction(&address, "foo", &tx)
  };

  // Version 1 < 2 -> fails BIP-112 CSV.
  assert!(matches!(
    sign_with_version(Version(1)),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
  // Version -1 (0xFFFF_FFFFu32 >= 2) -> satisfies BIP-112 CSV; version is an
  // upgradeable rule so the verdict is Inconclusive.
  assert!(matches!(
    sign_with_version(Version(-1)),
    Verification::Inconclusive
  ));
}

#[test]
fn interpreter_pkh_tapscript_unknown_key_vs_p2wsh_invalid_key() {
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  // Tapscript `pkh(H)` spent with a 33-byte BIP-342 unknown public key type
  // must remain Inconclusive (both without and with an annex).
  let unknown_key = [0x02u8; 33];
  let tapscript = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_DUP)
    .push_opcode(opcodes::all::OP_HASH160)
    .push_slice(bitcoin::PubkeyHash::hash(&unknown_key))
    .push_opcode(opcodes::all::OP_EQUALVERIFY)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();
  let (address, mut tx, _sig, control_block) =
    p2tr_script_path_spend(&tapscript, &private_key, TapSighashType::Default);
  tx.input[0].witness = Witness::from_slice(&[
    vec![0x01u8; 64],
    unknown_key.to_vec(),
    tapscript.to_bytes(),
    control_block.clone(),
  ]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));

  tx.input[0].witness.push([0x50]);
  assert!(matches!(
    verify_transaction(&address, "foo", &tx),
    Verification::Inconclusive
  ));

  // Non-Taproot P2WSH `pkh(H)` spent with a malformed/hybrid ECDSA public key
  // must still be rejected as Invalid(InvalidPublicKey).
  let secp = Secp256k1::new();
  let mut hybrid_key = private_key.inner.public_key(&secp).serialize_uncompressed();
  hybrid_key[0] = if hybrid_key[64] & 1 == 0 { 0x06 } else { 0x07 };
  let witness_script = ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_DUP)
    .push_opcode(opcodes::all::OP_HASH160)
    .push_slice(bitcoin::PubkeyHash::hash(&hybrid_key))
    .push_opcode(opcodes::all::OP_EQUALVERIFY)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();
  let (wsh_addr, mut wsh_tx, sig) = p2wsh_interpreter_spend(
    &witness_script,
    &private_key,
    EcdsaSighashType::All,
    LockParams::default(),
  );
  wsh_tx.input[0].witness =
    Witness::from_slice(&[sig.to_vec(), hybrid_key.to_vec(), witness_script.to_bytes()]);
  assert!(matches!(
    verify_transaction(&wsh_addr, "foo", &wsh_tx),
    Verification::Invalid(Error::InvalidPublicKey)
  ));
}
