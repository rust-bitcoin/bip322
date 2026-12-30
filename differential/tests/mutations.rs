//! Valid-proof structural mutation tests checked against `bitcoinkernel::verify(..., VERIFY_ALL)`
//! and typed-vs-encoded parity (`verify_*` vs `verify_*_encoded`).

use base64::engine::general_purpose;
use base64::Engine;
use bip322::{
  create_to_spend, verify_full, verify_pof, verify_simple, Verification, FULL_SIGNATURE_PREFIX,
  POF_SIGNATURE_PREFIX, PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE, SIMPLE_SIGNATURE_PREFIX,
};
use bip322_differential::generators::{
  arb_amount, arb_ecdsa_spend_type, arb_lock_params, arb_message, arb_spend_type,
  arb_taproot_spend_type, build_custom_taproot_leaf, build_unsigned_to_sign, build_valid_full,
  build_valid_pof, build_valid_simple, ecdsa_sign_encoded, gen_privkey, push_bytes_non_minimal,
  schnorr_sign_keypair_encoded, sign_input_with_options, SigningOptions, SpendTarget, SpendType,
};
use bip322_differential::oracle::{check_full, check_pof, check_simple};
use bitcoin::absolute::LockTime;
use bitcoin::consensus::encode;
use bitcoin::hashes::Hash;
use bitcoin::key::{Keypair, Secp256k1};
use bitcoin::opcodes::all::{
  OP_CHECKSIG, OP_CHECKSIGVERIFY, OP_CODESEPARATOR, OP_CSV, OP_DROP, OP_DUP, OP_EQUALVERIFY,
  OP_HASH160, OP_RETURN,
};
use bitcoin::script::{Builder, PushBytesBuf};
use bitcoin::secp256k1::{Message, XOnlyPublicKey};
use bitcoin::sighash::{EcdsaSighashType, Prevouts, SighashCache, TapSighashType};
use bitcoin::taproot::{LeafVersion, TapLeafHash};
use bitcoin::transaction::Version;
use bitcoin::{
  Address, Amount, Network, OutPoint, PubkeyHash, ScriptBuf, Sequence, WPubkeyHash, Witness,
  WitnessProgram, WitnessVersion,
};
use proptest::prelude::*;
use rand::rngs::StdRng;
use rand::SeedableRng;

