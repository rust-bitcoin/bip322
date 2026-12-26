//! Active-attacker key, script, message, and prevout substitution tests
//! checked against both `bip322` and `bitcoinkernel::verify(..., VERIFY_ALL)`.

use bip322::{create_to_spend, Verification};
use bip322_differential::generators::{
  arb_amount, arb_lock_params, arb_message, arb_nontrivial_multisig_spend_type, arb_spend_type,
  build_unsigned_to_sign, build_valid_full, build_valid_pof, build_valid_simple, push_script_bytes,
  schnorr_sign_keypair_encoded, sign_input_with_custom_keys, sign_input_with_options,
  SigningOptions, SpendTarget, SpendType,
};
use bip322_differential::oracle::{check_full, check_pof, check_simple, verify_kernel};
use bitcoin::hashes::Hash;
use bitcoin::key::Secp256k1;
use bitcoin::opcodes::all::OP_PUSHNUM_1;
use bitcoin::script::{Builder, PushBytesBuf};
use bitcoin::secp256k1::Message;
use bitcoin::sighash::{Prevouts, SighashCache, TapSighashType};
use bitcoin::transaction::Version;
use bitcoin::{Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Witness};
use proptest::prelude::*;

fn assert_forged_rejected(
  victim: &SpendTarget,
  message: &str,
  to_sign: &Transaction,
  satisfies_strict: bool,
  context: &str,
) {
  let (verdict, _kernel) = check_full(&victim.address, message, to_sign, satisfies_strict, context);
  assert!(
    !verdict.is_valid(),
    "FORGERY ACCEPTED (full) [{context}]: {verdict:?}"
  );

  if victim.spend_type.supports_simple()
    && to_sign.input.len() == 1
    && to_sign.input[0].script_sig.is_empty()
  {
    let (simple_verdict, _simple_kernel) = check_simple(
      &victim.address,
      message,
      &to_sign.input[0].witness,
      satisfies_strict,
      &format!("{context} (simple)"),
    );
    assert!(
      !simple_verdict.is_valid(),
      "FORGERY ACCEPTED (simple) [{context}]: {simple_verdict:?}"
    );
  }
}

