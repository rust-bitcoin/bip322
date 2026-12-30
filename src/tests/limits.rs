use super::fixtures::*;
use super::*;
use crate::verify::preflight;

/// A bare hashlock, which miniscript cannot express, so the interpreter
/// leaves any spend of it inconclusive unless a structural rule rejects it
/// first.
fn inexpressible_script() -> ScriptBuf {
  ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_SHA256)
    .push_slice([7; 32])
    .push_opcode(opcodes::all::OP_EQUAL)
    .into_script()
}

/// Verifies a full P2WSH proof whose witness is `witness`.
fn verify_p2wsh(witness_script: &ScriptBuf, witness: Witness) -> Verification {
  let address = Address::p2wsh(witness_script, bitcoin::Network::Bitcoin);
  let mut to_sign = create_to_sign(
    &create_to_spend(&address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  to_sign.input[0].witness = witness;
  verify_transaction(&address, "foo", &to_sign)
}

/// Verifies a full P2TR script-path proof of `tapscript` whose initial
/// stack is `stack`.
fn verify_tapscript(tapscript: &ScriptBuf, stack: Vec<Vec<u8>>) -> Verification {
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let (address, mut to_sign, _signature, control_block) =
    p2tr_script_path_spend(tapscript, &private_key, TapSighashType::Default);
  let mut witness = Witness::new();
  for item in stack {
    witness.push(item);
  }
  witness.push(tapscript.as_bytes());
  witness.push(control_block);
  to_sign.input[0].witness = witness;
  verify_transaction(&address, "foo", &to_sign)
}

/// A witness of `count` empty items followed by `tail`, decoded from its
/// encoding because pushing items one by one is quadratic.
fn witness_with_empty_items(count: usize, tail: &[&[u8]]) -> Witness {
  let mut bytes = Vec::new();
  bitcoin::consensus::encode::VarInt((count + tail.len()) as u64)
    .consensus_encode(&mut bytes)
    .unwrap();
  bytes.resize(bytes.len() + count, 0);
  for item in tail {
    bitcoin::consensus::encode::VarInt(item.len() as u64)
      .consensus_encode(&mut bytes)
      .unwrap();
    bytes.extend_from_slice(item);
  }
  bitcoin::consensus::deserialize(&bytes).unwrap()
}

#[test]
fn v0_witness_stack_is_limited_to_1000_items() {
  let witness_script = inexpressible_script();

  assert!(matches!(
    verify_p2wsh(
      &witness_script,
      witness_with_empty_items(1000, &[witness_script.as_bytes()])
    ),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_p2wsh(
      &witness_script,
      witness_with_empty_items(1001, &[witness_script.as_bytes()])
    ),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn v0_witness_items_are_limited_to_520_bytes() {
  let witness_script = inexpressible_script();

  assert!(matches!(
    verify_p2wsh(
      &witness_script,
      Witness::from_slice(&[vec![0; 520], witness_script.to_bytes()])
    ),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_p2wsh(
      &witness_script,
      Witness::from_slice(&[vec![0; 521], witness_script.to_bytes()])
    ),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // The same limit applies to P2WPKH, before the oversized key is parsed.
  let (address, mut to_sign) = full_p2wpkh_to_sign();
  let signature = to_sign.input[0].witness.nth(0).unwrap().to_vec();
  to_sign.input[0].witness = Witness::from_slice(&[signature, vec![2; 521]]);
  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn tapscript_stack_limits_yield_to_op_success() {
  let empty = ScriptBuf::new();
  let op_success = ScriptBuf::from_bytes(vec![0x50]);

  // An empty tapscript requires a single true item, so a stack that passes
  // the limits fails the script instead.
  assert!(matches!(
    verify_tapscript(&empty, vec![vec![1]; 1000]),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
  assert!(matches!(
    verify_tapscript(&empty, vec![vec![1]; 1001]),
    Verification::Invalid(Error::InvalidWitness)
  ));
  assert!(matches!(
    verify_tapscript(&op_success, vec![vec![1]; 1001]),
    Verification::Inconclusive
  ));

  assert_valid(verify_tapscript(&empty, vec![vec![1; 520]]));
  assert!(matches!(
    verify_tapscript(&empty, vec![vec![1; 521]]),
    Verification::Invalid(Error::InvalidWitness)
  ));
  assert!(matches!(
    verify_tapscript(&op_success, vec![vec![1; 521]]),
    Verification::Inconclusive
  ));
}

#[test]
fn scripts_are_limited_to_10000_bytes() {
  // A scriptSig of a well-formed push of the key and an oversized "signature"
  // fails at the signature, unless it exceeds the script size limit first.
  let address = Address::from_str(LEGACY_ADDRESS).unwrap().assume_checked();
  let public_key = PrivateKey::from_wif(WIF_PRIVATE_KEY)
    .unwrap()
    .public_key(&Secp256k1::new());
  let verify_script_sig = |length: usize| {
    let mut signature = vec![0; length - 37];
    *signature.last_mut().unwrap() = EcdsaSighashType::All as u8;
    let mut to_sign = create_to_sign(
      &create_to_spend(&address, "foo"),
      None,
      LockParams::default(),
    )
    .unwrap()
    .unsigned_tx;
    to_sign.input[0].script_sig = ScriptBuf::builder()
      .push_slice(push_bytes(&signature))
      .push_key(&public_key)
      .into_script();
    assert_eq!(to_sign.input[0].script_sig.len(), length);
    verify_transaction(&address, "foo", &to_sign)
  };
  assert!(matches!(
    verify_script_sig(10_000),
    Verification::Invalid(Error::SignatureInvalid { .. })
  ));
  assert!(matches!(
    verify_script_sig(10_001),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let verify_witness_script = |length: usize| {
    let witness_script = ScriptBuf::from_bytes(vec![opcodes::all::OP_PUSHNUM_1.to_u8(); length]);
    verify_p2wsh(
      &witness_script,
      Witness::from_slice(&[witness_script.as_bytes()]),
    )
  };
  assert!(matches!(
    verify_witness_script(10_000),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_witness_script(10_001),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn huge_witness_stacks_are_rejected_without_materializing() {
  // Just under the weight limit, which to_sign must also satisfy.
  const ITEMS: usize = 3_999_000;

  let witness_script = inexpressible_script();
  let witness = witness_with_empty_items(ITEMS, &[witness_script.as_bytes()]);
  assert!(matches!(
    verify_p2wsh(&witness_script, witness),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let tapscript = single_key_tapscript(&private_key);
  let (address, mut to_sign, _signature, control_block) =
    p2tr_script_path_spend(&tapscript, &private_key, TapSighashType::Default);
  to_sign.input[0].witness =
    witness_with_empty_items(ITEMS, &[tapscript.as_bytes(), &control_block]);
  assert!(to_sign.weight() <= bitcoin::Weight::MAX_BLOCK);
  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn encoded_witnesses_reject_more_than_max_witness_items() {
  let excessive = witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]);
  let mut witness_bytes = Vec::new();
  excessive.consensus_encode(&mut witness_bytes).unwrap();

  let v0 = Address::from_str(SEGWIT_ADDRESS).unwrap().assume_checked();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  assert!(matches!(
    verify_simple(&v0, "foo", &simple),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let mut to_sign = create_to_sign(&create_to_spend(&v0, "foo"), None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  to_sign.input[0].witness = excessive.clone();
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  assert!(matches!(
    verify_full(&v0, "foo", &full),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // A V1 witness of empty items has no valid control block, so both typed and
  // encoded verifiers reject it as Invalid (never short-circuiting to
  // Inconclusive before decoding). Genuine upgradeable V1 witnesses
  // (OP_SUCCESSx / unknown leaf versions) are tested below.
  let v1 = Address::from_str(TAPROOT_ADDRESS).unwrap().assume_checked();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  assert!(matches!(
    verify_simple(&v1, "foo", &simple),
    Verification::Invalid(Error::InvalidWitness)
  ));

  let mut to_sign = create_to_sign(&create_to_spend(&v1, "foo"), None, LockParams::default())
    .unwrap()
    .unsigned_tx;
  to_sign.input[0].witness = excessive;
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  assert!(matches!(
    verify_full(&v1, "foo", &full),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn encoded_upgradeable_taproot_witnesses_are_inconclusive() {
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let success_script = ScriptBuf::from_bytes(vec![0x50]);
  let (address, mut to_sign, _signature, control_block) =
    p2tr_script_path_spend(&success_script, &private_key, TapSighashType::Default);
  let witness = witness_with_empty_items(
    MAX_WITNESS_ITEMS - 1,
    &[success_script.as_bytes(), &control_block],
  );
  assert_eq!(witness.len(), MAX_WITNESS_ITEMS + 1);

  let mut witness_bytes = Vec::new();
  witness.consensus_encode(&mut witness_bytes).unwrap();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  assert!(matches!(
    verify_simple(&address, "foo", &simple),
    Verification::Inconclusive
  ));

  to_sign.input[0].witness = witness;
  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Inconclusive
  ));
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  assert!(matches!(
    verify_full(&address, "foo", &full),
    Verification::Inconclusive
  ));
}

#[test]
fn encoded_unknown_leaf_version_over_the_item_limit_is_inconclusive() {
  let secp = Secp256k1::new();
  let internal_key = PrivateKey::from_wif(NESTED_SEGWIT_WIF_PRIVATE_KEY)
    .unwrap()
    .public_key(&secp)
    .inner
    .x_only_public_key()
    .0;
  let tapscript = ScriptBuf::from_bytes(vec![0x51]);
  let leaf_version = bitcoin::taproot::LeafVersion::from_consensus(0xc2).unwrap();
  let spend_info = bitcoin::taproot::TaprootBuilder::new()
    .add_leaf_with_ver(0, tapscript.clone(), leaf_version)
    .unwrap()
    .finalize(&secp, internal_key)
    .unwrap();
  let address = Address::p2tr(
    &secp,
    internal_key,
    spend_info.merkle_root(),
    bitcoin::Network::Bitcoin,
  );
  let control_block = spend_info
    .control_block(&(tapscript.clone(), leaf_version))
    .unwrap()
    .serialize();
  let witness = witness_with_empty_items(
    MAX_WITNESS_ITEMS - 1,
    &[tapscript.as_bytes(), &control_block],
  );

  let mut witness_bytes = Vec::new();
  witness.consensus_encode(&mut witness_bytes).unwrap();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  assert!(matches!(
    verify_simple(&address, "foo", &simple),
    Verification::Inconclusive
  ));

  let mut to_sign = create_to_sign(
    &create_to_spend(&address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  to_sign.input[0].witness = witness;
  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Inconclusive
  ));
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  assert!(matches!(
    verify_full(&address, "foo", &full),
    Verification::Inconclusive
  ));
}

#[test]
fn encoded_unknown_v1_witnesses_are_inconclusive() {
  let program = bitcoin::WitnessProgram::new(bitcoin::WitnessVersion::V1, &[0x4e, 0x73]).unwrap();
  let address = Address::from_witness_program(program, bitcoin::Network::Bitcoin);
  let witness = witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]);

  let mut witness_bytes = Vec::new();
  witness.consensus_encode(&mut witness_bytes).unwrap();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  // Per BIP-322, Simple is restricted to P2WPKH, P2WSH, and P2TR.
  assert!(matches!(
    verify_simple(&address, "foo", &simple),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
  assert!(matches!(
    verify_witness(&address, "foo", &witness),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));

  let mut to_sign = create_to_sign(
    &create_to_spend(&address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  to_sign.input[0].witness = witness;
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  assert!(matches!(
    verify_full(&address, "foo", &full),
    Verification::Inconclusive
  ));
}

#[test]
fn encoded_p2sh_witnesses_over_the_item_limit_are_rejected_when_invalid() {
  let address = Address::from_str(P2SH_MULTISIG_2OF2_ADDRESS)
    .unwrap()
    .assume_checked();
  let witness = witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]);

  let mut witness_bytes = Vec::new();
  witness.consensus_encode(&mut witness_bytes).unwrap();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  // Simple proofs are restricted to native segwit, so this is rejected
  // before the witness is decoded.
  assert!(matches!(
    verify_simple(&address, "foo", &simple),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));

  let mut to_sign = create_to_sign(
    &create_to_spend(&address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  to_sign.input[0].witness = witness;
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  // Bare P2SH with empty scriptSig and non-empty witness is rejected by both
  // typed and encoded verifiers (no preflight shortcut to Inconclusive).
  assert!(matches!(
    verify_transaction(&address, "foo", &to_sign),
    Verification::Invalid(Error::InvalidWitness)
  ));
  assert!(matches!(
    verify_full(&address, "foo", &full),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn encoded_psbt_non_witness_utxo_over_the_witness_budget_is_inconclusive() {
  let (address, base_psbt) =
    pof_with_bare_proof_input(ScriptBuf::new_p2pkh(&bitcoin::PubkeyHash::all_zeros()));
  let challenge_items = base_psbt.inputs[0]
    .final_script_witness
    .as_ref()
    .map_or(0, Witness::len);

  // At exact MAX_PSBT_WITNESS_ITEMS, decoding succeeds and verification runs
  // (failing as Invalid rather than returning Inconclusive / ResourceLimit).
  let mut exact_psbt = base_psbt.clone();
  exact_psbt.unsigned_tx.input[0].previous_output.vout = 1;
  exact_psbt.inputs[1]
    .non_witness_utxo
    .as_mut()
    .unwrap()
    .input[0]
    .witness = witness_with_empty_items(MAX_PSBT_WITNESS_ITEMS - challenge_items, &[]);
  let exact_encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(exact_psbt.serialize())
  );
  assert!(Proof::from_base64(&exact_encoded).is_ok());
  assert!(matches!(
    verify_psbt(&address, POF_P2TR_MESSAGE, &exact_psbt),
    Verification::Invalid(Error::ToSignInvalid)
  ));
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &exact_encoded),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // At MAX_PSBT_WITNESS_ITEMS + 1, both decode_psbt_bytes (Proof::from_base64)
  // and verify_psbt / verify_pof trigger the resource limit.
  let mut over_psbt = base_psbt;
  over_psbt.inputs[1].non_witness_utxo.as_mut().unwrap().input[0].witness =
    witness_with_empty_items(MAX_PSBT_WITNESS_ITEMS - challenge_items + 1, &[]);
  let over_encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(over_psbt.serialize())
  );
  assert!(matches!(
    Proof::from_base64(&over_encoded),
    Err(Error::ResourceLimit)
  ));
  assert!(matches!(
    verify_psbt(&address, POF_P2TR_MESSAGE, &over_psbt),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &over_encoded),
    Verification::Inconclusive
  ));
}

#[test]
fn witness_item_limit_boundaries_are_inclusive() {
  assert_eq!(MAX_WITNESS_ITEMS, 1003);

  assert_eq!(
    preflight::witness_with_limit(&[0xff], Some(MAX_WITNESS_ITEMS)),
    preflight::Check::Malformed
  );

  let at_limit = witness_with_empty_items(MAX_WITNESS_ITEMS, &[]);
  let mut bytes = Vec::new();
  at_limit.consensus_encode(&mut bytes).unwrap();
  assert_eq!(
    preflight::witness_with_limit(&bytes, Some(MAX_WITNESS_ITEMS)),
    preflight::Check::Valid(())
  );

  let over_limit = witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]);
  let mut bytes = Vec::new();
  over_limit.consensus_encode(&mut bytes).unwrap();
  assert_eq!(
    preflight::witness_with_limit(&bytes, Some(MAX_WITNESS_ITEMS)),
    preflight::Check::OverLimit
  );

  let witness_script = inexpressible_script();
  let address = Address::p2wsh(&witness_script, bitcoin::Network::Bitcoin);
  let witness = witness_with_empty_items(MAX_STACK_SIZE, &[witness_script.as_bytes()]);
  assert_eq!(witness.len(), MAX_STACK_SIZE + 1);
  let mut bytes = Vec::new();
  witness.consensus_encode(&mut bytes).unwrap();
  let encoded = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&bytes)
  );
  assert!(matches!(
    verify_simple(&address, "foo", &encoded),
    Verification::Inconclusive
  ));

  let (_, mut psbt) =
    pof_with_bare_proof_input(ScriptBuf::new_p2pkh(&bitcoin::PubkeyHash::all_zeros()));
  psbt.inputs[1].final_script_witness = Some(witness_with_empty_items(5, &[]));
  let psbt_bytes = psbt.serialize();
  let shape = preflight::PsbtShape {
    inputs: psbt.inputs.len(),
    outputs: psbt.outputs.len(),
  };
  assert_eq!(
    preflight::psbt_with_limit(&psbt_bytes, Some(5)),
    preflight::Check::Valid(shape)
  );
  assert_eq!(
    preflight::psbt_with_limit(&psbt_bytes, Some(4)),
    preflight::Check::OverLimit
  );
  assert_eq!(
    preflight::psbt_with_limit(&psbt_bytes, None),
    preflight::Check::Valid(shape)
  );

  let (_, mut tx) = full_p2wpkh_to_sign();
  tx.input[0].witness = witness_with_empty_items(5, &[]);
  let tx_bytes = bitcoin::consensus::serialize(&tx);
  assert_eq!(
    preflight::transaction_with_limit(&tx_bytes, Some(6)),
    preflight::Check::Valid(())
  );
  assert_eq!(
    preflight::transaction_with_limit(&tx_bytes, Some(5)),
    preflight::Check::Valid(())
  );
  assert_eq!(
    preflight::transaction_with_limit(&tx_bytes, Some(4)),
    preflight::Check::OverLimit
  );
  assert_eq!(
    preflight::transaction_with_limit(&[0xff], Some(5)),
    preflight::Check::Malformed
  );
  assert_eq!(
    preflight::transaction_with_limit(&tx_bytes, None),
    preflight::Check::Valid(())
  );

  #[cfg(feature = "fuzzing")]
  {
    assert_eq!(preflight::psbt_pair_count(b"not-a-psbt"), None);
    let Some((pairs, trailing)) = preflight::psbt_pair_count(&psbt_bytes) else {
      panic!("expected valid psbt_pair_count");
    };
    assert!(pairs > 1, "expected multiple PSBT pairs, got {pairs}");
    assert!(!trailing);
    let mut with_trailing = psbt_bytes.clone();
    with_trailing.push(0);
    assert_eq!(
      preflight::psbt_pair_count(&with_trailing),
      Some((pairs, true))
    );
  }
}

#[test]
fn future_witness_versions_stay_inconclusive_over_the_item_limit() {
  let program = bitcoin::WitnessProgram::new(bitcoin::WitnessVersion::V2, &[7; 32]).unwrap();
  let address = Address::from_witness_program(program, bitcoin::Network::Bitcoin);
  let witness = witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]);

  let mut witness_bytes = Vec::new();
  witness.consensus_encode(&mut witness_bytes).unwrap();
  let simple = format!(
    "{SIMPLE_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&witness_bytes)
  );
  // Simple only supports P2WPKH, P2WSH, and P2TR.
  assert!(matches!(
    verify_simple(&address, "foo", &simple),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));
  assert!(matches!(
    verify_witness(&address, "foo", &witness),
    Verification::Invalid(Error::SimpleFormatUnsupported { .. })
  ));

  let mut to_sign = create_to_sign(
    &create_to_spend(&address, "foo"),
    None,
    LockParams::default(),
  )
  .unwrap()
  .unsigned_tx;
  to_sign.input[0].witness = witness;
  let mut transaction_bytes = Vec::new();
  to_sign.consensus_encode(&mut transaction_bytes).unwrap();
  let full = format!(
    "{FULL_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&transaction_bytes)
  );
  assert!(matches!(
    verify_full(&address, "foo", &full),
    Verification::Inconclusive
  ));
}

#[test]
fn psbt_final_witnesses_stay_inconclusive_over_the_item_limit() {
  let program = bitcoin::WitnessProgram::new(bitcoin::WitnessVersion::V2, &[7; 32]).unwrap();
  let script_pubkey =
    Address::from_witness_program(program, bitcoin::Network::Bitcoin).script_pubkey();
  let (address, mut psbt) = pof_with_bare_proof_input(script_pubkey);
  psbt.inputs[1].final_script_witness = Some(witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]));

  let encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(psbt.serialize())
  );
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &encoded),
    Verification::Inconclusive
  ));
}

#[test]
fn p2sh_stack_is_limited_to_1000_items_of_520_bytes() {
  let redeem_script = inexpressible_script();
  let address = Address::p2sh(&redeem_script, bitcoin::Network::Bitcoin).unwrap();
  let verify = |stack: &[Vec<u8>]| {
    let mut to_sign = create_to_sign(
      &create_to_spend(&address, "foo"),
      None,
      LockParams::default(),
    )
    .unwrap()
    .unsigned_tx;
    to_sign.input[0].script_sig = stack
      .iter()
      .fold(ScriptBuf::builder(), |builder, item| {
        builder.push_slice(push_bytes(item))
      })
      .push_slice(push_bytes(redeem_script.as_bytes()))
      .into_script();
    verify_transaction(&address, "foo", &to_sign)
  };

  // The redeem script itself is the last of the scriptSig's stack items.
  assert!(matches!(
    verify(&vec![Vec::new(); 999]),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify(&vec![Vec::new(); 1000]),
    Verification::Invalid(Error::InvalidWitness)
  ));

  assert!(matches!(
    verify(&[vec![0; 520]]),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify(&[vec![0; 521]]),
    Verification::Invalid(Error::InvalidWitness)
  ));
}

#[test]
fn sigops_cost_limit_boundary_and_weighting() {
  // OP_0 OP_IF <body...> OP_ENDIF OP_1 — unexecuted sigops still count under
  // Bitcoin consensus, and the non-miniscript script leaves the verdict
  // Inconclusive unless the sigops cost exceeds MAX_BLOCK_SIGOPS_COST (80_000).
  let unexecuted_sigops_script = |multisigs: usize, accurate_16: bool, checksigs: usize| {
    let mut bytes = vec![opcodes::OP_0.to_u8(), opcodes::all::OP_IF.to_u8()];
    if accurate_16 {
      bytes.push(opcodes::all::OP_PUSHNUM_16.to_u8());
      bytes.push(opcodes::all::OP_CHECKMULTISIG.to_u8());
    }
    bytes.extend(std::iter::repeat(opcodes::all::OP_CHECKMULTISIG.to_u8()).take(multisigs));
    bytes.extend(std::iter::repeat(opcodes::all::OP_CHECKSIG.to_u8()).take(checksigs));
    bytes.push(opcodes::all::OP_ENDIF.to_u8());
    bytes.push(opcodes::all::OP_PUSHNUM_1.to_u8());
    ScriptBuf::from_bytes(bytes)
  };

  let p2sh_max = unexecuted_sigops_script(199, false, 0); // 199 * 20 * 4 = 15_920 cost each

  let verify_pof_scripts = |challenge_addr: &str,
                            challenge_key: &str,
                            p2sh_redeems: &[ScriptBuf],
                            p2wsh_script: Option<&ScriptBuf>| {
    let address = Address::from_str(challenge_addr).unwrap().assume_checked();
    let private_key = PrivateKey::from_wif(challenge_key).unwrap();
    let to_spend = create_to_spend(&address, "foo");

    // Put all P2SH outputs in one shared prev_tx and any P2WSH output as witness_utxo.
    let prev_tx = Transaction {
      version: Version(2),
      lock_time: LockTime::ZERO,
      input: vec![TxIn::default()],
      output: p2sh_redeems
        .iter()
        .map(|redeem| TxOut {
          value: Amount::from_sat(1000),
          script_pubkey: ScriptBuf::new_p2sh(&redeem.script_hash()),
        })
        .collect(),
    };
    let prev_txid = prev_tx.compute_txid();

    let mut inputs = vec![TxIn {
      previous_output: OutPoint {
        txid: to_spend.compute_txid(),
        vout: 0,
      },
      script_sig: ScriptBuf::new(),
      sequence: Sequence::ZERO,
      witness: Witness::new(),
    }];
    let mut prevouts = vec![to_spend.output[0].clone()];
    for (vout, txout) in prev_tx.output.iter().enumerate() {
      inputs.push(TxIn {
        previous_output: OutPoint {
          txid: prev_txid,
          vout: vout as u32,
        },
        script_sig: ScriptBuf::new(),
        sequence: Sequence::ZERO,
        witness: Witness::new(),
      });
      prevouts.push(txout.clone());
    }
    if let Some(ws) = p2wsh_script {
      inputs.push(TxIn {
        previous_output: OutPoint {
          txid: "2222222222222222222222222222222222222222222222222222222222222222"
            .parse()
            .unwrap(),
          vout: 0,
        },
        script_sig: ScriptBuf::new(),
        sequence: Sequence::ZERO,
        witness: Witness::new(),
      });
      prevouts.push(TxOut {
        value: Amount::from_sat(1000),
        script_pubkey: ScriptBuf::new_p2wsh(&ws.wscript_hash()),
      });
    }

    let unsigned = Transaction {
      version: Version(0),
      lock_time: LockTime::ZERO,
      input: inputs,
      output: vec![TxOut {
        value: Amount::ZERO,
        script_pubkey: op_return(),
      }],
    };
    let mut psbt = Psbt::from_unsigned_tx(unsigned).unwrap();
    psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
    let secp = Secp256k1::new();
    let challenge_witness = if address.script_pubkey().is_p2tr() {
      create_message_signature_taproot(&secp, &psbt, &private_key, &prevouts, 0, None).unwrap()
    } else {
      create_message_signature_p2wpkh(&secp, &psbt, &private_key, &prevouts[0], 0).unwrap()
    };
    psbt.inputs[0].final_script_witness = Some(challenge_witness);

    for (i, redeem) in p2sh_redeems.iter().enumerate() {
      if i == 0 {
        psbt.inputs[i + 1].non_witness_utxo = Some(prev_tx.clone());
      }
      psbt.inputs[i + 1].final_script_sig = Some(push_only_script(redeem));
    }
    if let Some(ws) = p2wsh_script {
      let last = psbt.inputs.len() - 1;
      psbt.inputs[last].witness_utxo = Some(prevouts[last].clone());
      psbt.inputs[last].final_script_witness = Some(Witness::from_slice(&[ws.as_bytes()]));
    }

    verify_psbt(&address, "foo", &psbt)
  };

  // 5 * 15_920 + 5 * 20 * 4 = 80_000 (with P2TR challenge: +0 => 80_000, allowed).
  let p2sh_400 = unexecuted_sigops_script(5, false, 0);
  let at_limit_p2sh = vec![
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_400,
  ];
  assert!(matches!(
    verify_pof_scripts(TAPROOT_ADDRESS, WIF_PRIVATE_KEY, &at_limit_p2sh, None),
    Verification::Inconclusive
  ));

  // Same P2SH inputs with a P2WPKH challenge (+1 witness sigop => 80_001, rejected).
  assert!(matches!(
    verify_pof_scripts(SEGWIT_ADDRESS, WIF_PRIVATE_KEY, &at_limit_p2sh, None),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // Accurate OP_16 OP_CHECKMULTISIG counts exactly 16 (not 20 and not 1):
  // 5 * 15_920 + (16 + 4 * 20 + 4) * 4 = 80_000 (allowed with P2TR, rejected with P2WPKH +1).
  let p2sh_accurate = unexecuted_sigops_script(4, true, 4);
  let accurate_inputs = vec![
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_accurate,
  ];
  assert!(matches!(
    verify_pof_scripts(TAPROOT_ADDRESS, WIF_PRIVATE_KEY, &accurate_inputs, None),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_pof_scripts(SEGWIT_ADDRESS, WIF_PRIVATE_KEY, &accurate_inputs, None),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // Witness v0 P2WSH sigops have weight 1 (not 4):
  // 5 * 15_920 + 20 * 20 * 1 + 0 (P2TR) = 80_000, allowed.
  let five_p2sh = vec![
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max.clone(),
    p2sh_max,
  ];
  let p2wsh_400 = unexecuted_sigops_script(20, false, 0);
  assert!(matches!(
    verify_pof_scripts(
      TAPROOT_ADDRESS,
      WIF_PRIVATE_KEY,
      &five_p2sh,
      Some(&p2wsh_400)
    ),
    Verification::Inconclusive
  ));

  // Adding 1 OP_CHECKSIG to the P2WSH input pushes cost to 80_001, rejected.
  let p2wsh_401 = unexecuted_sigops_script(20, false, 1);
  assert!(matches!(
    verify_pof_scripts(
      TAPROOT_ADDRESS,
      WIF_PRIVATE_KEY,
      &five_p2sh,
      Some(&p2wsh_401)
    ),
    Verification::Invalid(Error::ToSignInvalid)
  ));
}

#[test]
fn validate_weight_enforces_exact_block_weight_boundary() {
  let (_, base_tx) = full_p2wpkh_to_sign();
  let extra_wu = (bitcoin::Weight::MAX_BLOCK - base_tx.weight()).to_wu() as usize;

  let mut exact = base_tx.clone();
  exact.input[0].witness.push(vec![0; extra_wu - 5]);
  assert_eq!(exact.weight(), bitcoin::Weight::MAX_BLOCK);
  assert!(validate_weight(&exact).is_ok());

  let mut over = base_tx;
  over.input[0].witness.push(vec![0; extra_wu - 4]);
  assert_eq!(
    over.weight(),
    bitcoin::Weight::MAX_BLOCK + bitcoin::Weight::from_wu(1)
  );
  assert!(matches!(validate_weight(&over), Err(Error::ToSignInvalid)));
}

#[test]
fn pof_sighash_effort_budget_bounds_bare_interpreter_dos_and_allows_p2pkh() {
  let secp = Secp256k1::new();
  let key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let pubkey = key.public_key(&secp);

  // SEC-1: Multi-input Bare script with a chain of CHECKSIG opcodes exceeding
  // the interpreter budget returns Inconclusive on both typed and encoded
  // verifiers without running expensive legacy sighash verification.
  let mut bare_builder = ScriptBuf::builder();
  for _ in 0..MAX_INTERPRETER_SIGOPS {
    bare_builder = bare_builder
      .push_key(&pubkey)
      .push_opcode(opcodes::all::OP_CHECKSIGVERIFY);
  }
  let bare_script = bare_builder
    .push_key(&pubkey)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();

  let address = addr(SEGWIT_ADDRESS);
  let to_spend = create_to_spend(&address, "sec1");
  let prev_tx = Transaction {
    version: Version(2),
    lock_time: LockTime::ZERO,
    input: vec![TxIn::default()],
    output: (0..256)
      .map(|_| TxOut {
        value: Amount::from_sat(1000),
        script_pubkey: bare_script.clone(),
      })
      .collect(),
  };
  let prev_txid = prev_tx.compute_txid();
  let mut inputs = vec![TxIn {
    previous_output: OutPoint {
      txid: to_spend.compute_txid(),
      vout: 0,
    },
    script_sig: ScriptBuf::new(),
    sequence: Sequence::ZERO,
    witness: Witness::new(),
  }];
  for vout in 0..256u32 {
    inputs.push(TxIn {
      previous_output: OutPoint {
        txid: prev_txid,
        vout,
      },
      script_sig: ScriptBuf::new(),
      sequence: Sequence::ZERO,
      witness: Witness::new(),
    });
  }
  let unsigned = Transaction {
    version: Version(0),
    lock_time: LockTime::ZERO,
    input: inputs,
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: op_return(),
    }],
  };
  let mut psbt = Psbt::from_unsigned_tx(unsigned).unwrap();
  psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
  let challenge_witness =
    create_message_signature_p2wpkh(&secp, &psbt, &key, &to_spend.output[0], 0).unwrap();
  psbt.inputs[0].final_script_witness = Some(challenge_witness);
  psbt.inputs[1].non_witness_utxo = Some(prev_tx);
  for input in psbt.inputs.iter_mut().skip(1) {
    input.final_script_sig = Some(ScriptBuf::from_bytes(vec![0; 64]));
  }

  let encoded = Proof::ProofOfFunds(psbt.clone()).to_string();
  assert!(matches!(
    verify_psbt(&address, "sec1", &psbt),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_pof(&address, "sec1", &encoded),
    Verification::Inconclusive
  ));

  // Error precedence: an invalid challenge signature on input 0 must still
  // return Invalid even when later non-template inputs exceed the interpreter
  // budget.
  let mut bad_challenge = psbt.clone();
  let corrupted = bad_challenge.inputs[0]
    .final_script_witness
    .clone()
    .unwrap();
  let mut bad_sig = corrupted[0].to_vec();
  bad_sig[10] ^= 0x01;
  let pub_bytes = corrupted[1].to_vec();
  bad_challenge.inputs[0].final_script_witness = Some(Witness::from_slice(&[bad_sig, pub_bytes]));
  let bad_encoded = Proof::ProofOfFunds(bad_challenge.clone()).to_string();
  assert!(verify_psbt(&address, "sec1", &bad_challenge).is_invalid());
  assert!(verify_pof(&address, "sec1", &bad_encoded).is_invalid());

  // Control: a 100-input P2PKH template PoF stays well within the legacy
  // sighash budget and verifies as Valid.
  let p2pkh_spk = ScriptBuf::new_p2pkh(&pubkey.pubkey_hash());
  let p2pkh_prev = Transaction {
    version: Version(2),
    lock_time: LockTime::ZERO,
    input: vec![TxIn::default()],
    output: (0..100)
      .map(|_| TxOut {
        value: Amount::from_sat(1000),
        script_pubkey: p2pkh_spk.clone(),
      })
      .collect(),
  };
  let p2pkh_txid = p2pkh_prev.compute_txid();
  let proof_inputs: Vec<ProofInput> = (0..100u32)
    .map(|vout| ProofInput {
      outpoint: OutPoint {
        txid: p2pkh_txid,
        vout,
      },
      prevout: p2pkh_prev.output[vout as usize].clone(),
      prev_tx: Some(p2pkh_prev.clone()),
      private_keys: vec![key],
      witness_script: None,
    })
    .collect();
  let valid_pof = sign_pof(&address, "sec1-ok", &[key], None, &proof_inputs).unwrap();
  assert!(valid_pof
    .verify(&address, "sec1-ok")
    .is_valid_unconstrained());
}

#[test]
fn psbt_map_pair_cap_bounds_memory_and_rejects_truncated_psbts() {
  // SEC-2: build a structurally valid raw PSBT with MAX_PSBT_MAP_PAIRS + 1
  // tiny unknown global entries (5 bytes each) — rejected as Inconclusive
  // without calling Psbt::deserialize.
  let (_, base_psbt) = pof_with_p2wpkh_challenge(&[pof_p2tr_proof_input()]);
  let unsigned_bytes = bitcoin::consensus::serialize(&base_psbt.unsigned_tx);

  let mut raw = b"psbt\xff".to_vec();
  // Global unsigned tx (pair #1).
  raw.push(1);
  raw.push(0x00);
  bitcoin::consensus::encode::VarInt(unsigned_bytes.len() as u64)
    .consensus_encode(&mut raw)
    .unwrap();
  raw.extend_from_slice(&unsigned_bytes);
  // Add MAX_PSBT_MAP_PAIRS tiny unknown pairs so total pairs = MAX_PSBT_MAP_PAIRS + 1.
  for i in 0..MAX_PSBT_MAP_PAIRS {
    let id = (i as u16).to_le_bytes();
    raw.push(3); // key_len
    raw.push(0x55); // unknown key type
    raw.extend_from_slice(&id);
    raw.push(0); // value_len = 0
  }
  raw.push(0); // end global map
  raw.push(0); // input 0 map
  raw.push(0); // input 1 map
  raw.push(0); // output 0 map

  let address = addr(SEGWIT_ADDRESS);
  let encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&raw)
  );
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &encoded),
    Verification::Inconclusive
  ));
  assert!(matches!(
    Proof::from_base64(&encoded),
    Err(Error::ResourceLimit)
  ));

  // Over-pair PSBT with trailing bytes must return Invalid(TrailingBytes),
  // never Inconclusive.
  let mut with_trailing = raw.clone();
  with_trailing.push(0x00);
  let trailing_encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&with_trailing)
  );
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &trailing_encoded),
    Verification::Invalid(Error::TrailingBytes)
  ));

  // SPEC-1 + SEC-2: truncating the last map separator makes the PSBT
  // malformed, which must return Invalid rather than Inconclusive.
  raw.pop();
  let truncated = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&raw)
  );
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &truncated),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // Exact MAX_PSBT_MAP_PAIRS boundary is still decoded and verified (here
  // failing UTXO resolution as Invalid rather than returning Inconclusive).
  let mut exact_raw = b"psbt\xff".to_vec();
  exact_raw.push(1);
  exact_raw.push(0x00);
  bitcoin::consensus::encode::VarInt(unsigned_bytes.len() as u64)
    .consensus_encode(&mut exact_raw)
    .unwrap();
  exact_raw.extend_from_slice(&unsigned_bytes);
  for i in 0..(MAX_PSBT_MAP_PAIRS - 1) {
    let id = (i as u16).to_le_bytes();
    exact_raw.push(3);
    exact_raw.push(0x55);
    exact_raw.extend_from_slice(&id);
    exact_raw.push(0);
  }
  exact_raw.push(0);
  exact_raw.push(0);
  exact_raw.push(0);
  exact_raw.push(0);
  let exact_encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&exact_raw)
  );
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &exact_encoded),
    Verification::Invalid(Error::ToSignInvalid)
  ));
}