proptest! {
  #![proptest_config(ProptestConfig::with_cases(36))]

  /// Extra/missing witness or scriptSig items and non-minimal pushes.
  #[test]
  fn mutation_witness_scriptsig_items_and_non_minimal_pushes(
    spend_type in arb_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
    extra_bytes in prop::collection::vec(any::<u8>(), 0..=16),
  ) {
    let target = SpendTarget::from_seed(spend_type, seed);
    let valid_tx = build_valid_full(&target, &message, locks);

    // 1. Extra witness item appended (affects segwit AND attaches witness to legacy spends)
    {
      let mut tx = valid_tx.clone();
      tx.input[0].witness.push(&extra_bytes);
      // Note: Taproot annex starts with 0x50; if extra_bytes starts with 0x50 on a Taproot
      // witness, it becomes an annex (which fails sig check since it wasn't signed over!).
      let (v, _) = check_full(&target.address, &message, &tx, false, "extra witness item");
      prop_assert!(v.is_invalid(), "extra witness item should be Invalid, got {v:?}");
    }

    // 2. Missing witness item (when witness is non-empty)
    if !valid_tx.input[0].witness.is_empty() {
      let mut tx = valid_tx.clone();
      let items: Vec<Vec<u8>> = tx.input[0].witness.iter().map(|i| i.to_vec()).collect();
      tx.input[0].witness = Witness::from_slice(&items[..items.len() - 1]);
      let (v, _) = check_full(&target.address, &message, &tx, false, "missing last witness item");
      prop_assert!(v.is_invalid(), "missing witness item should be Invalid, got {v:?}");

      let mut tx_front = valid_tx.clone();
      tx_front.input[0].witness = Witness::from_slice(&items[1..]);
      let (v_front, _) = check_full(&target.address, &message, &tx_front, false, "missing first witness item");
      prop_assert!(v_front.is_invalid(), "missing first witness item should be Invalid, got {v_front:?}");
    }

    // 3. Extra scriptSig push (breaks native segwit, nested segwit, and legacy spends)
    {
      let mut tx = valid_tx.clone();
      let mut raw = tx.input[0].script_sig.to_bytes();
      raw.push(0x51); // OP_1
      tx.input[0].script_sig = ScriptBuf::from_bytes(raw);
      let (v, _) = check_full(&target.address, &message, &tx, false, "extra OP_1 in scriptSig");
      prop_assert!(!v.is_valid(), "extra scriptSig item accepted: {v:?}");
    }

    // 4. Cleared scriptSig on legacy or nested segwit spend
    if !valid_tx.input[0].script_sig.is_empty() {
      let mut tx = valid_tx.clone();
      tx.input[0].script_sig = ScriptBuf::new();
      let (v, _) = check_full(&target.address, &message, &tx, false, "cleared scriptSig");
      prop_assert!(v.is_invalid(), "cleared scriptSig should be Invalid, got {v:?}");
    }

    // 5. Non-minimal push (OP_PUSHDATA1) in scriptSig for spends that use scriptSig
    if matches!(
      spend_type,
      SpendType::P2pkh
        | SpendType::P2shP2wpkh
        | SpendType::P2shMultisig { .. }
        | SpendType::P2shP2wshMultisig { .. }
    ) {
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let opts = SigningOptions {
        non_minimal_push: true,
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);
      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        false,
        &format!("non-minimal push in scriptSig {spend_type:?}"),
      );
      if matches!(spend_type, SpendType::P2pkh | SpendType::P2shMultisig { .. }) {
        // Under VERIFY_ALL (without MINIMALDATA), legacy non-minimal pushes pass consensus
        // while BIP-322 requires minimal pushes.
        prop_assert!(
          kernel.is_ok(),
          "legacy non-minimal push should pass bitcoinkernel VERIFY_ALL: {kernel:?}"
        );
      }
      prop_assert!(v.is_invalid(), "non-minimal push should be Invalid, got {v:?}");
    }
  }

  /// High-S ECDSA signatures and non-SIGHASH_ALL sighash flags:
  /// bitcoinkernel (VERIFY_ALL) accepts them, while bip322 MUST reject them as Invalid.
  #[test]
  fn mutation_ecdsa_high_s_and_non_all_sighash(
    spend_type in arb_ecdsa_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
    sighash_idx in 0usize..5usize,
  ) {
    let target = SpendTarget::from_seed(spend_type, seed);

    // 1. High-S ECDSA signature with SIGHASH_ALL
    {
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let opts = SigningOptions {
        high_s: true,
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);

      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        false,
        &format!("high-S ECDSA {spend_type:?}"),
      );
      prop_assert!(
        kernel.is_ok(),
        "high-S ECDSA should pass bitcoinkernel VERIFY_ALL: {kernel:?}"
      );
      prop_assert!(v.is_invalid(), "high-S ECDSA must be Invalid in bip322, got {v:?}");
    }

    // 2. Non-SIGHASH_ALL sighash byte
    let bad_sighashes = [
      EcdsaSighashType::None,
      EcdsaSighashType::Single,
      EcdsaSighashType::AllPlusAnyoneCanPay,
      EcdsaSighashType::NonePlusAnyoneCanPay,
      EcdsaSighashType::SinglePlusAnyoneCanPay,
    ];
    let bad_sighash = bad_sighashes[sighash_idx];
    {
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let opts = SigningOptions {
        ecdsa_sighash: bad_sighash,
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);

      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        false,
        &format!("non-ALL ECDSA sighash {bad_sighash:?} {spend_type:?}"),
      );
      prop_assert!(
        kernel.is_ok(),
        "non-ALL ECDSA sighash should pass bitcoinkernel VERIFY_ALL: {kernel:?}"
      );
      prop_assert!(
        v.is_invalid(),
        "non-ALL ECDSA sighash must be Invalid in bip322, got {v:?}"
      );
    }
  }

  /// Taproot sighash mutations: SIGHASH_ALL (valid), explicit 65-byte 0x00 default (consensus
  /// invalid), and disallowed Taproot sighash types (kernel Ok, bip322 Invalid).
  #[test]
  fn mutation_taproot_sighash_variants(
    spend_type in arb_taproot_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
    bad_idx in 0usize..5usize,
  ) {
    let target = SpendTarget::from_seed(spend_type, seed);

    // 1. SIGHASH_ALL (65-byte with 0x01) is allowed by both BIP-322 and consensus
    {
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let opts = SigningOptions {
        tap_sighash: TapSighashType::All,
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);
      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        true,
        &format!("Taproot SIGHASH_ALL {spend_type:?}"),
      );
      prop_assert!(kernel.is_ok(), "kernel rejected Taproot SIGHASH_ALL: {kernel:?}");
      prop_assert!(v.is_valid(), "bip322 rejected Taproot SIGHASH_ALL: {v:?}");
    }

    // 2. Explicit 65-byte 0x00 SIGHASH_DEFAULT is invalid in BOTH consensus and BIP-322
    {
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let opts = SigningOptions {
        tap_sighash: TapSighashType::Default,
        explicit_tap_default: true,
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);
      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        false,
        &format!("Taproot explicit 65-byte 0x00 {spend_type:?}"),
      );
      prop_assert!(!kernel.is_ok(), "kernel accepted explicit 65-byte 0x00 Taproot sig!");
      prop_assert!(v.is_invalid(), "bip322 must reject explicit 65-byte 0x00, got {v:?}");
    }

    // 3. Disallowed Taproot sighash types (None, Single, *PlusAnyoneCanPay)
    let bad_sighashes = [
      TapSighashType::None,
      TapSighashType::Single,
      TapSighashType::AllPlusAnyoneCanPay,
      TapSighashType::NonePlusAnyoneCanPay,
      TapSighashType::SinglePlusAnyoneCanPay,
    ];
    let bad_sighash = bad_sighashes[bad_idx];
    {
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let opts = SigningOptions {
        tap_sighash: bad_sighash,
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);
      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        false,
        &format!("Taproot disallowed sighash {bad_sighash:?} {spend_type:?}"),
      );
      prop_assert!(
        kernel.is_ok(),
        "Taproot {bad_sighash:?} should pass bitcoinkernel VERIFY_ALL: {kernel:?}"
      );
      prop_assert!(
        v.is_invalid(),
        "Taproot {bad_sighash:?} must be Invalid in bip322, got {v:?}"
      );
    }
  }

  /// Taproot upgradeable rules: annex, unknown leaf version, OP_SUCCESSx, and unknown
  /// BIP-342 key length (!= 32). All pass bitcoinkernel VERIFY_ALL and must return
  /// `Verification::Inconclusive` (never `Valid`, never `Invalid`).
  #[test]
  fn mutation_taproot_upgradeable_rules(
    spend_type in arb_taproot_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
    annex_tail in prop::collection::vec(any::<u8>(), 0..=16),
    unknown_ver_idx in 0usize..3usize,
    op_success_idx in 0usize..4usize,
  ) {
    // 1. Taproot annex (properly signed over)
    {
      let target = SpendTarget::from_seed(spend_type, seed);
      let (to_spend, mut tx) = build_unsigned_to_sign(&target.address, &message, locks);
      let mut annex = vec![0x50];
      annex.extend_from_slice(&annex_tail);
      let opts = SigningOptions {
        annex: Some(annex),
        ..SigningOptions::default()
      };
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &opts);
      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        true,
        &format!("Taproot annex {spend_type:?}"),
      );
      prop_assert!(kernel.is_ok(), "kernel rejected valid Taproot annex: {kernel:?}");
      prop_assert!(v.is_inconclusive(), "Taproot annex must be Inconclusive, got {v:?}");
    }

    // 2. Unknown Taproot leaf version (0xc2, 0xc4, 0xfe)
    {
      let leaf_versions = [0xc2u8, 0xc4u8, 0xfeu8];
      let version = LeafVersion::from_consensus(leaf_versions[unknown_ver_idx]).unwrap();
      let dummy_leaf = ScriptBuf::from_bytes(vec![0x51]); // OP_1
      let (address, cb) = build_custom_taproot_leaf(seed, dummy_leaf.clone(), version, 1);
      let (_to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);
      let mut witness = Witness::new();
      witness.push(dummy_leaf.as_bytes());
      witness.push(cb.serialize());
      tx.input[0].witness = witness;

      let (v, kernel) = check_full(&address, &message, &tx, true, "unknown Taproot leaf version");
      prop_assert!(kernel.is_ok(), "kernel rejected unknown leaf version: {kernel:?}");
      prop_assert!(v.is_inconclusive(), "unknown leaf version must be Inconclusive, got {v:?}");
    }

    // 3. OP_SUCCESSx in tapscript (0x50, 0xbb, 0xee, 0xfe)
    {
      let op_successes = [0x50u8, 0xbbu8, 0xeeu8, 0xfeu8];
      // Include OP_CODESEPARATOR after OP_SUCCESSx to also test BIP-322 v2.2.0 rule
      // that OP_SUCCESSx bypasses OP_CODESEPARATOR scan.
      let leaf = ScriptBuf::from_bytes(vec![op_successes[op_success_idx], OP_CODESEPARATOR.to_u8()]);
      let (address, cb) =
        build_custom_taproot_leaf(seed.wrapping_add(1), leaf.clone(), LeafVersion::TapScript, 0);
      let (_to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);
      let mut witness = Witness::new();
      witness.push(leaf.as_bytes());
      witness.push(cb.serialize());
      tx.input[0].witness = witness;

      let (v, kernel) = check_full(&address, &message, &tx, true, "tapscript OP_SUCCESSx");
      prop_assert!(kernel.is_ok(), "kernel rejected OP_SUCCESSx tapscript: {kernel:?}");
      prop_assert!(v.is_inconclusive(), "OP_SUCCESSx tapscript must be Inconclusive, got {v:?}");
    }

    // 4. Unknown BIP-342 key length (!= 32) in `<key> OP_CHECKSIG` tapscript
    {
      let unknown_key = PushBytesBuf::try_from(vec![0x02u8; 33]).unwrap();
      let leaf = Builder::new()
        .push_slice(unknown_key)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let (address, cb) =
        build_custom_taproot_leaf(seed.wrapping_add(2), leaf.clone(), LeafVersion::TapScript, 0);
      let (_to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);
      let mut witness = Witness::new();
      // Non-empty signature succeeds under BIP-342 unknown public key type!
      witness.push([0x01u8; 64]);
      witness.push(leaf.as_bytes());
      witness.push(cb.serialize());
      tx.input[0].witness = witness;

      let (v, kernel) = check_full(&address, &message, &tx, true, "BIP-342 unknown key length");
      prop_assert!(kernel.is_ok(), "kernel rejected unknown BIP-342 key length: {kernel:?}");
      prop_assert!(v.is_inconclusive(), "unknown BIP-342 key length must be Inconclusive, got {v:?}");
    }
  }

  /// OP_CODESEPARATOR as an actual opcode (must be Invalid even when bitcoinkernel accepts)
  /// vs byte 0xab inside pushed data (must NOT be rejected as CodeSeparator).
  #[test]
  fn mutation_op_codeseparator_opcode_vs_pushed_data(
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let secp = Secp256k1::new();
    let mut rng = StdRng::seed_from_u64(seed);
    let privkey = gen_privkey(&mut rng, true);
    let pubkey = privkey.public_key(&secp);

    // 1. P2WSH with OP_CODESEPARATOR opcode: `OP_CODESEPARATOR <pk> OP_CHECKSIG`
    {
      let subscript = Builder::new()
        .push_key(&pubkey)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let witness_script = Builder::new()
        .push_opcode(OP_CODESEPARATOR)
        .push_key(&pubkey)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let address = Address::p2wsh(&witness_script, Network::Bitcoin);
      let (to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);

      let mut cache = SighashCache::new(&tx);
      let sighash = cache
        .p2wsh_signature_hash(0, &subscript, to_spend.output[0].value, EcdsaSighashType::All)
        .unwrap();
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);

      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(witness_script.as_bytes());
      tx.input[0].witness = witness;

      let (v, kernel) = check_full(&address, &message, &tx, false, "P2WSH OP_CODESEPARATOR opcode");
      prop_assert!(kernel.is_ok(), "kernel rejected valid P2WSH OP_CODESEPARATOR: {kernel:?}");
      prop_assert!(v.is_invalid(), "P2WSH OP_CODESEPARATOR must be Invalid, got {v:?}");
    }

    // 2. P2SH with OP_CODESEPARATOR opcode: `OP_CODESEPARATOR <pk> OP_CHECKSIG`
    {
      let subscript = Builder::new()
        .push_key(&pubkey)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let redeem_script = Builder::new()
        .push_opcode(OP_CODESEPARATOR)
        .push_key(&pubkey)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let address = Address::p2sh(&redeem_script, Network::Bitcoin).unwrap();
      let (_to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);

      let cache = SighashCache::new(&tx);
      let sighash = cache
        .legacy_signature_hash(0, &subscript, EcdsaSighashType::All.to_u32())
        .unwrap();
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);

      tx.input[0].script_sig = Builder::new()
        .push_slice(PushBytesBuf::try_from(sig).unwrap())
        .push_slice(PushBytesBuf::try_from(redeem_script.to_bytes()).unwrap())
        .into_script();

      let (v, kernel) = check_full(&address, &message, &tx, false, "P2SH OP_CODESEPARATOR opcode");
      prop_assert!(kernel.is_ok(), "kernel rejected valid P2SH OP_CODESEPARATOR: {kernel:?}");
      prop_assert!(v.is_invalid(), "P2SH OP_CODESEPARATOR must be Invalid, got {v:?}");
    }

    // 3. Tapscript with OP_CODESEPARATOR opcode: `OP_CODESEPARATOR <xonly> OP_CHECKSIG`
    {
      let leaf_kp = Keypair::from_secret_key(&secp, &privkey.inner);
      let (leaf_xonly, _) = XOnlyPublicKey::from_keypair(&leaf_kp);
      let leaf = Builder::new()
        .push_opcode(OP_CODESEPARATOR)
        .push_x_only_key(&leaf_xonly)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let (address, cb) =
        build_custom_taproot_leaf(seed, leaf.clone(), LeafVersion::TapScript, 0);
      let (to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);

      let leaf_hash = TapLeafHash::from_script(&leaf, LeafVersion::TapScript);
      let mut cache = SighashCache::new(&tx);
      let sighash = cache
        .taproot_signature_hash(
          0,
          &Prevouts::All(&to_spend.output),
          None,
          Some((leaf_hash, 0)),
          TapSighashType::Default,
        )
        .unwrap();
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = schnorr_sign_keypair_encoded(&secp, &msg, &leaf_kp, TapSighashType::Default, false);

      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(leaf.as_bytes());
      witness.push(cb.serialize());
      tx.input[0].witness = witness;

      let (v, kernel) = check_full(&address, &message, &tx, false, "Tapscript OP_CODESEPARATOR opcode");
      prop_assert!(kernel.is_ok(), "kernel rejected valid Tapscript OP_CODESEPARATOR: {kernel:?}");
      prop_assert!(v.is_invalid(), "Tapscript OP_CODESEPARATOR must be Invalid, got {v:?}");
    }

    // 4. Byte 0xab (OP_CODESEPARATOR) inside PUSHED DATA (NOT an opcode):
    // `<0xab 0xab> OP_DROP <xonly> OP_CHECKSIG` in Tapscript
    {
      let leaf_kp = Keypair::from_secret_key(&secp, &privkey.inner);
      let (leaf_xonly, _) = XOnlyPublicKey::from_keypair(&leaf_kp);
      let data_with_codesep = PushBytesBuf::try_from(vec![OP_CODESEPARATOR.to_u8(); 4]).unwrap();
      let leaf = Builder::new()
        .push_slice(data_with_codesep)
        .push_opcode(OP_DROP)
        .push_x_only_key(&leaf_xonly)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let (address, cb) =
        build_custom_taproot_leaf(seed.wrapping_add(10), leaf.clone(), LeafVersion::TapScript, 0);
      let (to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);

      let leaf_hash = TapLeafHash::from_script(&leaf, LeafVersion::TapScript);
      let mut cache = SighashCache::new(&tx);
      let sighash = cache
        .taproot_signature_hash(
          0,
          &Prevouts::All(&to_spend.output),
          None,
          Some((leaf_hash, 0xFFFF_FFFF)),
          TapSighashType::Default,
        )
        .unwrap();
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = schnorr_sign_keypair_encoded(&secp, &msg, &leaf_kp, TapSighashType::Default, false);

      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(leaf.as_bytes());
      witness.push(cb.serialize());
      tx.input[0].witness = witness;

      // Satisfies all BIP-322 strict rules (0xab is data, not an opcode!) -> must NOT be Invalid.
      let (v, kernel) = check_full(&address, &message, &tx, true, "Tapscript pushed 0xab data");
      prop_assert!(kernel.is_ok(), "kernel rejected Tapscript pushed 0xab data: {kernel:?}");
      prop_assert!(!v.is_invalid(), "pushed 0xab data was falsely rejected as Invalid: {v:?}");
    }

    // 5. Byte 0xab (OP_CODESEPARATOR) inside PUSHED DATA in P2WSH:
    // `<0xab 0xab> OP_DROP <pk> OP_CHECKSIG`
    {
      let data_with_codesep = PushBytesBuf::try_from(vec![OP_CODESEPARATOR.to_u8(); 4]).unwrap();
      let witness_script = Builder::new()
        .push_slice(data_with_codesep)
        .push_opcode(OP_DROP)
        .push_key(&pubkey)
        .push_opcode(OP_CHECKSIG)
        .into_script();
      let address = Address::p2wsh(&witness_script, Network::Bitcoin);
      let (to_spend, mut tx) = build_unsigned_to_sign(&address, &message, locks);

      let mut cache = SighashCache::new(&tx);
      let sighash = cache
        .p2wsh_signature_hash(0, &witness_script, to_spend.output[0].value, EcdsaSighashType::All)
        .unwrap();
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);

      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(witness_script.as_bytes());
      tx.input[0].witness = witness;

      let (v, kernel) = check_full(&address, &message, &tx, true, "P2WSH pushed 0xab data");
      prop_assert!(kernel.is_ok(), "kernel rejected P2WSH pushed 0xab data: {kernel:?}");
      prop_assert!(!v.is_invalid(), "P2WSH pushed 0xab data was falsely rejected as Invalid: {v:?}");
    }
  }

  /// Mutating `nLockTime`, `nSequence`, and `version` (0, 1, 2, 3):
  /// - un-resigned locktime/sequence mutations fail both kernel and bip322,
  /// - re-signed version 0 & 2 pass both as Valid,
  /// - re-signed version 1 & 3 pass kernel and return Inconclusive in bip322.
  #[test]
  fn mutation_locktime_sequence_and_version(
    spend_type in arb_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let target = SpendTarget::from_seed(spend_type, seed);
    let valid_tx = build_valid_full(&target, &message, locks);

    // 1. Mutate nLockTime without re-signing
    {
      let mut tx = valid_tx.clone();
      tx.lock_time = LockTime::from_consensus(tx.lock_time.to_consensus_u32().wrapping_add(1));
      let (v, kernel) = check_full(&target.address, &message, &tx, false, "mutated nLockTime un-resigned");
      prop_assert!(!kernel.is_ok());
      prop_assert!(v.is_invalid(), "mutated nLockTime must be Invalid, got {v:?}");
    }

    // 2. Mutate nSequence without re-signing
    {
      let mut tx = valid_tx.clone();
      tx.input[0].sequence = Sequence(tx.input[0].sequence.0.wrapping_add(1));
      let (v, kernel) = check_full(&target.address, &message, &tx, false, "mutated nSequence un-resigned");
      prop_assert!(!kernel.is_ok());
      prop_assert!(v.is_invalid(), "mutated nSequence must be Invalid, got {v:?}");
    }

    // 3. Re-sign with transaction versions 0, 1, 2, 3
    let to_spend = create_to_spend(&target.address, &message);
    for ver in [0i32, 1, 2, 3] {
      let mut tx = valid_tx.clone();
      tx.version = Version(ver);
      sign_input_with_options(&mut tx, 0, &to_spend.output, &target, &SigningOptions::default());

      let (v, kernel) = check_full(
        &target.address,
        &message,
        &tx,
        true,
        &format!("re-signed version={ver} {spend_type:?}"),
      );
      prop_assert!(kernel.is_ok(), "kernel rejected valid version={ver}: {kernel:?}");
      if matches!(ver, 0 | 2) {
        prop_assert!(
          matches!(v, Verification::Valid { time, age } if time == locks.lock_time && age == locks.sequence),
          "version={ver} should be Valid, got {v:?}"
        );
      } else {
        prop_assert!(
          v.is_inconclusive(),
          "version={ver} should be Inconclusive, got {v:?}"
        );
      }
    }
  }

  /// Trailing bytes appended to encoded simple, full, and PoF proofs must always be rejected.
  #[test]
  fn mutation_trailing_bytes(
    spend_type in arb_spend_type(),
    seed in any::<u64>(),
    message in arb_message(),
    locks in arb_lock_params(),
    trailing in prop::collection::vec(any::<u8>(), 1..=16),
  ) {
    let target = SpendTarget::from_seed(spend_type, seed);

    // 1. Full proof with trailing bytes
    let valid_tx = build_valid_full(&target, &message, locks);
    let mut full_bytes = encode::serialize(&valid_tx);
    full_bytes.extend_from_slice(&trailing);
    let full_enc = format!("{FULL_SIGNATURE_PREFIX}{}", general_purpose::STANDARD.encode(&full_bytes));
    let v_full = verify_full(&target.address, &message, &full_enc);
    prop_assert!(v_full.is_invalid(), "full proof with trailing bytes should be Invalid, got {v_full:?}");

    // 2. Simple proof with trailing bytes (when native segwit)
    if spend_type.supports_simple() {
      let valid_witness = build_valid_simple(&target, &message);
      let mut smp_bytes = encode::serialize(&valid_witness);
      smp_bytes.extend_from_slice(&trailing);
      let smp_enc = format!("{SIMPLE_SIGNATURE_PREFIX}{}", general_purpose::STANDARD.encode(&smp_bytes));
      let v_smp = verify_simple(&target.address, &message, &smp_enc);
      prop_assert!(v_smp.is_invalid(), "simple proof with trailing bytes should be Invalid, got {v_smp:?}");
    }

    // 3. PoF proof with trailing bytes
    let extra = SpendTarget::from_seed(SpendType::P2wpkhCompressed, seed.wrapping_add(55));
    let pof = build_valid_pof(&target, &message, &[(extra, Amount::from_sat(10_000))], locks, seed);
    let mut pof_bytes = pof.psbt.serialize();
    pof_bytes.extend_from_slice(&trailing);
    let pof_enc = format!("{POF_SIGNATURE_PREFIX}{}", general_purpose::STANDARD.encode(&pof_bytes));
    let v_pof = verify_pof(&target.address, &message, &pof_enc);
    prop_assert!(v_pof.is_invalid(), "PoF proof with trailing bytes should be Invalid, got {v_pof:?}");
  }

  /// Conflicting PoF UTXO fields, invalid message metadata, duplicate/null outpoints,
  /// and mutated output structure — all checked against bitcoinkernel + encoded parity.
  #[test]
  fn mutation_pof_conflicting_utxo_and_structure(
    challenge_type in arb_spend_type(),
    extra_type in arb_spend_type(),
    seed in any::<u64>(),
    amount in arb_amount(),
    message in arb_message(),
    locks in arb_lock_params(),
  ) {
    let challenge = SpendTarget::from_seed(challenge_type, seed);
    let extra = SpendTarget::from_seed(extra_type, seed.wrapping_add(99));
    let pof = build_valid_pof(&challenge, &message, &[(extra.clone(), amount)], locks, seed);
    let (valid_psbt, prevouts, funding_txs) = (pof.psbt, pof.prevouts, pof.funding_txs);

    // 1. Conflicting witness_utxo vs non_witness_utxo on input 1 (covers both legacy AND segwit!)
    {
      let mut psbt = valid_psbt.clone();
      let mut wrong_utxo = prevouts[1].clone();
      wrong_utxo.value = Amount::from_sat(wrong_utxo.value.to_sat().wrapping_add(1));
      psbt.inputs[1].non_witness_utxo = Some(funding_txs[1].clone());
      psbt.inputs[1].witness_utxo = Some(wrong_utxo);
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF conflicting witness_utxo vs non_witness_utxo");
      prop_assert!(v.is_invalid(), "conflicting UTXO fields must be Invalid, got {v:?}");
    }

    // 2. Legacy input stripped of non_witness_utxo (only witness_utxo provided)
    if !extra_type.is_witness() {
      let mut psbt = valid_psbt.clone();
      psbt.inputs[1].non_witness_utxo = None;
      psbt.inputs[1].witness_utxo = Some(prevouts[1].clone());
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF legacy input missing non_witness_utxo");
      prop_assert!(v.is_invalid(), "legacy PoF input without non_witness_utxo must be Invalid, got {v:?}");
    }

    // 3. Input 0 witness_utxo disagrees with to_spend.output[0]
    {
      let mut psbt = valid_psbt.clone();
      let mut bad_ch = prevouts[0].clone();
      bad_ch.value = Amount::from_sat(1);
      psbt.inputs[0].witness_utxo = Some(bad_ch);
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF input 0 witness_utxo disagrees with to_spend");
      prop_assert!(v.is_invalid(), "disagreeing input 0 UTXO must be Invalid, got {v:?}");
    }

    // 4. PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE disagrees with message, or invalid UTF-8
    {
      let mut psbt = valid_psbt.clone();
      psbt.unknown.insert(
        bitcoin::psbt::raw::Key {
          type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
          key: Vec::new(),
        },
        format!("{message}-mismatch").into_bytes(),
      );
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF mismatched global signed message");
      prop_assert!(v.is_invalid(), "mismatched PSBT message must be Invalid, got {v:?}");

      let mut psbt_utf8 = valid_psbt.clone();
      psbt_utf8.unknown.insert(
        bitcoin::psbt::raw::Key {
          type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
          key: Vec::new(),
        },
        vec![0xFF, 0xFE],
      );
      let (v_utf8, _) = check_pof(&challenge.address, &message, &psbt_utf8, &prevouts, false, "PoF non-UTF8 global signed message");
      prop_assert!(v_utf8.is_invalid(), "non-UTF8 PSBT message must be Invalid, got {v_utf8:?}");
    }

    // 5. Duplicate outpoint in PoF (input 1 reuses input 0's outpoint)
    {
      let mut psbt = valid_psbt.clone();
      psbt.unsigned_tx.input[1].previous_output = psbt.unsigned_tx.input[0].previous_output;
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF duplicate outpoint");
      prop_assert!(v.is_invalid(), "duplicate outpoint must be Invalid, got {v:?}");
    }

    // 6. Null outpoint in PoF
    {
      let mut psbt = valid_psbt.clone();
      psbt.unsigned_tx.input[1].previous_output = OutPoint::null();
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF null outpoint");
      prop_assert!(v.is_invalid(), "null outpoint must be Invalid, got {v:?}");
    }

    // 7. Non-zero OP_RETURN output value
    {
      let mut psbt = valid_psbt.clone();
      psbt.unsigned_tx.output[0].value = Amount::from_sat(1);
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF non-zero output value");
      prop_assert!(v.is_invalid(), "non-zero output value must be Invalid, got {v:?}");
    }

    // 8. Output script is OP_RETURN with extra data instead of bare OP_RETURN
    {
      let mut psbt = valid_psbt.clone();
      psbt.unsigned_tx.output[0].script_pubkey = Builder::new()
        .push_opcode(OP_RETURN)
        .push_int(42)
        .into_script();
      let (v, _) = check_pof(&challenge.address, &message, &psbt, &prevouts, false, "PoF non-bare OP_RETURN output");
      prop_assert!(v.is_invalid(), "non-bare OP_RETURN must be Invalid, got {v:?}");
    }
  }
}

