use super::fixtures::*;
use super::*;
use pretty_assertions::assert_eq;

#[cfg(not(feature = "rand"))]
#[test]
fn simple_sign_taproot() {
  let proof = crate::sign::sign_simple(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &[pk(WIF_PRIVATE_KEY)],
    None,
  )
  .unwrap();
  assert_eq!(proof.as_witness().unwrap().nth(0).unwrap().len(), 64);
  assert_eq!(
    proof.to_string(),
    "smpAUDjpClYFHngjnqQ3F0/3dyrLsOHFNEm4rKaaAc9GsfhC5+DngPJmXTeAmz+yfsVRa61PD2k9/CEQnLDvNUn9Qug"
  );
}

#[cfg(feature = "rand")]
#[test]
fn taproot_signing_uses_aux_randomness() {
  let first = crate::sign::sign_simple(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &[pk(WIF_PRIVATE_KEY)],
    None,
  )
  .unwrap()
  .to_string();
  let second = crate::sign::sign_simple(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &[pk(WIF_PRIVATE_KEY)],
    None,
  )
  .unwrap()
  .to_string();
  assert_ne!(first, second);
  assert_valid(verify_simple(&addr(TAPROOT_ADDRESS), "Hello World", &first));
  assert_valid(verify_simple(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &second,
  ));

  let address = Address::from_str(TAPROOT_ADDRESS).unwrap().assume_checked();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let mut psbt_a = create_bip322_psbt(&address, "Hello World", None).unwrap();
  let mut psbt_b = psbt_a.clone();
  sign_bip322_psbt_input(&mut psbt_a, &private_key, 0).unwrap();
  sign_bip322_psbt_input(&mut psbt_b, &private_key, 0).unwrap();
  assert_ne!(psbt_a.inputs[0].tap_key_sig, psbt_b.inputs[0].tap_key_sig);
  assert_valid(verify_full(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &finalize_bip322_psbt(psbt_a).unwrap().to_string(),
  ));
  assert_valid(verify_full(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &finalize_bip322_psbt(psbt_b).unwrap().to_string(),
  ));

  // Low-level helper stays deterministic when `aux_rand` is explicitly `None`.
  let secp = Secp256k1::new();
  let to_spend = create_to_spend(&address, "Hello World");
  let to_sign = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let sig_a =
    create_message_signature_taproot(&secp, &to_sign, &private_key, &to_spend.output, 0, None)
      .unwrap();
  let sig_b =
    create_message_signature_taproot(&secp, &to_sign, &private_key, &to_spend.output, 0, None)
      .unwrap();
  assert_eq!(sig_a, sig_b);
}