#[test]
fn psbt_preflight_rejects_trailing_bytes_inside_input_values_and_single_input_over_limit() {
  let address = addr(SEGWIT_ADDRESS);
  let (_, base_psbt) = pof_with_p2wpkh_challenge(&[pof_p2tr_proof_input()]);
  let unsigned_bytes = bitcoin::consensus::serialize(&base_psbt.unsigned_tx);
  let valid_witness_bytes = bitcoin::consensus::serialize(&Witness::from_slice(&[b"x"]));
  let valid_tx_bytes = bitcoin::consensus::serialize(&Transaction {
    version: Version(2),
    lock_time: LockTime::ZERO,
    input: vec![TxIn::default()],
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new(),
    }],
  });

  // Trailing byte inside PSBT_IN_FINAL_SCRIPTWITNESS or PSBT_IN_NON_WITNESS_UTXO
  // must return Invalid(ToSignInvalid) even when the PSBT also exceeds
  // MAX_PSBT_MAP_PAIRS.
  for (key_type, mut value_bytes) in [(0x08u8, valid_witness_bytes), (0x00u8, valid_tx_bytes)] {
    value_bytes.push(0xff); // trailing garbage inside input map value
    let mut raw = b"psbt\xff".to_vec();
    raw.push(1);
    raw.push(0x00);
    bitcoin::consensus::encode::VarInt(unsigned_bytes.len() as u64)
      .consensus_encode(&mut raw)
      .unwrap();
    raw.extend_from_slice(&unsigned_bytes);
    for i in 0..MAX_PSBT_MAP_PAIRS {
      let id = (i as u16).to_le_bytes();
      raw.push(3);
      raw.push(0x55);
      raw.extend_from_slice(&id);
      raw.push(0);
    }
    raw.push(0); // end global
    raw.push(1);
    raw.push(key_type);
    bitcoin::consensus::encode::VarInt(value_bytes.len() as u64)
      .consensus_encode(&mut raw)
      .unwrap();
    raw.extend_from_slice(&value_bytes);
    raw.push(0); // end input 0
    raw.push(0); // end input 1
    raw.push(0); // end output 0

    let encoded = format!(
      "{POF_SIGNATURE_PREFIX}{}",
      general_purpose::STANDARD.encode(&raw)
    );
    assert!(matches!(
      verify_pof(&address, POF_P2TR_MESSAGE, &encoded),
      Verification::Invalid(Error::ToSignInvalid)
    ));
  }

  // Duplicate PSBT_IN_FINAL_SCRIPTWITNESS (0x08) or PSBT_IN_NON_WITNESS_UTXO (0x00)
  // within one input map is malformed (BIP-174 DuplicateKey) and must return
  // Invalid(ToSignInvalid) even when the summed witness items exceed
  // MAX_PSBT_WITNESS_ITEMS.
  let half_plus_one = witness_with_empty_items(MAX_PSBT_WITNESS_ITEMS / 2 + 1, &[]);
  let dup_witness_bytes = bitcoin::consensus::serialize(&half_plus_one);
  let dup_tx_bytes = bitcoin::consensus::serialize(&Transaction {
    version: Version(2),
    lock_time: LockTime::ZERO,
    input: vec![TxIn {
      witness: half_plus_one,
      ..TxIn::default()
    }],
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: ScriptBuf::new(),
    }],
  });
  for (key_type, value_bytes) in [(0x08u8, dup_witness_bytes), (0x00u8, dup_tx_bytes)] {
    let mut raw = b"psbt\xff".to_vec();
    raw.push(1);
    raw.push(0x00);
    bitcoin::consensus::encode::VarInt(unsigned_bytes.len() as u64)
      .consensus_encode(&mut raw)
      .unwrap();
    raw.extend_from_slice(&unsigned_bytes);
    raw.push(0); // end global
    for _ in 0..2 {
      raw.push(1);
      raw.push(key_type);
      bitcoin::consensus::encode::VarInt(value_bytes.len() as u64)
        .consensus_encode(&mut raw)
        .unwrap();
      raw.extend_from_slice(&value_bytes);
    }
    raw.push(0); // end input 0
    raw.push(0); // end input 1
    raw.push(0); // end output 0

    assert!(preflight::psbt_scan(&raw).is_none());
    let encoded = format!(
      "{POF_SIGNATURE_PREFIX}{}",
      general_purpose::STANDARD.encode(&raw)
    );
    assert!(matches!(
      verify_pof(&address, POF_P2TR_MESSAGE, &encoded),
      Verification::Invalid(Error::ToSignInvalid)
    ));
  }

  // A 1-input PoF PSBT exceeding MAX_PSBT_WITNESS_ITEMS must be rejected as
  // Invalid(ToSignInvalid) on both typed and encoded paths (inputs < 2 precedes
  // local resource limits).
  let mut single_in = create_bip322_psbt(&address, "one-in", None).unwrap();
  single_in.inputs[0].final_script_witness =
    Some(witness_with_empty_items(MAX_PSBT_WITNESS_ITEMS + 1, &[]));
  let single_in_encoded = Proof::ProofOfFunds(single_in.clone()).to_string();
  assert!(matches!(
    verify_psbt(&address, "one-in", &single_in),
    Verification::Invalid(Error::ToSignInvalid)
  ));
  assert!(matches!(
    verify_pof(&address, "one-in", &single_in_encoded),
    Verification::Invalid(Error::ToSignInvalid)
  ));
}