/// Unknown witness versions v2..=v16 are anyone-can-spend under VERIFY_ALL:
/// Full verification must return Inconclusive (never Valid, never Invalid),
/// while Simple is restricted to P2WPKH, P2WSH, and P2TR per BIP-322 and must
/// return Invalid(SimpleFormatUnsupported).
#[test]
fn unknown_witness_versions_are_inconclusive() {
  for ver_num in 2u8..=16u8 {
    let ver = WitnessVersion::try_from(ver_num).unwrap();
    let program = WitnessProgram::new(ver, &[0x42u8; 20]).unwrap();
    let address = Address::from_witness_program(program, Network::Bitcoin);
    let (_to_spend, tx) =
      build_unsigned_to_sign(&address, "future segwit", bip322::LockParams::default());

    let (v, kernel) = check_full(
      &address,
      "future segwit",
      &tx,
      true,
      &format!("unknown witness version v{ver_num}"),
    );
    assert!(
      kernel.is_ok(),
      "kernel rejected unknown witness v{ver_num}: {kernel:?}"
    );
    assert!(
      v.is_inconclusive(),
      "unknown witness v{ver_num} must be Inconclusive, got {v:?}"
    );

    let (v_smp, k_smp) = check_simple(
      &address,
      "future segwit",
      &Witness::new(),
      false,
      &format!("unknown witness version v{ver_num} (simple)"),
    );
    assert!(k_smp.is_ok());
    assert!(
      matches!(
        v_smp,
        Verification::Invalid(bip322::Error::SimpleFormatUnsupported { .. })
      ),
      "unknown witness v{ver_num} simple must be Invalid(SimpleFormatUnsupported), got {v_smp:?}"
    );
  }
}