#[test]
fn roundtrip_taproot_simple() {
  assert_valid(crate::verify::verify_simple(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &crate::sign::sign_simple(
      &addr(TAPROOT_ADDRESS),
      "Hello World",
      &[pk(WIF_PRIVATE_KEY)],
      None,
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn roundtrip_taproot_full() {
  let proof = crate::sign::sign_full(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &[pk(WIF_PRIVATE_KEY)],
    None,
  )
  .unwrap();
  assert_eq!(
    proof.as_transaction().unwrap().input[0]
      .witness
      .nth(0)
      .unwrap()
      .len(),
    64
  );
  assert_valid(crate::verify::verify_full(
    &addr(TAPROOT_ADDRESS),
    "Hello World",
    &proof.to_string(),
  ));

  let pof = sign_pof(
    &addr(POF_P2TR_ADDRESS),
    POF_P2TR_MESSAGE,
    &[pk(POF_P2TR_CHALLENGE_KEY)],
    None,
    &[pof_p2tr_proof_input()],
  )
  .unwrap();
  let psbt = pof.as_psbt().unwrap();
  assert_eq!(
    psbt.inputs[0]
      .final_script_witness
      .as_ref()
      .unwrap()
      .nth(0)
      .unwrap()
      .len(),
    64
  );
  assert_eq!(
    psbt.inputs[1]
      .final_script_witness
      .as_ref()
      .unwrap()
      .nth(0)
      .unwrap()
      .len(),
    64
  );
  assert!(pof
    .verify(&addr(POF_P2TR_ADDRESS), POF_P2TR_MESSAGE)
    .is_valid());
}

#[test]
fn simple_sign_p2wpkh() {
  assert_eq!(
    crate::sign::sign_simple(&addr(SEGWIT_ADDRESS), "Hello World", &[pk(WIF_PRIVATE_KEY)], None).unwrap().to_string(),
    "smpAkgwRQIhAOzyynlqt93lOKJr+wmmxIens//zPzl9tqIOua93wO6MAiBi5n5EyAcPScOjf1lAqIUIQtr3zKNeavYabHyR8eGhowEhAsfxIAMZZEKUPYWI4BruhAQjzFT8FSFSajuFwrDL1Yhy"
  );

  assert_eq!(
    crate::sign::sign_simple(&addr(SEGWIT_ADDRESS), "", &[pk(WIF_PRIVATE_KEY)], None).unwrap().to_string(),
    "smpAkgwRQIhAPkJ1Q4oYS0htvyuSFHLxRQpFAY56b70UvE7Dxazen0ZAiAtZfFz1S6T6I23MWI2lK/pcNTWncuyL8UL+oMdydVgzAEhAsfxIAMZZEKUPYWI4BruhAQjzFT8FSFSajuFwrDL1Yhy"
  );
}

#[test]
fn roundtrip_p2wpkh_simple() {
  assert_valid(crate::verify::verify_simple(
    &addr(SEGWIT_ADDRESS),
    "Hello World",
    &crate::sign::sign_simple(
      &addr(SEGWIT_ADDRESS),
      "Hello World",
      &[pk(WIF_PRIVATE_KEY)],
      None,
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn roundtrip_p2wpkh_full() {
  assert_valid(crate::verify::verify_full(
    &addr(SEGWIT_ADDRESS),
    "Hello World",
    &crate::sign::sign_full(
      &addr(SEGWIT_ADDRESS),
      "Hello World",
      &[pk(WIF_PRIVATE_KEY)],
      None,
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn adding_aux_randomness_roundtrips() {
  let address = Address::from_str(TAPROOT_ADDRESS).unwrap().assume_checked();
  let message = "Hello World with aux randomness";
  let to_spend = create_to_spend(&address, message);
  let to_sign = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let mut aux_rand = [0u8; 32];
  rand::rng().fill_bytes(&mut aux_rand);

  let prevouts = [TxOut {
    value: Amount::ZERO,
    script_pubkey: to_spend.output[0].script_pubkey.clone(),
  }];

  let secp = Secp256k1::new();
  let witness =
    create_message_signature_taproot(&secp, &to_sign, &private_key, &prevouts, 0, Some(aux_rand))
      .unwrap();

  assert!(matches!(
    verify_witness(&address, message, &witness),
    Verification::Valid { .. }
  ));
}

#[test]
fn roundtrip_p2wsh_2of2_simple() {
  assert_valid(crate::verify::verify_simple(
    &addr(P2WSH_2OF2_ADDRESS),
    P2WSH_2OF2_MESSAGE,
    &crate::sign::sign_simple(
      &addr(P2WSH_2OF2_ADDRESS),
      P2WSH_2OF2_MESSAGE,
      &[pk(P2WSH_2OF2_PRIVATE_KEY_1), pk(P2WSH_2OF2_PRIVATE_KEY_2)],
      Some(&ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap()),
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn roundtrip_p2wsh_2of2_shuffled_keys() {
  assert_valid(crate::verify::verify_simple(
    &addr(P2WSH_2OF2_ADDRESS),
    P2WSH_2OF2_MESSAGE,
    &crate::sign::sign_simple(
      &addr(P2WSH_2OF2_ADDRESS),
      P2WSH_2OF2_MESSAGE,
      &[pk(P2WSH_2OF2_PRIVATE_KEY_2), pk(P2WSH_2OF2_PRIVATE_KEY_1)],
      Some(&ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap()),
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn roundtrip_p2pkh_full() {
  assert_valid(crate::verify::verify_full(
    &addr(LEGACY_ADDRESS),
    "Hello World",
    &crate::sign::sign_full(
      &addr(LEGACY_ADDRESS),
      "Hello World",
      &[pk(WIF_PRIVATE_KEY)],
      None,
    )
    .unwrap()
    .to_string(),
  ));
}

#[test]
fn single_sig_rejects_extra_keys() {
  assert!(matches!(
    crate::sign::sign_simple(
      &addr(SEGWIT_ADDRESS),
      "foo",
      &[pk(WIF_PRIVATE_KEY), pk(WIF_PRIVATE_KEY)],
      None
    ),
    Err(Error::SignatureCount {
      required: 1,
      provided: 2
    })
  ));
}

#[test]
fn sign_p2wpkh_rejects_mismatched_key() {
  assert!(matches!(
    crate::sign::sign_simple(
      &Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked(),
      "foo",
      &[PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap()],
      None,
    ),
    Err(Error::PublicKeyMismatch)
  ));
}

#[test]
fn sign_p2pkh_rejects_mismatched_key() {
  assert!(matches!(
    crate::sign::sign_full(
      &Address::from_str(LEGACY_ADDRESS).unwrap().assume_checked(),
      "foo",
      &[PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap()],
      None
    ),
    Err(Error::PublicKeyMismatch)
  ));
}

#[test]
fn mismatched_keys_rejected_for_all_address_types() {
  use rand::{rngs::StdRng, SeedableRng};

  let secp = Secp256k1::new();
  let mut rng = StdRng::seed_from_u64(0);

  let mut key = || loop {
    let mut bytes = [0; 32];
    rng.fill_bytes(&mut bytes);
    if let Ok(secret_key) = secp256k1::SecretKey::from_slice(&bytes) {
      break PrivateKey::new(secret_key, bitcoin::Network::Bitcoin);
    }
  };

  for _ in 0..10 {
    let k1 = key();
    let k2 = key();

    let pub_key = k1.public_key(&secp);
    let compressed_public_key = bitcoin::CompressedPublicKey::try_from(pub_key).unwrap();
    let (x_only_public_key, _parity) =
      XOnlyPublicKey::from_keypair(&Keypair::from_secret_key(&secp, &k1.inner));

    let addresses = [
      Address::p2wpkh(&compressed_public_key, bitcoin::Network::Bitcoin),
      Address::p2shwpkh(&compressed_public_key, bitcoin::Network::Bitcoin),
      Address::p2pkh(pub_key, bitcoin::Network::Bitcoin),
      Address::p2tr(&secp, x_only_public_key, None, bitcoin::Network::Bitcoin),
    ];

    for address in addresses {
      let result = crate::sign::sign_full(&address, "foo", &[k2], None);
      assert!(
        matches!(result, Err(Error::PublicKeyMismatch)),
        "{address}: got {result:?}"
      );

      assert_valid(verify_transaction(
        &address,
        "foo",
        &sign_full_unchecked(&address, "foo", &k1),
      ));

      // The same proof signed with the wrong key, bypassing the signers' check.
      let result = verify_transaction(&address, "foo", &sign_full_unchecked(&address, "foo", &k2));
      let rejected = match address.address_type() {
        // A nested signer pushes its own redeem script, which the address
        // does not commit to.
        Some(bitcoin::AddressType::P2sh) => {
          matches!(result, Verification::Invalid(Error::ToSignInvalid))
        }
        Some(bitcoin::AddressType::P2tr) => {
          matches!(
            result,
            Verification::Invalid(Error::SignatureInvalid { .. })
          )
        }
        _ => matches!(result, Verification::Invalid(Error::PublicKeyMismatch)),
      };
      assert!(rejected, "{address}: got {result:?}");
    }
  }
}

#[test]
fn multisig_rejects_duplicate_signer() {
  assert!(matches!(
    crate::sign::sign_simple(
      &addr(P2WSH_2OF2_ADDRESS),
      "foo",
      &[pk(P2WSH_2OF2_PRIVATE_KEY_1), pk(P2WSH_2OF2_PRIVATE_KEY_1)],
      Some(&ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap())
    ),
    Err(Error::DuplicateSigner)
  ));
}

#[test]
fn sign_rejects_no_private_keys() {
  let keys: &[PrivateKey] = &[];

  assert!(matches!(
    crate::sign::sign_simple(&addr(SEGWIT_ADDRESS), "foo", keys, None),
    Err(Error::NoPrivateKeys)
  ));
}

#[test]
fn sign_p2wsh_rejects_missing_witness_script() {
  assert!(matches!(
    crate::sign::sign_simple(
      &addr(P2WSH_2OF2_ADDRESS),
      "foo",
      &[pk(P2WSH_2OF2_PRIVATE_KEY_1), pk(P2WSH_2OF2_PRIVATE_KEY_2)],
      None
    ),
    Err(Error::InvalidWitness)
  ))
}

#[test]
fn public_signing_helpers_reject_out_of_range_inputs() {
  let address = Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked();
  let to_spend = create_to_spend(&address, "foo");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let private_keys = [private_key];
  let script = ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap();

  let secp = Secp256k1::new();
  assert!(matches!(
    create_message_signature_p2wpkh(&secp, &psbt, &private_key, &to_spend.output[0], 1),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2sh_p2wpkh(&secp, &mut psbt, &private_key, &to_spend.output[0], 1),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_taproot(&secp, &psbt, &private_key, &to_spend.output, 1, None),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_taproot(&secp, &psbt, &private_key, &[], 0, None),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2wsh(&secp, &psbt, &private_keys, &script, &to_spend.output[0], 1),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2sh_p2wsh(
      &secp,
      &mut psbt,
      &private_keys,
      &script,
      &to_spend.output[0],
      1
    ),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2sh_multisig(
      &secp,
      &mut psbt,
      &private_keys,
      &script,
      &to_spend.output[0],
      1
    ),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2pkh(&secp, &mut psbt, &private_key, &to_spend.output[0], 1),
    Err(Error::ToSignInvalid)
  ));

  // Mismatched psbt.inputs vs unsigned_tx.input length at index 0.
  psbt.inputs.clear();
  assert!(matches!(
    create_message_signature_p2sh_p2wpkh(&secp, &mut psbt, &private_key, &to_spend.output[0], 0),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_taproot(&secp, &psbt, &private_key, &to_spend.output, 0, None),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2sh_p2wsh(
      &secp,
      &mut psbt,
      &private_keys,
      &script,
      &to_spend.output[0],
      0
    ),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2sh_multisig(
      &secp,
      &mut psbt,
      &private_keys,
      &script,
      &to_spend.output[0],
      0
    ),
    Err(Error::ToSignInvalid)
  ));
  assert!(matches!(
    create_message_signature_p2pkh(&secp, &mut psbt, &private_key, &to_spend.output[0], 0),
    Err(Error::ToSignInvalid)
  ));
}

#[test]
fn create_to_sign_rejects_invalid_to_spend() {
  type Mutation = fn(&mut Transaction);

  let address = Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked();
  let valid = create_to_spend(&address, "foo");

  let cases: &[(&str, Mutation)] = &[
    ("empty outputs", |tx| tx.output.clear()),
    ("multiple outputs", |tx| {
      tx.output.push(tx.output[0].clone());
    }),
    ("non-zero output value", |tx| {
      tx.output[0].value = Amount::from_sat(1);
    }),
    ("wrong version", |tx| tx.version = Version(2)),
    ("non-zero lock time", |tx| {
      tx.lock_time = LockTime::from_height(1).unwrap();
    }),
    ("empty inputs", |tx| tx.input.clear()),
    ("multiple inputs", |tx| {
      tx.input.push(tx.input[0].clone());
    }),
    ("non-null previous output", |tx| {
      tx.input[0].previous_output.vout = 0;
    }),
    ("non-zero sequence", |tx| {
      tx.input[0].sequence = Sequence(1);
    }),
    ("non-empty witness", |tx| {
      tx.input[0].witness.push([1]);
    }),
    ("empty script_sig", |tx| {
      tx.input[0].script_sig = ScriptBuf::new();
    }),
    ("wrong script_sig prefix", |tx| {
      let mut bytes = tx.input[0].script_sig.to_bytes();
      bytes[0] = opcodes::all::OP_PUSHNUM_1.to_u8();
      tx.input[0].script_sig = ScriptBuf::from_bytes(bytes);
    }),
    ("wrong script_sig push opcode", |tx| {
      let mut bytes = tx.input[0].script_sig.to_bytes();
      bytes[1] = opcodes::all::OP_PUSHBYTES_31.to_u8();
      tx.input[0].script_sig = ScriptBuf::from_bytes(bytes);
    }),
  ];

  for (name, mutate) in cases {
    let mut invalid = valid.clone();
    mutate(&mut invalid);
    let result = create_to_sign(&invalid, None, LockParams::default());
    assert!(
      matches!(result, Err(Error::ToSpendInvalid)),
      "{name}: got {result:?}"
    );
  }
}

#[test]
fn p2wsh_helper_rejects_mismatched_prevout() {
  let address = Address::from_str(P2WSH_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let witness_script = ScriptBuf::from_hex(P2WSH_2OF2_WITNESS_SCRIPT).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let private_keys = [
    PrivateKey::from_wif(P2WSH_2OF2_PRIVATE_KEY_1).unwrap(),
    PrivateKey::from_wif(P2WSH_2OF2_PRIVATE_KEY_2).unwrap(),
  ];
  let p2wsh_script = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
  let wrong_prevouts = [
    TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new_p2sh(&p2wsh_script.script_hash()),
    },
    TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new_p2sh(&witness_script.script_hash()),
    },
  ];

  let secp = Secp256k1::new();
  for wrong_prevout in &wrong_prevouts {
    assert!(matches!(
      create_message_signature_p2wsh(
        &secp,
        &psbt,
        &private_keys,
        &witness_script,
        wrong_prevout,
        0
      ),
      Err(Error::WitnessScriptMismatch)
    ));
  }
}

#[test]
fn p2sh_p2wsh_helper_binds_prevout_and_sets_script_sig() {
  let secp = Secp256k1::new();
  let address = Address::from_str(P2SH_P2WSH_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let witness_script = ScriptBuf::from_hex(P2SH_P2WSH_2OF2_WITNESS_SCRIPT).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let private_keys = [
    PrivateKey::from_wif(P2SH_P2WSH_2OF2_PRIVATE_KEY_1).unwrap(),
    PrivateKey::from_wif(P2SH_P2WSH_2OF2_PRIVATE_KEY_2).unwrap(),
  ];
  let wrong_prevouts = [
    TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new_p2wsh(&witness_script.wscript_hash()),
    },
    TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new_p2sh(&witness_script.script_hash()),
    },
  ];

  for wrong_prevout in &wrong_prevouts {
    assert!(matches!(
      create_message_signature_p2sh_p2wsh(
        &secp,
        &mut psbt,
        &private_keys,
        &witness_script,
        wrong_prevout,
        0
      ),
      Err(Error::WitnessScriptMismatch)
    ));
    assert!(psbt.inputs[0].final_script_sig.is_none());
  }

  let witness = create_message_signature_p2sh_p2wsh(
    &secp,
    &mut psbt,
    &private_keys,
    &witness_script,
    &to_spend.output[0],
    0,
  )
  .unwrap();
  assert!(psbt.inputs[0].final_script_sig.is_some());
  psbt.inputs[0].final_script_witness = Some(witness);
  assert_valid(verify_transaction(
    &address,
    "foo",
    &psbt.extract_tx().unwrap(),
  ));
}

#[test]
fn p2sh_multisig_helper_binds_prevout_and_sets_script_sig() {
  let secp = Secp256k1::new();
  let address = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let redeem_script = ScriptBuf::from_hex(P2SH_MULTISIG_2OF2_REDEEM_SCRIPT).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let private_keys = [
    PrivateKey::from_wif(P2SH_MULTISIG_2OF2_PRIVATE_KEY_1).unwrap(),
    PrivateKey::from_wif(P2SH_MULTISIG_2OF2_PRIVATE_KEY_2).unwrap(),
  ];
  let p2wsh_script = ScriptBuf::new_p2wsh(&redeem_script.wscript_hash());
  let wrong_prevouts = [
    TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new_p2sh(&p2wsh_script.script_hash()),
    },
    TxOut {
      value: Amount::ZERO,
      script_pubkey: p2wsh_script,
    },
  ];

  for wrong_prevout in &wrong_prevouts {
    assert!(matches!(
      create_message_signature_p2sh_multisig(
        &secp,
        &mut psbt,
        &private_keys,
        &redeem_script,
        wrong_prevout,
        0
      ),
      Err(Error::WitnessScriptMismatch)
    ));
    assert!(psbt.inputs[0].final_script_sig.is_none());
  }

  let witness = create_message_signature_p2sh_multisig(
    &secp,
    &mut psbt,
    &private_keys,
    &redeem_script,
    &to_spend.output[0],
    0,
  )
  .unwrap();
  assert!(witness.is_empty());
  assert!(psbt.inputs[0].final_script_sig.is_some());
  assert_valid(verify_transaction(
    &address,
    "foo",
    &psbt.extract_tx().unwrap(),
  ));
}

#[test]
fn p2wpkh_helper_rejects_mismatched_prevout() {
  let secp = Secp256k1::new();
  let address = Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let pub_key = private_key.public_key(&secp);
  let nested_script =
    ScriptBuf::new_p2sh(&ScriptBuf::new_p2wpkh(&pub_key.wpubkey_hash().unwrap()).script_hash());
  let wrong_prevout = TxOut {
    value: Amount::ZERO,
    script_pubkey: nested_script,
  };

  assert!(matches!(
    create_message_signature_p2wpkh(&secp, &psbt, &private_key, &wrong_prevout, 0),
    Err(Error::PublicKeyMismatch)
  ));
}

#[test]
fn p2sh_p2wpkh_helper_binds_prevout_and_sets_script_sig() {
  let secp = Secp256k1::new();
  let address = Address::from_str(NESTED_SEGWIT_ADDRESS)
    .unwrap()
    .assume_checked();
  let private_key = PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY).unwrap();
  let to_spend = create_to_spend(&address, "foo");
  let mut psbt = create_to_sign(&to_spend, None, LockParams::default()).unwrap();
  let pub_key = private_key.public_key(&secp);
  let native_script = ScriptBuf::new_p2wpkh(&pub_key.wpubkey_hash().unwrap());
  let wrong_prevout = TxOut {
    value: Amount::ZERO,
    script_pubkey: native_script,
  };

  assert!(matches!(
    create_message_signature_p2sh_p2wpkh(&secp, &mut psbt, &private_key, &wrong_prevout, 0),
    Err(Error::PublicKeyMismatch)
  ));
  assert!(psbt.inputs[0].final_script_sig.is_none());

  let witness =
    create_message_signature_p2sh_p2wpkh(&secp, &mut psbt, &private_key, &to_spend.output[0], 0)
      .unwrap();
  assert!(psbt.inputs[0].final_script_sig.is_some());
  psbt.inputs[0].final_script_witness = Some(witness);
  assert_valid(verify_transaction(
    &address,
    "foo",
    &psbt.extract_tx().unwrap(),
  ));
}

#[test]
fn sign_and_finalize_psbt_reject_invalid_additional_outpoints() {
  let address = Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked();
  let build = || {
    let second = ProofInput {
      outpoint: OutPoint {
        txid: "2222222222222222222222222222222222222222222222222222222222222222"
          .parse()
          .unwrap(),
        vout: 0,
      },
      ..pof_p2tr_proof_input()
    };
    create_bip322_psbt_with_options(
      &address,
      "foo",
      &[pof_p2tr_proof_input(), second],
      SignOptions {
        witness_script: None,
        locks: LockParams::default(),
      },
    )
    .unwrap()
  };

  let mut null = build();
  null.unsigned_tx.input[1].previous_output = OutPoint::default();
  let mut duplicate = build();
  duplicate.unsigned_tx.input[2].previous_output = duplicate.unsigned_tx.input[1].previous_output;

  for psbt in [null, duplicate] {
    let mut psbt = Psbt::deserialize(&psbt.serialize()).unwrap();
    assert!(matches!(
      sign_bip322_psbt_input(
        &mut psbt,
        &PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap(),
        0,
      ),
      Err(Error::ToSignInvalid)
    ));
    assert!(matches!(
      finalize_bip322_psbt(psbt),
      Err(Error::ToSignInvalid)
    ));
  }
}