#[test]
fn pof_interpreter_sighash_budget_also_bounds_non_template_p2wsh() {
  let secp = Secp256k1::new();
  let key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();
  let pubkey = key.public_key(&secp);
  let address = addr(SEGWIT_ADDRESS);

  // Non-template P2WSH script with 100 CHECKSIG opcodes repeated across 256
  // inputs: base_size >= 10_500 B -> 256 * 100 * 10_500 > MAX_INTERPRETER_SIGHASH_BYTES.
  let mut ws_builder = ScriptBuf::builder();
  for _ in 0..99 {
    ws_builder = ws_builder
      .push_key(&pubkey)
      .push_opcode(opcodes::all::OP_CHECKSIGVERIFY);
  }
  let witness_script = ws_builder
    .push_key(&pubkey)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .into_script();
  let p2wsh_spk = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());

  let to_spend = create_to_spend(&address, "sec1-p2wsh");
  let mut inputs = vec![TxIn {
    previous_output: OutPoint {
      txid: to_spend.compute_txid(),
      vout: 0,
    },
    script_sig: ScriptBuf::new(),
    sequence: Sequence::ZERO,
    witness: Witness::new(),
  }];
  let dummy_txid: bitcoin::Txid =
    "3333333333333333333333333333333333333333333333333333333333333333"
      .parse()
      .unwrap();
  for vout in 0..256u32 {
    inputs.push(TxIn {
      previous_output: OutPoint {
        txid: dummy_txid,
        vout,
      },
      script_sig: ScriptBuf::new(),
      sequence: Sequence::ZERO,
      witness: Witness::new(),
    });
  }
  let unsigned = Transaction {
    version: Version(0),
    lock_time: LockTime::ZERO,
    input: inputs,
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: op_return(),
    }],
  };
  let mut psbt = Psbt::from_unsigned_tx(unsigned).unwrap();
  psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
  let challenge_witness =
    create_message_signature_p2wpkh(&secp, &psbt, &key, &to_spend.output[0], 0).unwrap();
  psbt.inputs[0].final_script_witness = Some(challenge_witness);
  for input in psbt.inputs.iter_mut().skip(1) {
    input.witness_utxo = Some(TxOut {
      value: Amount::from_sat(1000),
      script_pubkey: p2wsh_spk.clone(),
    });
    input.final_script_witness = Some(Witness::from_slice(&[witness_script.as_bytes()]));
  }

  let encoded = Proof::ProofOfFunds(psbt.clone()).to_string();
  assert!(matches!(
    verify_psbt(&address, "sec1-p2wsh", &psbt),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_pof(&address, "sec1-p2wsh", &encoded),
    Verification::Inconclusive
  ));
}