/// Hybrid ECDSA public keys (0x06 / 0x07): accepted by bitcoinkernel VERIFY_ALL
/// (which omits STRICTENC), must be rejected as Invalid by bip322.
#[test]
fn hybrid_ecdsa_pubkeys_rejected() {
  let secp = Secp256k1::new();
  let mut rng = StdRng::seed_from_u64(0xCAFE_BABE);
  let privkey = gen_privkey(&mut rng, false);
  let mut hybrid_bytes = privkey.inner.public_key(&secp).serialize_uncompressed();
  hybrid_bytes[0] = if hybrid_bytes[64] & 1 == 0 {
    0x06
  } else {
    0x07
  };

  // Hybrid key in P2PKH
  {
    let hash = PubkeyHash::hash(&hybrid_bytes);
    let spk = ScriptBuf::new_p2pkh(&hash);
    let address = Address::from_script(&spk, Network::Bitcoin).unwrap();
    let (to_spend, mut tx) =
      build_unsigned_to_sign(&address, "hybrid p2pkh", bip322::LockParams::default());
    let cache = SighashCache::new(&tx);
    let sighash = cache
      .legacy_signature_hash(
        0,
        &to_spend.output[0].script_pubkey,
        EcdsaSighashType::All.to_u32(),
      )
      .unwrap();
    let msg = Message::from_digest(sighash.to_byte_array());
    let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);
    tx.input[0].script_sig = Builder::new()
      .push_slice(PushBytesBuf::try_from(sig).unwrap())
      .push_slice(PushBytesBuf::try_from(hybrid_bytes.to_vec()).unwrap())
      .into_script();

    let (v, kernel) = check_full(&address, "hybrid p2pkh", &tx, false, "hybrid pubkey P2PKH");
    assert!(
      kernel.is_ok(),
      "kernel should accept hybrid P2PKH under VERIFY_ALL: {kernel:?}"
    );
    assert!(
      v.is_invalid(),
      "bip322 must reject hybrid P2PKH pubkey, got {v:?}"
    );
  }

  // Hybrid key in P2WPKH
  {
    let hash = WPubkeyHash::hash(&hybrid_bytes);
    let spk = ScriptBuf::new_p2wpkh(&hash);
    let address = Address::from_script(&spk, Network::Bitcoin).unwrap();
    let (to_spend, mut tx) =
      build_unsigned_to_sign(&address, "hybrid p2wpkh", bip322::LockParams::default());
    let mut cache = SighashCache::new(&tx);
    let sighash = cache
      .p2wpkh_signature_hash(
        0,
        &to_spend.output[0].script_pubkey,
        Amount::ZERO,
        EcdsaSighashType::All,
      )
      .unwrap();
    let msg = Message::from_digest(sighash.to_byte_array());
    let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);
    tx.input[0].witness = Witness::from_slice(&[sig, hybrid_bytes.to_vec()]);

    let (v, kernel) = check_full(
      &address,
      "hybrid p2wpkh",
      &tx,
      false,
      "hybrid pubkey P2WPKH",
    );
    assert!(
      kernel.is_ok(),
      "kernel should accept hybrid P2WPKH under VERIFY_ALL: {kernel:?}"
    );
    assert!(
      v.is_invalid(),
      "bip322 must reject hybrid P2WPKH pubkey, got {v:?}"
    );
  }
}

