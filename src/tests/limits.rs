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
  let (address, mut psbt) =
    pof_with_bare_proof_input(ScriptBuf::new_p2pkh(&bitcoin::PubkeyHash::all_zeros()));
  let prev_tx = psbt.inputs[1].non_witness_utxo.as_mut().unwrap();
  prev_tx.input[0].witness = witness_with_empty_items(MAX_PSBT_WITNESS_ITEMS + 1, &[]);

  let encoded = format!(
    "{POF_SIGNATURE_PREFIX}{}",
    general_purpose::STANDARD.encode(psbt.serialize())
  );
  assert!(matches!(
    verify_psbt(&address, POF_P2TR_MESSAGE, &psbt),
    Verification::Inconclusive
  ));
  assert!(matches!(
    verify_pof(&address, POF_P2TR_MESSAGE, &encoded),
    Verification::Inconclusive
  ));
}

#[test]
fn witness_item_limit_boundaries_are_inclusive() {
  assert_eq!(MAX_WITNESS_ITEMS, 1003);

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

  // SEC-1: Multi-input Bare script with a chain of CHECKSIG opcodes triggers
  // the deterministic interpreter sighash budget before script execution,
  // returning Inconclusive on both typed and encoded verifiers.
  let mut bare_builder = ScriptBuf::builder();
  for _ in 0..19 {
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