#[test]
fn tapscript_interpreter_is_bounded_by_sigop_count_and_script_size() {
  let secp = Secp256k1::new();
  let key = pk(WIF_PRIVATE_KEY);
  let keypair = Keypair::from_secret_key(&secp, &key.inner);
  let (xonly, _) = XOnlyPublicKey::from_keypair(&keypair);

  // Positive control: a small 2-sigop multi_a tapscript (within
  // MAX_INTERPRETER_SIGOPS and MAX_INTERPRETER_SCRIPT_SIZE) with bogus
  // signatures actually runs miniscript::Interpreter and returns Invalid.
  let small_multi_a = ScriptBuf::builder()
    .push_x_only_key(&xonly)
    .push_opcode(opcodes::all::OP_CHECKSIG)
    .push_x_only_key(&xonly)
    .push_opcode(opcodes::all::OP_CHECKSIGADD)
    .push_int(2)
    .push_opcode(opcodes::all::OP_NUMEQUAL)
    .into_script();
  let (small_addr, mut small_tx, _, small_cb) =
    p2tr_script_path_spend(&small_multi_a, &key, TapSighashType::Default);
  let small_witness = Witness::from_slice(&[
    vec![0u8; 64],
    vec![0u8; 64],
    small_multi_a.as_bytes().to_vec(),
    small_cb,
  ]);
  small_tx.input[0].witness = small_witness.clone();
  assert!(verify_witness(&small_addr, "foo", &small_witness).is_invalid());
  assert!(verify_transaction(&small_addr, "foo", &small_tx).is_invalid());

  // 1-input P2TR multi_a tapscript exceeding MAX_INTERPRETER_SIGOPS (65
  // sigops, tiny 60-byte base_size) returns Inconclusive without verifying
  // signatures — even when supplied with invalid/empty signatures that
  // miniscript would otherwise reject as Invalid.
  let mut multi_a = ScriptBuf::builder()
    .push_x_only_key(&xonly)
    .push_opcode(opcodes::all::OP_CHECKSIG);
  for _ in 1..=MAX_INTERPRETER_SIGOPS {
    multi_a = multi_a
      .push_x_only_key(&xonly)
      .push_opcode(opcodes::all::OP_CHECKSIGADD);
  }
  let multi_a_script = multi_a
    .push_int((MAX_INTERPRETER_SIGOPS + 1) as i64)
    .push_opcode(opcodes::all::OP_NUMEQUAL)
    .into_script();
  let (multi_addr, mut multi_tx, _, multi_cb) =
    p2tr_script_path_spend(&multi_a_script, &key, TapSighashType::Default);
  let mut multi_witness = Witness::new();
  for _ in 0..=MAX_INTERPRETER_SIGOPS {
    multi_witness.push(vec![0u8; 64]); // bogus sigs would fail if interpreter ran
  }
  multi_witness.push(multi_a_script.as_bytes());
  multi_witness.push(&multi_cb);
  multi_tx.input[0].witness = multi_witness.clone();

  assert!(verify_witness(&multi_addr, "foo", &multi_witness).is_inconclusive());
  assert!(verify_simple(
    &multi_addr,
    "foo",
    &Proof::Simple(multi_witness.clone()).to_string()
  )
  .is_inconclusive());
  assert!(verify_transaction(&multi_addr, "foo", &multi_tx).is_inconclusive());
  assert!(verify_full(&multi_addr, "foo", &Proof::Full(multi_tx).to_string()).is_inconclusive());

  // Same 65-sigop multi_a tapscript WITH annex and SIGHASH_NONE signatures:
  // annexed non-template path also respects InterpreterBudget and returns
  // Inconclusive rather than running verify_taproot_annex_required_rules.
  let mut annexed_multi_witness = Witness::new();
  let mut none_sig = vec![1u8; 65];
  none_sig[64] = TapSighashType::None as u8;
  for _ in 0..=MAX_INTERPRETER_SIGOPS {
    annexed_multi_witness.push(&none_sig);
  }
  annexed_multi_witness.push(multi_a_script.as_bytes());
  annexed_multi_witness.push(&multi_cb);
  annexed_multi_witness.push([0x50u8]);
  assert!(verify_witness(&multi_addr, "foo", &annexed_multi_witness).is_inconclusive());

  // Uncommitted control block on the exact same 65-sigop tapscript must fail
  // Taproot commitment as Invalid(ScriptNotSatisfied), NEVER Inconclusive.
  let other_p2tr = addr(TAPROOT_ADDRESS);
  assert!(matches!(
    verify_witness(&other_p2tr, "foo", &multi_witness),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));
  assert!(matches!(
    verify_simple(
      &other_p2tr,
      "foo",
      &Proof::Simple(multi_witness).to_string()
    ),
    Verification::Invalid(Error::ScriptNotSatisfied)
  ));

  // Large miniscript-parseable tapscript at exact MAX_INTERPRETER_SCRIPT_SIZE
  // (10_000 bytes) vs MAX_INTERPRETER_SCRIPT_SIZE + 1 (10_001 bytes).
  // Using a real miniscript (`and_v(v:pk(xonly), and_v(<balanced v:sha256/v:older tree>, older(1)))`,
  // 1 sigop) ensures bypassing the size guard actually parses and rejects the
  // SIGHASH_NONE signature as Invalid.
  let build_miniscript_tapscript = |target_len: usize| -> ScriptBuf {
    let sha_leaf = format!("v:sha256({})", "00".repeat(32));
    // v:pk(xonly) = 34 B; 255 * v:sha256 = 9945 B; trailing older(1) = 2 B => 9981 B.
    // v:older(17) = 4 B, v:older(128) = 5 B, v:older(32768) = 6 B; and_v adds 0 B.
    let mut v_leaves = Vec::with_capacity(259);
    match target_len {
      10_000 => {
        // + 6 + 5 + 4 + 4 = +19 B => 10_000 B
        v_leaves.extend(
          [
            "v:older(32768)",
            "v:older(128)",
            "v:older(17)",
            "v:older(17)",
          ]
          .map(String::from),
        );
      }
      10_001 => {
        // + 6 + 5 + 5 + 4 = +20 B => 10_001 B
        v_leaves.extend(
          [
            "v:older(32768)",
            "v:older(128)",
            "v:older(128)",
            "v:older(17)",
          ]
          .map(String::from),
        );
      }
      _ => unreachable!("unsupported target length {target_len}"),
    }
    v_leaves.extend(std::iter::repeat(sha_leaf).take(255));

    fn fold_and_v(leaves: &[String]) -> String {
      if leaves.len() == 1 {
        return leaves[0].clone();
      }
      let mid = leaves.len() / 2;
      format!(
        "and_v({},{})",
        fold_and_v(&leaves[..mid]),
        fold_and_v(&leaves[mid..])
      )
    }

    let expr = format!(
      "and_v(v:pk({xonly}),and_v({},older(1)))",
      fold_and_v(&v_leaves)
    );
    let ms: miniscript::Miniscript<XOnlyPublicKey, miniscript::Tap> = expr.parse().unwrap();
    let script = ms.encode();
    assert_eq!(script.len(), target_len);
    script
  };

  // Use a 65-byte SIGHASH_NONE signature so BOTH `verify_with_interpreter`
  // (bad sig / bad sighash) and `verify_taproot_annex_required_rules`
  // (`iter_assume_sigs()` -> `check_required_signature`) reject at 10_000 B.
  let mut bad_sighash_sig = vec![1u8; 65];
  bad_sighash_sig[64] = TapSighashType::None as u8;

  for (target_len, expect_invalid) in [
    (MAX_INTERPRETER_SCRIPT_SIZE, true),
    (MAX_INTERPRETER_SCRIPT_SIZE + 1, false),
  ] {
    let script = build_miniscript_tapscript(target_len);
    let (script_addr, mut script_tx, _, script_cb) =
      p2tr_script_path_spend(&script, &key, TapSighashType::Default);

    // Witness stack bottom-to-top: 255 dummy 32-byte preimages, then `sig` on top for `v:pk`.
    let mut witness = Witness::new();
    for _ in 0..255 {
      witness.push([0u8; 32]);
    }
    witness.push(&bad_sighash_sig);
    witness.push(script.as_bytes());
    witness.push(&script_cb);
    script_tx.input[0].witness = witness.clone();

    if expect_invalid {
      assert!(
        verify_witness(&script_addr, "foo", &witness).is_invalid(),
        "exact {target_len}B tapscript must run interpreter and return Invalid"
      );
      assert!(verify_transaction(&script_addr, "foo", &script_tx).is_invalid());
    } else {
      assert!(
        verify_witness(&script_addr, "foo", &witness).is_inconclusive(),
        "{target_len}B tapscript must skip interpreter and return Inconclusive"
      );
      assert!(verify_transaction(&script_addr, "foo", &script_tx).is_inconclusive());
    }

    // With annex present (routes through verify_taproot_annex_required_rules).
    witness.push([0x50u8]);
    script_tx.input[0].witness = witness.clone();
    if expect_invalid {
      assert!(
        matches!(
          verify_witness(&script_addr, "foo", &witness),
          Verification::Invalid(Error::SigHashTypeUnsupported { .. })
        ),
        "exact {target_len}B annexed tapscript must run required-rule check"
      );
      assert!(matches!(
        verify_transaction(&script_addr, "foo", &script_tx),
        Verification::Invalid(Error::SigHashTypeUnsupported { .. })
      ));
    } else {
      assert!(
        verify_witness(&script_addr, "foo", &witness).is_inconclusive(),
        "{target_len}B annexed tapscript must skip interpreter and return Inconclusive"
      );
      assert!(verify_transaction(&script_addr, "foo", &script_tx).is_inconclusive());
    }
  }
}