/// Simple-format parity for uncompressed P2WPKH and Taproot script-path.
#[test]
fn simple_format_parity_uncompressed_and_tapscript() {
  for spend_type in [
    SpendType::P2wpkhUncompressed,
    SpendType::P2trScriptPath { sibling_leaves: 2 },
  ] {
    let target = SpendTarget::from_seed(spend_type, 12345);
    let witness = build_valid_simple(&target, "parity check");
    let (v, kernel) = check_simple(
      &target.address,
      "parity check",
      &witness,
      true,
      &format!("simple parity {spend_type:?}"),
    );
    assert!(
      kernel.is_ok(),
      "kernel failed for {spend_type:?}: {kernel:?}"
    );
    assert!(v.is_valid(), "bip322 failed for {spend_type:?}: {v:?}");
  }
}

/// Non-minimal pushes (`OP_PUSHDATA1`) inside P2WSH `witness_script` and Tapscript leaves:
/// accepted by bitcoinkernel VERIFY_ALL (without MINIMALDATA), must be Invalid in bip322.
#[test]
fn non_minimal_push_in_witness_script_and_tapscript() {
  let secp = Secp256k1::new();
  let mut rng = StdRng::seed_from_u64(0x1234_5678);
  let privkey = gen_privkey(&mut rng, true);
  let pubkey = privkey.public_key(&secp);

  // 1. P2WSH `<non-minimal OP_PUSHDATA1 pk> OP_CHECKSIG`
  {
    let mut raw = push_bytes_non_minimal(&pubkey.to_bytes());
    raw.push(OP_CHECKSIG.to_u8());
    let witness_script = ScriptBuf::from_bytes(raw);
    let address = Address::p2wsh(&witness_script, Network::Bitcoin);
    let (to_spend, mut tx) =
      build_unsigned_to_sign(&address, "non-minimal p2wsh", bip322::LockParams::default());
    let mut cache = SighashCache::new(&tx);
    let sighash = cache
      .p2wsh_signature_hash(
        0,
        &witness_script,
        to_spend.output[0].value,
        EcdsaSighashType::All,
      )
      .unwrap();
    let msg = Message::from_digest(sighash.to_byte_array());
    let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);
    tx.input[0].witness = Witness::from_slice(&[sig, witness_script.to_bytes()]);

    let (v, kernel) = check_full(
      &address,
      "non-minimal p2wsh",
      &tx,
      false,
      "non-minimal push in P2WSH witness_script",
    );
    assert!(
      kernel.is_ok(),
      "kernel should accept non-minimal P2WSH push under VERIFY_ALL: {kernel:?}"
    );
    assert!(
      v.is_invalid(),
      "bip322 must reject non-minimal P2WSH push, got {v:?}"
    );
  }

  // 2. Tapscript `<non-minimal OP_PUSHDATA1 xonly_pk> OP_CHECKSIG`
  {
    let kp = Keypair::from_secret_key(&secp, &privkey.inner);
    let (xonly, _) = XOnlyPublicKey::from_keypair(&kp);
    let mut raw = push_bytes_non_minimal(&xonly.serialize());
    raw.push(OP_CHECKSIG.to_u8());
    let leaf = ScriptBuf::from_bytes(raw);
    let (address, cb) = build_custom_taproot_leaf(55, leaf.clone(), LeafVersion::TapScript, 0);
    let (to_spend, mut tx) = build_unsigned_to_sign(
      &address,
      "non-minimal tapscript",
      bip322::LockParams::default(),
    );
    let leaf_hash = TapLeafHash::from_script(&leaf, LeafVersion::TapScript);
    let mut cache = SighashCache::new(&tx);
    let sighash = cache
      .taproot_signature_hash(
        0,
        &Prevouts::All(&to_spend.output),
        None,
        Some((leaf_hash, 0xFFFF_FFFF)),
        TapSighashType::Default,
      )
      .unwrap();
    let msg = Message::from_digest(sighash.to_byte_array());
    let sig = schnorr_sign_keypair_encoded(&secp, &msg, &kp, TapSighashType::Default, false);
    tx.input[0].witness = Witness::from_slice(&[sig, leaf.to_bytes(), cb.serialize()]);

    let (v, kernel) = check_full(
      &address,
      "non-minimal tapscript",
      &tx,
      false,
      "non-minimal push in Tapscript leaf",
    );
    assert!(
      kernel.is_ok(),
      "kernel should accept non-minimal Tapscript push under VERIFY_ALL: {kernel:?}"
    );
    assert!(
      v.is_invalid(),
      "bip322 must reject non-minimal Tapscript push, got {v:?}"
    );
  }
}