proptest! {
  #![proptest_config(ProptestConfig::with_cases(48))]

  /// Baseline sanity: every generated valid proof across all 9 spend types passes BOTH
  /// `bip322` (returning `Verification::Valid { time, age }`) AND `bitcoinkernel::verify`.
  #[test]
  fn valid_proofs_accepted_by_both_bip322_and_kernel(
    spend_type in arb_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let target = SpendTarget::from_seed(spend_type, seed);
    let to_sign = build_valid_full(&target, &message, locks);

    let (verdict, kernel) = check_full(
      &target.address,
      &message,
      &to_sign,
      true,
      &format!("valid full {spend_type:?}"),
    );
    prop_assert!(kernel.is_ok(), "bitcoinkernel rejected valid {spend_type:?}: {kernel:?}");
    prop_assert!(
      matches!(
        verdict,
        Verification::Valid { time, age }
          if time == locks.lock_time && age == locks.sequence
      ),
      "expected Valid({:?}, {:?}) for {spend_type:?}, got {verdict:?}",
      locks.lock_time,
      locks.sequence,
    );

    if spend_type.supports_simple() {
      let witness = build_valid_simple(&target, &message);
      let (simple_verdict, simple_kernel) = check_simple(
        &target.address,
        &message,
        &witness,
        true,
        &format!("valid simple {spend_type:?}"),
      );
      prop_assert!(simple_kernel.is_ok(), "kernel rejected valid simple {spend_type:?}");
      prop_assert!(simple_verdict.is_valid(), "bip322 rejected valid simple {spend_type:?}: {simple_verdict:?}");
    }
  }

  /// Active attacker signs victim's `to_sign` with an unrelated private key (exact shape
  /// of GHSA-5chw-87w3-j9cv): both when presenting attacker's own pubkey/script AND when
  /// signing under victim's script structure with attacker's keys.
  #[test]
  fn forgery_unrelated_key_substitution(
    spend_type in arb_spend_type(),
    victim_seed in any::<u64>(),
    attacker_offset in 1u64..10_000u64,
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let victim = SpendTarget::from_seed(spend_type, victim_seed);
    let attacker = SpendTarget::from_seed(spend_type, victim_seed.wrapping_add(attacker_offset));
    prop_assume!(victim.script_pubkey != attacker.script_pubkey);

    let (to_spend, mut to_sign_same_script) = build_unsigned_to_sign(&victim.address, &message, locks);

    // Attack 1: sign using attacker's keys against victim's target script structure
    sign_input_with_custom_keys(
      &mut to_sign_same_script,
      0,
      &to_spend.output,
      &victim,
      attacker.signing_keys(),
      &SigningOptions::default(),
    );
    assert_forged_rejected(
      &victim,
      &message,
      &to_sign_same_script,
      false,
      &format!("attacker keys against victim script {spend_type:?}"),
    );

    // Attack 2 (GHSA-5chw-87w3-j9cv shape): attacker builds a completely self-consistent
    // scriptSig/witness for attacker's OWN key/script/tapleaf, spending victim's `to_spend:0`!
    let mut to_sign_attacker_script = to_sign_same_script.clone();
    let attacker_prevout = [TxOut {
      value: Amount::ZERO,
      script_pubkey: attacker.script_pubkey.clone(),
    }];
    sign_input_with_options(
      &mut to_sign_attacker_script,
      0,
      &attacker_prevout,
      &attacker,
      &SigningOptions::default(),
    );
    // Sanity check: the forged witness WOULD pass kernel against attacker's own scriptPubKey!
    prop_assert!(verify_kernel(&to_sign_attacker_script, &attacker_prevout).is_ok());

    assert_forged_rejected(
      &victim,
      &message,
      &to_sign_attacker_script,
      false,
      &format!("GHSA-5chw-87w3-j9cv attacker self-signed script {spend_type:?}"),
    );
  }

  /// Active attacker tries below-threshold multisig subsets, out-of-order signatures,
  /// and duplicate key reuse across bare P2SH, P2WSH, and P2SH-P2WSH multisig.
  #[test]
  fn forgery_multisig_threshold_order_and_duplicate_key(
    spend_type in arb_nontrivial_multisig_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let victim = SpendTarget::from_seed(spend_type, seed);
    let m = usize::from(spend_type.threshold());
    let (to_spend, unsigned) = build_unsigned_to_sign(&victim.address, &message, locks);

    // 1. Below-threshold subset: only m - 1 real signatures.
    let mut tx_below = unsigned.clone();
    sign_input_with_custom_keys(
      &mut tx_below,
      0,
      &to_spend.output,
      &victim,
      &victim.keys[..m - 1],
      &SigningOptions::default(),
    );
    assert_forged_rejected(
      &victim,
      &message,
      &tx_below,
      false,
      &format!("multisig below-threshold ({m}-1) {spend_type:?}"),
    );

    // 2. Out-of-order signatures: reversed valid keys.
    let mut reversed_keys = victim.keys[..m].to_vec();
    reversed_keys.reverse();
    let mut tx_reversed = unsigned.clone();
    sign_input_with_custom_keys(
      &mut tx_reversed,
      0,
      &to_spend.output,
      &victim,
      &reversed_keys,
      &SigningOptions::default(),
    );
    assert_forged_rejected(
      &victim,
      &message,
      &tx_reversed,
      false,
      &format!("multisig out-of-order {spend_type:?}"),
    );

    // 3. Duplicate key reuse: first key signs `m` times.
    let dup_keys = vec![victim.keys[0]; m];
    let mut tx_dup = unsigned;
    sign_input_with_custom_keys(
      &mut tx_dup,
      0,
      &to_spend.output,
      &victim,
      &dup_keys,
      &SigningOptions::default(),
    );
    assert_forged_rejected(
      &victim,
      &message,
      &tx_dup,
      false,
      &format!("multisig duplicate key reuse {spend_type:?}"),
    );
  }

  /// Active attacker tampers with Taproot script-path control block (parity bit, internal
  /// key, merkle path, or length) and substitutes an uncommitted tapleaf.
  #[test]
  fn forgery_taproot_control_block_and_uncommitted_leaf(
    sibling_leaves in 0u8..=3u8,
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let spend_type = SpendType::P2trScriptPath { sibling_leaves };
    let victim = SpendTarget::from_seed(spend_type, seed);
    let attacker = SpendTarget::from_seed(spend_type, seed.wrapping_add(1));
    let valid_tx = build_valid_full(&victim, &message, locks);

    // Helper: tamper the control block at witness[2] and assert rejection + kernel oracle.
    let check_tampered_cb = |label: &str, mutate_cb: &dyn Fn(&mut Vec<u8>)| {
      let mut tx = valid_tx.clone();
      let mut items: Vec<Vec<u8>> = tx.input[0].witness.iter().map(|i| i.to_vec()).collect();
      mutate_cb(&mut items[2]);
      tx.input[0].witness = Witness::from_slice(&items);
      assert_forged_rejected(&victim, &message, &tx, false, label);
    };

    // 1. Flip parity bit in control block header byte
    check_tampered_cb("taproot flipped control block parity", &|cb| {
      cb[0] ^= 0x01;
    });

    // 2. Tamper internal key byte inside control block
    check_tampered_cb("taproot tampered internal key in control block", &|cb| {
      cb[1] ^= 0x01;
    });

    // 3. Tamper merkle path byte (when tree has sibling leaves) or append spurious merkle node
    if sibling_leaves > 0 {
      check_tampered_cb("taproot tampered merkle path in control block", &|cb| {
        let last = cb.len() - 1;
        cb[last] ^= 0x01;
      });
    } else {
      check_tampered_cb("taproot extra merkle node in control block", &|cb| {
        cb.extend_from_slice(&[0x42u8; 32]);
      });
    }

    // 4. Truncate control block by 1 byte (invalid length)
    check_tampered_cb("taproot truncated control block", &|cb| {
      cb.pop();
    });

    // 5. Substitute attacker's uncommitted tapleaf while keeping victim's control block
    let (to_spend, mut tx_uncommitted) = build_unsigned_to_sign(&victim.address, &message, locks);
    let attacker_prevout = [TxOut {
      value: Amount::ZERO,
      script_pubkey: attacker.script_pubkey.clone(),
    }];
    sign_input_with_options(
      &mut tx_uncommitted,
      0,
      &attacker_prevout,
      &attacker,
      &SigningOptions::default(),
    );
    // Replace attacker's control block with victim's control block so witness has attacker's
    // sig + attacker's leaf + victim's control block.
    let mut items: Vec<Vec<u8>> = tx_uncommitted.input[0]
      .witness
      .iter()
      .map(|i| i.to_vec())
      .collect();
    items[2] = victim
      .taproot_script
      .as_ref()
      .unwrap()
      .control_block
      .serialize();
    tx_uncommitted.input[0].witness = Witness::from_slice(&items);
    let _ = to_spend;
    assert_forged_rejected(
      &victim,
      &message,
      &tx_uncommitted,
      false,
      "taproot uncommitted tapleaf with victim control block",
    );
  }

  /// Valid signature over a different message, different address, or different prevout value
  /// must never verify for the victim's `(address, message)`.
  #[test]
  fn forgery_wrong_message_address_or_prevout_value(
    spend_type in arb_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let victim = SpendTarget::from_seed(spend_type, seed);
    let other_target = SpendTarget::from_seed(spend_type, seed.wrapping_add(777));
    let other_message = format!("{message}-tampered");

    // 1. Valid proof for a different message
    let tx_other_msg = build_valid_full(&victim, &other_message, locks);
    assert_forged_rejected(
      &victim,
      &message,
      &tx_other_msg,
      false,
      &format!("valid proof over different message {spend_type:?}"),
    );

    // 2. Valid proof for a different address
    let tx_other_addr = build_valid_full(&other_target, &message, locks);
    assert_forged_rejected(
      &victim,
      &message,
      &tx_other_addr,
      false,
      &format!("valid proof over different address {spend_type:?}"),
    );

    // 3. Valid signature computed over a non-zero prevout value (segwit & taproot commit to value)
    if spend_type.is_witness() {
      let (_to_spend, mut tx_wrong_val) = build_unsigned_to_sign(&victim.address, &message, locks);
      let fake_prevout = [TxOut {
        value: Amount::from_sat(1000),
        script_pubkey: victim.script_pubkey.clone(),
      }];
      sign_input_with_options(
        &mut tx_wrong_val,
        0,
        &fake_prevout,
        &victim,
        &SigningOptions::default(),
      );
      assert_forged_rejected(
        &victim,
        &message,
        &tx_wrong_val,
        false,
        &format!("signed with non-zero prevout value {spend_type:?}"),
      );
    }
  }

  /// Multi-input Proof-of-Funds active-attacker substitutions:
  /// - attacker signs extra UTXO with unrelated key,
  /// - attacker signs challenge input with unrelated key,
  /// - swapped `witness_utxo` / `non_witness_utxo` between inputs,
  /// - wrong message on a valid PoF.
  #[test]
  fn forgery_pof_active_attacker(
    challenge_type in arb_spend_type(),
    utxo1_type in arb_spend_type(),
    utxo2_type in arb_spend_type(),
    seed in any::<u64>(),
    amount1 in arb_amount(),
    amount2 in arb_amount(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let challenge = SpendTarget::from_seed(challenge_type, seed);
    let utxo1 = SpendTarget::from_seed(utxo1_type, seed.wrapping_add(11));
    let utxo2 = SpendTarget::from_seed(utxo2_type, seed.wrapping_add(22));
    let attacker1 = SpendTarget::from_seed(utxo1_type, seed.wrapping_add(333));
    let attacker_ch = SpendTarget::from_seed(challenge_type, seed.wrapping_add(444));

    let pof = build_valid_pof(
      &challenge,
      &message,
      &[(utxo1.clone(), amount1), (utxo2.clone(), amount2)],
      locks,
      seed,
    );
    let (valid_psbt, prevouts) = (pof.psbt, pof.prevouts);

    // Baseline: valid PoF passes both bip322 and bitcoinkernel
    let (base_verdict, base_kernel) = check_pof(
      &challenge.address,
      &message,
      &valid_psbt,
      &prevouts,
      true,
      "valid 3-input PoF baseline",
    );
    prop_assert!(base_kernel.is_ok(), "kernel rejected valid PoF: {base_kernel:?}");
    prop_assert!(base_verdict.is_valid(), "bip322 rejected valid PoF: {base_verdict:?}");

    // Attack 1: attacker signs extra UTXO #1 with attacker's own key/script
    {
      let mut forged = valid_psbt.clone();
      let mut tx = forged.clone().extract_tx_unchecked_fee_rate();
      let mut fake_prevouts = prevouts.clone();
      fake_prevouts[1].script_pubkey = attacker1.script_pubkey.clone();
      sign_input_with_options(
        &mut tx,
        1,
        &fake_prevouts,
        &attacker1,
        &SigningOptions::default(),
      );
      forged.inputs[1].final_script_sig = (!tx.input[1].script_sig.is_empty())
        .then(|| tx.input[1].script_sig.clone());
      forged.inputs[1].final_script_witness = (!tx.input[1].witness.is_empty())
        .then(|| tx.input[1].witness.clone());

      let (v, _) = check_pof(
        &challenge.address,
        &message,
        &forged,
        &prevouts,
        false,
        "PoF extra UTXO signed by attacker",
      );
      prop_assert!(!v.is_valid(), "PoF extra UTXO forgery accepted: {v:?}");
    }

    // Attack 2: attacker owns extra UTXOs but signs challenge input 0 with attacker key
    {
      let mut forged = valid_psbt.clone();
      let mut tx = forged.clone().extract_tx_unchecked_fee_rate();
      let mut fake_prevouts = prevouts.clone();
      fake_prevouts[0].script_pubkey = attacker_ch.script_pubkey.clone();
      sign_input_with_options(
        &mut tx,
        0,
        &fake_prevouts,
        &attacker_ch,
        &SigningOptions::default(),
      );
      forged.inputs[0].final_script_sig = (!tx.input[0].script_sig.is_empty())
        .then(|| tx.input[0].script_sig.clone());
      forged.inputs[0].final_script_witness = (!tx.input[0].witness.is_empty())
        .then(|| tx.input[0].witness.clone());

      let (v, _) = check_pof(
        &challenge.address,
        &message,
        &forged,
        &prevouts,
        false,
        "PoF challenge input signed by attacker",
      );
      prop_assert!(!v.is_valid(), "PoF challenge forgery accepted: {v:?}");
    }

    // Attack 3: swap UTXO fields between input 1 and input 2
    {
      let mut swapped = valid_psbt.clone();
      let in1_w = swapped.inputs[1].witness_utxo.clone();
      let in1_nw = swapped.inputs[1].non_witness_utxo.clone();
      let in2_w = swapped.inputs[2].witness_utxo.clone();
      let in2_nw = swapped.inputs[2].non_witness_utxo.clone();
      swapped.inputs[1].witness_utxo = in2_w;
      swapped.inputs[1].non_witness_utxo = in2_nw;
      swapped.inputs[2].witness_utxo = in1_w;
      swapped.inputs[2].non_witness_utxo = in1_nw;

      let mut swapped_prevouts = prevouts.clone();
      swapped_prevouts.swap(1, 2);

      let (v, _) = check_pof(
        &challenge.address,
        &message,
        &swapped,
        &swapped_prevouts,
        false,
        "PoF swapped UTXO fields between inputs 1 and 2",
      );
      prop_assert!(!v.is_valid(), "PoF swapped UTXO forgery accepted: {v:?}");
    }

    // Attack 4: wrong message presented with valid PoF
    {
      let wrong_msg = format!("{message}-other");
      let wrong_to_spend = create_to_spend(&challenge.address, &wrong_msg);
      let mut wrong_prevouts = prevouts.clone();
      wrong_prevouts[0] = wrong_to_spend.output[0].clone();

      let (v, _) = check_pof(
        &challenge.address,
        &wrong_msg,
        &valid_psbt,
        &wrong_prevouts,
        false,
        "PoF presented for wrong message",
      );
      prop_assert!(!v.is_valid(), "PoF wrong-message forgery accepted: {v:?}");
    }

    // Attack 5: replace non_witness_utxo on input 1 with a bogus unrelated transaction
    {
      let mut bogus = valid_psbt.clone();
      let bogus_tx = Transaction {
        version: Version(2),
        lock_time: bitcoin::absolute::LockTime::ZERO,
        input: vec![TxIn {
          previous_output: OutPoint::null(),
          script_sig: ScriptBuf::new(),
          sequence: Sequence::ZERO,
          witness: Witness::new(),
        }],
        output: vec![TxOut {
          value: Amount::from_sat(999_999),
          script_pubkey: attacker1.script_pubkey.clone(),
        }],
      };
      bogus.inputs[1].witness_utxo = None;
      bogus.inputs[1].non_witness_utxo = Some(bogus_tx);

      let (v, _) = check_pof(
        &challenge.address,
        &message,
        &bogus,
        &prevouts,
        false,
        "PoF bogus non_witness_utxo",
      );
      prop_assert!(!v.is_valid(), "PoF bogus non_witness_utxo accepted: {v:?}");
    }
  }

  /// Active attacker presents an uncommitted redeem script (P2SH / P2SH-P2WPKH / P2SH-P2WSH)
  /// or an uncommitted witness script (P2WSH / P2SH-P2WSH), including an anyone-can-spend
  /// `OP_1` script and a real attacker-signed script.
  #[test]
  fn forgery_uncommitted_redeem_and_witness_scripts(
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let op_true = Builder::new().push_opcode(OP_PUSHNUM_1).into_script();

    // 1. Bare P2SH: present uncommitted OP_1 redeem script
    {
      let victim = SpendTarget::from_seed(SpendType::P2shMultisig { m: 2, n: 2 }, seed);
      let (_to_spend, mut tx) = build_unsigned_to_sign(&victim.address, &message, locks);
      tx.input[0].script_sig = Builder::new()
        .push_slice(PushBytesBuf::try_from(op_true.to_bytes()).unwrap())
        .into_script();
      assert_forged_rejected(&victim, &message, &tx, false, "P2SH uncommitted OP_1 redeem script");
    }

    // 2. P2WSH: present uncommitted OP_1 witness script
    {
      let victim = SpendTarget::from_seed(SpendType::P2wshMultisig { m: 2, n: 2 }, seed);
      let (_to_spend, mut tx) = build_unsigned_to_sign(&victim.address, &message, locks);
      let mut w = Witness::new();
      w.push(op_true.as_bytes());
      tx.input[0].witness = w;
      assert_forged_rejected(&victim, &message, &tx, false, "P2WSH uncommitted OP_1 witness script");
    }

    // 3. P2SH-P2WSH: keep victim's valid P2SH redeem script, swap ONLY the witness script
    {
      let victim = SpendTarget::from_seed(SpendType::P2shP2wshMultisig { m: 2, n: 2 }, seed);
      let (_to_spend, mut tx) = build_unsigned_to_sign(&victim.address, &message, locks);
      tx.input[0].script_sig = push_script_bytes(victim.redeem_script.as_ref().unwrap());
      let mut w = Witness::new();
      w.push(op_true.as_bytes());
      tx.input[0].witness = w;
      assert_forged_rejected(
        &victim,
        &message,
        &tx,
        false,
        "P2SH-P2WSH valid redeem script + uncommitted OP_1 witness script",
      );
    }

    // 4. P2TR script-path: attacker attempts key-path spend using untweaked internal key
    //    or leaf signing key (neither equals the tweaked output key!)
    {
      let secp = Secp256k1::new();
      let victim = SpendTarget::from_seed(SpendType::P2trScriptPath { sibling_leaves: 1 }, seed);
      let info = victim.taproot_script.as_ref().unwrap();
      let (to_spend, unsigned) = build_unsigned_to_sign(&victim.address, &message, locks);

      for (label, kp) in [
        ("P2TR key-path with untweaked internal key", &info.internal_keypair),
        ("P2TR key-path with leaf signing key", &info.leaf_keypair),
      ] {
        let mut tx = unsigned.clone();
        let mut cache = SighashCache::new(&tx);
        let sighash = cache
          .taproot_signature_hash(
            0,
            &Prevouts::All(&to_spend.output),
            None,
            None,
            TapSighashType::Default,
          )
          .unwrap();
        let msg = Message::from_digest(sighash.to_byte_array());
        let sig = schnorr_sign_keypair_encoded(&secp, &msg, kp, TapSighashType::Default, false);
        let mut w = Witness::new();
        w.push(sig);
        tx.input[0].witness = w;
        assert_forged_rejected(&victim, &message, &tx, false, label);
      }
    }
  }
}