#[test]
fn base64_length_matches_padded_encoding() {
  for (bytes, expected) in [
    (0, 0),
    (1, 4),
    (2, 4),
    (3, 4),
    (4, 8),
    (65, 88),
    (MAX_ENCODING_SIZE, MAX_ENCODED_SIZE),
    (MAX_POF_DECODED_SIZE, MAX_POF_ENCODED_SIZE),
  ] {
    assert_eq!(base64_length(bytes), expected);
  }
}

#[test]
fn interpreter_budget_enforces_exact_sigop_and_sighash_byte_boundaries() {
  use crate::verify::InterpreterBudget;

  // Disabled interpreter has zero budget.
  let mut disabled = InterpreterBudget::new(false);
  assert!(!disabled.try_consume(1, 1));

  // Exact MAX_INTERPRETER_SIGOPS (64) succeeds; +1 fails.
  let mut exact_sigops = InterpreterBudget::new(true);
  assert!(exact_sigops.try_consume(MAX_INTERPRETER_SIGOPS, 1));
  assert!(!exact_sigops.try_consume(1, 1));
  assert!(!InterpreterBudget::new(true).try_consume(MAX_INTERPRETER_SIGOPS + 1, 1));

  // Exact MAX_INTERPRETER_SIGHASH_BYTES (32 MiB) succeeds; +1 fails.
  let mut exact_bytes = InterpreterBudget::new(true);
  assert!(exact_bytes.try_consume(1, MAX_INTERPRETER_SIGHASH_BYTES));
  assert!(!exact_bytes.try_consume(1, 1));
  assert!(!InterpreterBudget::new(true).try_consume(1, MAX_INTERPRETER_SIGHASH_BYTES + 1));

  // Cumulative sigop depletion across multiple inputs.
  let mut multi_sigops = InterpreterBudget::new(true);
  assert!(multi_sigops.try_consume(40, 1));
  assert!(!multi_sigops.try_consume(25, 1));
  assert!(multi_sigops.try_consume(24, 1));
  assert!(!multi_sigops.try_consume(1, 1));

  // Cumulative sighash-byte depletion across multiple inputs (also pins
  // MAX_INTERPRETER_SIGHASH_BYTES = 32 MiB against smaller values).
  let mut multi_bytes = InterpreterBudget::new(true);
  assert!(multi_bytes.try_consume(1, 20 * 1024 * 1024));
  assert!(!multi_bytes.try_consume(1, 12 * 1024 * 1024 + 1));
  assert!(multi_bytes.try_consume(1, 12 * 1024 * 1024));
  assert!(!multi_bytes.try_consume(1, 1));

  // Overflow in sigops * base_size is rejected without panicking.
  assert!(!InterpreterBudget::new(true).try_consume(usize::MAX, 2));
}