/// Regression: OP_CSV with negative nVersion (`-1` == `0xFFFF_FFFFu32 >= 2` in Bitcoin Core)
/// passes bitcoinkernel and must return Inconclusive (not Invalid).
#[test]
fn csv_negative_version_is_inconclusive() {
  let secp = Secp256k1::new();
  let mut rng = StdRng::seed_from_u64(0xDEAD_BEEF);
  let privkey = gen_privkey(&mut rng, true);
  let pubkey = privkey.public_key(&secp);
  let witness_script = Builder::new()
    .push_key(&pubkey)
    .push_opcode(OP_CHECKSIGVERIFY)
    .push_int(1)
    .push_opcode(OP_CSV)
    .into_script();
  let address = Address::p2wsh(&witness_script, Network::Bitcoin);
  let locks = bip322::LockParams {
    lock_time: LockTime::ZERO,
    sequence: Sequence(10),
  };
  let (to_spend, mut tx) = build_unsigned_to_sign(&address, "csv negative version", locks);
  tx.version = Version(-1);
  let mut cache = SighashCache::new(&tx);
  let sighash = cache
    .p2wsh_signature_hash(
      0,
      &witness_script,
      to_spend.output[0].value,
      EcdsaSighashType::All,
    )
    .unwrap();
  let msg = Message::from_digest(sighash.to_byte_array());
  let sig = ecdsa_sign_encoded(&secp, &msg, &privkey.inner, EcdsaSighashType::All, false);
  tx.input[0].witness = Witness::from_slice(&[sig, witness_script.to_bytes()]);

  let (v, kernel) = check_full(
    &address,
    "csv negative version",
    &tx,
    true,
    "P2WSH OP_CSV with negative Version(-1)",
  );
  assert!(
    kernel.is_ok(),
    "kernel rejected Version(-1) OP_CSV: {kernel:?}"
  );
  assert!(
    v.is_inconclusive(),
    "Version(-1) OP_CSV must be Inconclusive, got {v:?}"
  );
}

/// Regression: Tapscript `pkh(H)` with a 33-byte unknown BIP-342 public key type
/// passes bitcoinkernel and must return Inconclusive (not Invalid).
#[test]
fn tapscript_pkh_unknown_bip342_key_is_inconclusive() {
  let unknown_key = [0x02u8; 33];
  let pkh = PubkeyHash::hash(&unknown_key);
  let leaf = Builder::new()
    .push_opcode(OP_DUP)
    .push_opcode(OP_HASH160)
    .push_slice(pkh)
    .push_opcode(OP_EQUALVERIFY)
    .push_opcode(OP_CHECKSIG)
    .into_script();
  let (address, cb) = build_custom_taproot_leaf(99, leaf.clone(), LeafVersion::TapScript, 0);
  let (_to_spend, mut tx) = build_unsigned_to_sign(
    &address,
    "tapscript pkh unknown key",
    bip322::LockParams::default(),
  );
  tx.input[0].witness = Witness::from_slice(&[
    vec![0x01u8; 64],
    unknown_key.to_vec(),
    leaf.to_bytes(),
    cb.serialize(),
  ]);

  let (v, kernel) = check_full(
    &address,
    "tapscript pkh unknown key",
    &tx,
    true,
    "Tapscript pkh with 33-byte unknown BIP-342 key",
  );
  assert!(
    kernel.is_ok(),
    "kernel rejected Tapscript pkh unknown key: {kernel:?}"
  );
  assert!(
    v.is_inconclusive(),
    "Tapscript pkh unknown key must be Inconclusive, got {v:?}"
  );
}