#[test]
fn legacy_template_sighash_budget_bounds_p2pkh_and_p2sh_multisig_only() {
  let secp = Secp256k1::new();
  let key = pk(WIF_PRIVATE_KEY);
  let pubkey = key.public_key(&secp);
  let address = addr(SEGWIT_ADDRESS);
  let to_spend = create_to_spend(&address, "legacy-budget");

  // Helper building a 513-input PoF (1 P2WPKH challenge with a deliberately
  // corrupted signature + 512 identical proof inputs) whose extracted
  // `to_sign.base_size()` equals `target_base_size` exactly.
  // Because 512 * 524_288 == 268_435_456 == MAX_LEGACY_SIGHASH_BYTES and
  // 524_289 * 4 < Weight::MAX_BLOCK, we can test the exact boundary end-to-end.
  let build_512_input_pof =
    |proof_spk: ScriptBuf, tail_push: Option<&[u8]>, target_base_size: usize| -> Psbt {
      const COUNT: usize = 512;
      let prev_tx = Transaction {
        version: Version(2),
        lock_time: LockTime::ZERO,
        input: vec![TxIn::default()],
        output: (0..COUNT)
          .map(|_| TxOut {
            value: Amount::from_sat(1000),
            script_pubkey: proof_spk.clone(),
          })
          .collect(),
      };
      let prev_txid = prev_tx.compute_txid();
      let mut inputs = vec![TxIn {
        previous_output: OutPoint {
          txid: to_spend.compute_txid(),
          vout: 0,
        },
        script_sig: ScriptBuf::new(),
        sequence: Sequence::ZERO,
        witness: Witness::new(),
      }];
      for vout in 0..COUNT as u32 {
        inputs.push(TxIn {
          previous_output: OutPoint {
            txid: prev_txid,
            vout,
          },
          script_sig: ScriptBuf::new(),
          sequence: Sequence::ZERO,
          witness: Witness::new(),
        });
      }
      let unsigned = Transaction {
        version: Version(0),
        lock_time: LockTime::ZERO,
        input: inputs,
        output: vec![TxOut {
          value: Amount::ZERO,
          script_pubkey: op_return(),
        }],
      };
      let mut psbt = Psbt::from_unsigned_tx(unsigned).unwrap();
      psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
      // Corrupted P2WPKH challenge signature -> returns Invalid whenever the
      // legacy template budget does NOT short-circuit to Inconclusive.
      psbt.inputs[0].final_script_witness =
        Some(Witness::from_slice(&[vec![0x30, 0x06], pubkey.to_bytes()]));
      psbt.inputs[1].non_witness_utxo = Some(prev_tx);

      // Build a valid minimal push-only scriptSig of exact byte length `target_script_len`
      // (using <= 520-byte chunks so stack item count and element size stay valid for P2SH)
      // ending with the optional `tail_push` (redeem script).
      let make_script_sig = |target_script_len: usize| -> ScriptBuf {
        let tail_script = tail_push.map_or_else(ScriptBuf::new, |tail| {
          ScriptBuf::builder()
            .push_slice(push_bytes(tail))
            .into_script()
        });
        let mut rem = target_script_len - tail_script.len();
        let mut builder = ScriptBuf::builder();
        while rem >= 483 {
          // OP_PUSHDATA2 (3 B header) + 480 B payload = 483 B.
          builder = builder.push_slice(push_bytes(&[0x22; 480]));
          rem -= 483;
        }
        if rem >= 78 {
          // OP_PUSHDATA1 (2 B header) + (rem - 2) B payload = rem B (76..=255 B payload is minimal).
          let payload = (rem - 2).min(255);
          builder = builder.push_slice(push_bytes(&vec![0x22; payload]));
          rem -= payload + 2;
        }
        if rem >= 3 {
          // OP_PUSHBYTES_N (1 B header) + (rem - 1) B payload = rem B (2..=75 B payload is minimal).
          let payload = (rem - 1).min(75);
          builder = builder.push_slice(push_bytes(&vec![0x22; payload]));
          rem -= payload + 1;
        }
        let mut bytes = builder.into_bytes();
        bytes.extend(std::iter::repeat(opcodes::all::OP_PUSHNUM_1.to_u8()).take(rem));
        bytes.extend_from_slice(tail_script.as_bytes());
        assert_eq!(bytes.len(), target_script_len);
        ScriptBuf::from_bytes(bytes)
      };

      let per_input = make_script_sig(970);
      for input in psbt.inputs.iter_mut().skip(1) {
        input.final_script_sig = Some(per_input.clone());
      }
      let current_base = extract_tx_from_ref(&psbt).base_size();
      let deficit = target_base_size - current_base;
      // Both 970 and 970 + deficit (< 65_536) use a 3-byte CompactSize script_sig length,
      // so growing the last input's scriptSig by `deficit` increases base_size by `deficit`.
      psbt.inputs[COUNT].final_script_sig = Some(make_script_sig(per_input.len() + deficit));

      let extracted = extract_tx_from_ref(&psbt);
      assert_eq!(extracted.base_size(), target_base_size);
      assert!(extracted.weight() <= bitcoin::Weight::MAX_BLOCK);
      psbt
    };

  let exact_base = MAX_LEGACY_SIGHASH_BYTES / 512; // 524_288
  assert_eq!(exact_base * 512, MAX_LEGACY_SIGHASH_BYTES);

  // 1) P2PKH: exact MAX_LEGACY_SIGHASH_BYTES is NOT over budget (corrupted challenge -> Invalid);
  //    +1 byte base_size exceeds budget -> Inconclusive.
  let p2pkh_spk = ScriptBuf::new_p2pkh(&pubkey.pubkey_hash());
  let p2pkh_exact = build_512_input_pof(p2pkh_spk.clone(), None, exact_base);
  assert!(verify_psbt(&address, "legacy-budget", &p2pkh_exact).is_invalid());
  let p2pkh_over = build_512_input_pof(p2pkh_spk, None, exact_base + 1);
  assert!(verify_psbt(&address, "legacy-budget", &p2pkh_over).is_inconclusive());

  // 2) P2SH 1-of-1 multisig: over budget -> Inconclusive.
  let multisig_redeem = ScriptBuf::builder()
    .push_int(1)
    .push_key(&pubkey)
    .push_int(1)
    .push_opcode(opcodes::all::OP_CHECKMULTISIG)
    .into_script();
  let p2sh_multisig_spk = ScriptBuf::new_p2sh(&multisig_redeem.script_hash());
  let p2sh_multisig_over = build_512_input_pof(
    p2sh_multisig_spk,
    Some(multisig_redeem.as_bytes()),
    exact_base + 1,
  );
  assert!(verify_psbt(&address, "legacy-budget", &p2sh_multisig_over).is_inconclusive());

  // 3) Non-multisig P2SH: contributes 0 to legacy_template_sighashes, so the same
  //    base_size does NOT short-circuit to Inconclusive (corrupted challenge -> Invalid).
  let non_multisig_redeem = inexpressible_script();
  let p2sh_other_spk = ScriptBuf::new_p2sh(&non_multisig_redeem.script_hash());
  let p2sh_other = build_512_input_pof(
    p2sh_other_spk,
    Some(non_multisig_redeem.as_bytes()),
    exact_base + 1,
  );
  assert!(verify_psbt(&address, "legacy-budget", &p2sh_other).is_invalid());
}

#[test]
fn spec1_over_limit_witness_never_bypasses_basic_or_structural_validation() {
  // P2a: P2SH-P2WPKH Full proof with 1006 witness items -> Invalid on typed & encoded.
  let p2sh_addr = addr(NESTED_SEGWIT_ADDRESS);
  let p2sh_key = pk(NESTED_SEGWIT_WIF_PRIVATE_KEY);
  let mut p2sh_tx =
    Transaction::try_from(sign_full(&p2sh_addr, "p2a", &[p2sh_key], None).unwrap()).unwrap();
  let mut extra_witness = witness_with_empty_items(MAX_WITNESS_ITEMS + 1, &[]);
  for item in p2sh_tx.input[0].witness.iter() {
    extra_witness.push(item);
  }
  p2sh_tx.input[0].witness = extra_witness;
  let p2sh_full = Proof::Full(p2sh_tx.clone()).to_string();
  assert!(matches!(
    verify_transaction(&p2sh_addr, "p2a", &p2sh_tx),
    Verification::Invalid(Error::InvalidWitness)
  ));
  assert!(matches!(
    verify_full(&p2sh_addr, "p2a", &p2sh_full),
    Verification::Invalid(Error::InvalidWitness)
  ));

  // P2c: P2TR Full proof with wrong input 0 prevout, non-OP_RETURN output, and
  // 1100 witness items -> Invalid(ToSignInvalid) on both typed and encoded.
  let p2tr_addr = addr(TAPROOT_ADDRESS);
  let bad_p2tr_tx = Transaction {
    version: Version(0),
    lock_time: LockTime::ZERO,
    input: vec![TxIn {
      previous_output: OutPoint {
        txid: "abababababababababababababababababababababababababababababababab"
          .parse()
          .unwrap(),
        vout: 0,
      },
      script_sig: ScriptBuf::new(),
      sequence: Sequence::ZERO,
      witness: witness_with_empty_items(1100, &[]),
    }],
    output: vec![TxOut {
      value: Amount::from_sat(1000),
      script_pubkey: ScriptBuf::from_bytes(vec![opcodes::all::OP_PUSHNUM_1.to_u8()]),
    }],
  };
  let bad_p2tr_full = Proof::Full(bad_p2tr_tx.clone()).to_string();
  assert!(matches!(
    verify_transaction(&p2tr_addr, "p2c", &bad_p2tr_tx),
    Verification::Invalid(Error::ToSignInvalid)
  ));
  assert!(matches!(
    verify_full(&p2tr_addr, "p2c", &bad_p2tr_full),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // P2d: Truncated PoF PSBT carrying a 1104-item final_script_witness -> Invalid.
  let (pof_addr, mut pof_psbt) = pof_with_p2wpkh_challenge(&[pof_p2tr_proof_input()]);
  pof_psbt.inputs[0].final_script_witness = Some(witness_with_empty_items(1104, &[]));
  let mut pof_bytes = pof_psbt.serialize();
  pof_bytes.truncate(pof_bytes.len() - 1);
  let truncated_pof = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(&pof_bytes)
  );
  assert!(matches!(
    verify_pof(&pof_addr, POF_P2TR_MESSAGE, &truncated_pof),
    Verification::Invalid(Error::ToSignInvalid)
  ));

  // P2e: Decodable PoF PSBT with 2 outputs and 1104-item witness -> Invalid on typed & encoded.
  pof_psbt
    .unsigned_tx
    .output
    .push(pof_psbt.unsigned_tx.output[0].clone());
  pof_psbt.outputs.push(pof_psbt.outputs[0].clone());
  let two_output_pof = Proof::ProofOfFunds(pof_psbt.clone()).to_string();
  assert!(matches!(
    verify_psbt(&pof_addr, POF_P2TR_MESSAGE, &pof_psbt),
    Verification::Invalid(Error::ToSignInvalid)
  ));
  assert!(matches!(
    verify_pof(&pof_addr, POF_P2TR_MESSAGE, &two_output_pof),
    Verification::Invalid(Error::ToSignInvalid)
  ));
}
