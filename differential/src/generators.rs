//! Structure-aware victim and attacker generators for BIP-322 differential testing.
//!
//! Every generator holds real secp256k1 private keys and produces real ECDSA / Schnorr
//! signatures so generated proofs cross the cryptographic verification gate rather than
//! failing trivially at parsing.

use bip322::{create_to_spend, LockParams, PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE};
use bitcoin::absolute::LockTime;
use bitcoin::hashes::Hash;
use bitcoin::key::{Keypair, Secp256k1, TapTweak, TweakedKeypair};
use bitcoin::opcodes::all::{OP_CHECKMULTISIG, OP_CHECKSIG, OP_PUSHDATA1, OP_RETURN};
use bitcoin::psbt::Psbt;
use bitcoin::script::{Builder, PushBytesBuf};
use bitcoin::secp256k1::{ecdsa, Message, SecretKey, XOnlyPublicKey};
use bitcoin::sighash::{Annex, EcdsaSighashType, Prevouts, SighashCache, TapSighashType};
use bitcoin::taproot::{ControlBlock, LeafVersion, TapLeafHash, TaprootBuilder, TaprootSpendInfo};
use bitcoin::transaction::Version;
use bitcoin::{
  Address, Amount, Network, OutPoint, PrivateKey, PublicKey, Script, ScriptBuf, Sequence,
  Transaction, TxIn, TxOut, Witness,
};
use proptest::prelude::*;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

/// secp256k1 group order `N` in big-endian bytes, used to construct valid high-S ECDSA signatures.
const SECP256K1_ORDER: [u8; 32] = [
  0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE,
  0xBA, 0xAE, 0xDC, 0xE6, 0xAF, 0x48, 0xA0, 0x3B, 0xBF, 0xD2, 0x5E, 0x8C, 0xD0, 0x36, 0x41, 0x41,
];

/// All spend types supported by the differential test suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendType {
  P2pkh,
  P2wpkhCompressed,
  P2wpkhUncompressed,
  P2shP2wpkh,
  P2shMultisig { m: u8, n: u8 },
  P2wshMultisig { m: u8, n: u8 },
  P2shP2wshMultisig { m: u8, n: u8 },
  P2trKeyPath,
  P2trScriptPath { sibling_leaves: u8 },
}

impl SpendType {
  pub fn is_witness(self) -> bool {
    !matches!(self, SpendType::P2pkh | SpendType::P2shMultisig { .. })
  }

  pub fn supports_simple(self) -> bool {
    matches!(
      self,
      SpendType::P2wpkhCompressed
        | SpendType::P2wpkhUncompressed
        | SpendType::P2wshMultisig { .. }
        | SpendType::P2trKeyPath
        | SpendType::P2trScriptPath { .. }
    )
  }

  pub fn is_ecdsa(self) -> bool {
    !matches!(
      self,
      SpendType::P2trKeyPath | SpendType::P2trScriptPath { .. }
    )
  }

  pub fn is_taproot(self) -> bool {
    matches!(
      self,
      SpendType::P2trKeyPath | SpendType::P2trScriptPath { .. }
    )
  }

  pub fn is_multisig(self) -> bool {
    matches!(
      self,
      SpendType::P2shMultisig { .. }
        | SpendType::P2wshMultisig { .. }
        | SpendType::P2shP2wshMultisig { .. }
    )
  }

  pub fn threshold(self) -> u8 {
    match self {
      SpendType::P2shMultisig { m, .. }
      | SpendType::P2wshMultisig { m, .. }
      | SpendType::P2shP2wshMultisig { m, .. } => m,
      _ => 1,
    }
  }
}

/// Taproot script-path metadata for a generated target.
#[derive(Debug, Clone)]
pub struct TaprootScriptInfo {
  pub internal_keypair: Keypair,
  pub leaf_keypair: Keypair,
  pub leaf_script: ScriptBuf,
  pub leaf_version: LeafVersion,
  pub control_block: ControlBlock,
  pub spend_info: TaprootSpendInfo,
}

/// A concrete address / scriptPubKey together with the real private keys and scripts
/// required to spend it.
#[derive(Debug, Clone)]
pub struct SpendTarget {
  pub spend_type: SpendType,
  pub address: Address,
  pub script_pubkey: ScriptBuf,
  /// All `n` keys for multisig, `[key]` for single-sig / P2TR key-path,
  /// or `[leaf_privkey]` for P2TR script-path.
  pub keys: Vec<PrivateKey>,
  /// P2SH redeem script (for bare P2SH, P2SH-P2WPKH, P2SH-P2WSH).
  pub redeem_script: Option<ScriptBuf>,
  /// P2WSH witness script (for native P2WSH and P2SH-P2WSH).
  pub witness_script: Option<ScriptBuf>,
  /// Taproot script-path spend info (for `P2trScriptPath`).
  pub taproot_script: Option<TaprootScriptInfo>,
}

impl SpendTarget {
  /// Deterministically derives a `SpendTarget` with real secp256k1 keys from `seed`.
  pub fn from_seed(spend_type: SpendType, seed: u64) -> Self {
    let secp = Secp256k1::new();
    let mut rng = StdRng::seed_from_u64(seed);

    match spend_type {
      SpendType::P2pkh => {
        let key = gen_privkey(&mut rng, true);
        let pubkey = key.public_key(&secp);
        let address = Address::p2pkh(pubkey, Network::Bitcoin);
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys: vec![key],
          redeem_script: None,
          witness_script: None,
          taproot_script: None,
        }
      }
      SpendType::P2wpkhCompressed => {
        let key = gen_privkey(&mut rng, true);
        let pubkey = key.public_key(&secp);
        let wpubkey = bitcoin::CompressedPublicKey::try_from(pubkey).unwrap();
        let address = Address::p2wpkh(&wpubkey, Network::Bitcoin);
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys: vec![key],
          redeem_script: None,
          witness_script: None,
          taproot_script: None,
        }
      }
      SpendType::P2wpkhUncompressed => {
        let key = gen_privkey(&mut rng, false);
        let pubkey = key.public_key(&secp);
        let hash = bitcoin::WPubkeyHash::from_slice(&pubkey.pubkey_hash()[..]).unwrap();
        let script_pubkey = ScriptBuf::new_p2wpkh(&hash);
        let address = Address::from_script(&script_pubkey, Network::Bitcoin).unwrap();
        Self {
          spend_type,
          address,
          script_pubkey,
          keys: vec![key],
          redeem_script: None,
          witness_script: None,
          taproot_script: None,
        }
      }
      SpendType::P2shP2wpkh => {
        let key = gen_privkey(&mut rng, true);
        let pubkey = key.public_key(&secp);
        let wpubkey = bitcoin::CompressedPublicKey::try_from(pubkey).unwrap();
        let redeem = ScriptBuf::new_p2wpkh(&wpubkey.wpubkey_hash());
        let address = Address::p2sh(&redeem, Network::Bitcoin).unwrap();
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys: vec![key],
          redeem_script: Some(redeem),
          witness_script: None,
          taproot_script: None,
        }
      }
      SpendType::P2shMultisig { m, n } => {
        let keys: Vec<PrivateKey> = (0..n).map(|_| gen_privkey(&mut rng, true)).collect();
        let pubkeys: Vec<PublicKey> = keys.iter().map(|k| k.public_key(&secp)).collect();
        let redeem = build_multisig_script(m, &pubkeys);
        let address = Address::p2sh(&redeem, Network::Bitcoin).unwrap();
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys,
          redeem_script: Some(redeem),
          witness_script: None,
          taproot_script: None,
        }
      }
      SpendType::P2wshMultisig { m, n } => {
        let keys: Vec<PrivateKey> = (0..n).map(|_| gen_privkey(&mut rng, true)).collect();
        let pubkeys: Vec<PublicKey> = keys.iter().map(|k| k.public_key(&secp)).collect();
        let witness_script = build_multisig_script(m, &pubkeys);
        let address = Address::p2wsh(&witness_script, Network::Bitcoin);
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys,
          redeem_script: None,
          witness_script: Some(witness_script),
          taproot_script: None,
        }
      }
      SpendType::P2shP2wshMultisig { m, n } => {
        let keys: Vec<PrivateKey> = (0..n).map(|_| gen_privkey(&mut rng, true)).collect();
        let pubkeys: Vec<PublicKey> = keys.iter().map(|k| k.public_key(&secp)).collect();
        let witness_script = build_multisig_script(m, &pubkeys);
        let redeem = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
        let address = Address::p2sh(&redeem, Network::Bitcoin).unwrap();
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys,
          redeem_script: Some(redeem),
          witness_script: Some(witness_script),
          taproot_script: None,
        }
      }
      SpendType::P2trKeyPath => {
        let key = gen_privkey(&mut rng, true);
        let keypair = Keypair::from_secret_key(&secp, &key.inner);
        let (xonly, _) = XOnlyPublicKey::from_keypair(&keypair);
        let address = Address::p2tr(&secp, xonly, None, Network::Bitcoin);
        Self {
          spend_type,
          script_pubkey: address.script_pubkey(),
          address,
          keys: vec![key],
          redeem_script: None,
          witness_script: None,
          taproot_script: None,
        }
      }
      SpendType::P2trScriptPath { sibling_leaves } => {
        let internal_key = gen_privkey(&mut rng, true);
        let internal_keypair = Keypair::from_secret_key(&secp, &internal_key.inner);
        let (internal_xonly, _) = XOnlyPublicKey::from_keypair(&internal_keypair);

        let leaf_priv = gen_privkey(&mut rng, true);
        let leaf_keypair = Keypair::from_secret_key(&secp, &leaf_priv.inner);
        let (leaf_xonly, _) = XOnlyPublicKey::from_keypair(&leaf_keypair);
        let leaf_script = build_tapscript_single_key(&leaf_xonly);

        let spend_info = build_taproot_tree(
          &secp,
          internal_xonly,
          leaf_script.clone(),
          LeafVersion::TapScript,
          sibling_leaves,
          &mut rng,
        );
        let control_block = spend_info
          .control_block(&(leaf_script.clone(), LeafVersion::TapScript))
          .expect("leaf was added to tree");
        let script_pubkey = ScriptBuf::new_p2tr_tweaked(spend_info.output_key());
        let address = Address::from_script(&script_pubkey, Network::Bitcoin).unwrap();

        Self {
          spend_type,
          address,
          script_pubkey,
          keys: vec![leaf_priv],
          redeem_script: None,
          witness_script: None,
          taproot_script: Some(TaprootScriptInfo {
            internal_keypair,
            leaf_keypair,
            leaf_script,
            leaf_version: LeafVersion::TapScript,
            control_block,
            spend_info,
          }),
        }
      }
    }
  }

  /// Returns a valid signing key slice for this target (`m` keys for multisig, 1 otherwise).
  pub fn signing_keys(&self) -> &[PrivateKey] {
    let count = usize::from(self.spend_type.threshold());
    &self.keys[..count]
  }
}

/// Knobs controlling how `sign_input_with_options` crafts signatures and scriptSigs/witnesses.
#[derive(Debug, Clone)]
pub struct SigningOptions {
  pub ecdsa_sighash: EcdsaSighashType,
  pub tap_sighash: TapSighashType,
  /// When true, replaces ECDSA `s` with `N - s` (cryptographically valid, fails LOW_S).
  pub high_s: bool,
  /// When true, appends an explicit `0x00` byte to a Taproot `SIGHASH_DEFAULT` signature.
  pub explicit_tap_default: bool,
  /// Optional Taproot annex bytes (must start with `0x50` per BIP-341).
  pub annex: Option<Vec<u8>>,
  /// Optional `codesep_pos` for BIP-342 tapscript sighash.
  pub codesep_pos: u32,
  /// When true, encodes the first scriptSig push with non-minimal `OP_PUSHDATA1`.
  pub non_minimal_push: bool,
}

impl Default for SigningOptions {
  fn default() -> Self {
    Self {
      ecdsa_sighash: EcdsaSighashType::All,
      tap_sighash: TapSighashType::Default,
      high_s: false,
      explicit_tap_default: false,
      annex: None,
      codesep_pos: 0xFFFF_FFFF,
      non_minimal_push: false,
    }
  }
}

/// Generates a deterministic secp256k1 `PrivateKey` from an RNG.
pub fn gen_privkey(rng: &mut StdRng, compressed: bool) -> PrivateKey {
  loop {
    let bytes: [u8; 32] = rng.random();
    if let Ok(secret_key) = SecretKey::from_slice(&bytes) {
      return PrivateKey {
        compressed,
        network: Network::Bitcoin.into(),
        inner: secret_key,
      };
    }
  }
}

/// Builds a standard bare `m <pk_1> ... <pk_n> n OP_CHECKMULTISIG` script.
pub fn build_multisig_script(m: u8, pubkeys: &[PublicKey]) -> ScriptBuf {
  let mut builder = Builder::new().push_int(i64::from(m));
  for pk in pubkeys {
    builder = builder.push_key(pk);
  }
  builder
    .push_int(pubkeys.len() as i64)
    .push_opcode(OP_CHECKMULTISIG)
    .into_script()
}

/// Builds a `<xonly_key> OP_CHECKSIG` tapscript leaf.
pub fn build_tapscript_single_key(key: &XOnlyPublicKey) -> ScriptBuf {
  Builder::new()
    .push_x_only_key(key)
    .push_opcode(OP_CHECKSIG)
    .into_script()
}

/// Builds a Taproot tree containing `(leaf_script, leaf_version)` plus `sibling_leaves` dummy leaves.
pub fn build_taproot_tree(
  secp: &Secp256k1<bitcoin::secp256k1::All>,
  internal_key: XOnlyPublicKey,
  leaf_script: ScriptBuf,
  leaf_version: LeafVersion,
  sibling_leaves: u8,
  rng: &mut StdRng,
) -> TaprootSpendInfo {
  let mut builder = TaprootBuilder::new();
  if sibling_leaves == 0 {
    builder = builder
      .add_leaf_with_ver(0, leaf_script, leaf_version)
      .unwrap();
  } else {
    let total = 1usize + usize::from(sibling_leaves);
    // Use balanced depths so TaprootBuilder always finalizes cleanly.
    let depths = balanced_depths(total);
    builder = builder
      .add_leaf_with_ver(depths[0], leaf_script, leaf_version)
      .unwrap();
    for &depth in &depths[1..] {
      let dummy_key = gen_privkey(rng, true);
      let kp = Keypair::from_secret_key(secp, &dummy_key.inner);
      let (xonly, _) = XOnlyPublicKey::from_keypair(&kp);
      let dummy_leaf = build_tapscript_single_key(&xonly);
      builder = builder.add_leaf(depth, dummy_leaf).unwrap();
    }
  }
  builder.finalize(secp, internal_key).unwrap()
}

fn balanced_depths(count: usize) -> Vec<u8> {
  match count {
    1 => vec![0],
    2 => vec![1, 1],
    3 => vec![1, 2, 2],
    4 => vec![2, 2, 2, 2],
    _ => unreachable!("sibling_leaves is bounded to 0..=3"),
  }
}

/// Builds a custom Taproot target with an arbitrary leaf script and leaf version,
/// returning `(address, script_pubkey, spend_info, control_block, leaf_keypair)`.
pub fn build_custom_taproot_leaf(
  seed: u64,
  leaf_script: ScriptBuf,
  leaf_version: LeafVersion,
  sibling_leaves: u8,
) -> (Address, ScriptBuf, TaprootSpendInfo, ControlBlock, Keypair) {
  let secp = Secp256k1::new();
  let mut rng = StdRng::seed_from_u64(seed);
  let internal_priv = gen_privkey(&mut rng, true);
  let internal_kp = Keypair::from_secret_key(&secp, &internal_priv.inner);
  let (internal_xonly, _) = XOnlyPublicKey::from_keypair(&internal_kp);
  let leaf_priv = gen_privkey(&mut rng, true);
  let leaf_kp = Keypair::from_secret_key(&secp, &leaf_priv.inner);

  let spend_info = build_taproot_tree(
    &secp,
    internal_xonly,
    leaf_script.clone(),
    leaf_version,
    sibling_leaves,
    &mut rng,
  );
  let control_block = spend_info
    .control_block(&(leaf_script, leaf_version))
    .expect("leaf present in tree");
  let script_pubkey = ScriptBuf::new_p2tr_tweaked(spend_info.output_key());
  let address = Address::from_script(&script_pubkey, Network::Bitcoin).unwrap();
  (address, script_pubkey, spend_info, control_block, leaf_kp)
}

/// Produces a strict DER-encoded ECDSA signature with appended sighash byte.
/// If `high_s` is true, flips `s` to `N - s` so it is cryptographically valid but violates `LOW_S`.
pub fn ecdsa_sign_encoded(
  secp: &Secp256k1<bitcoin::secp256k1::All>,
  msg: &Message,
  seckey: &SecretKey,
  sighash_type: EcdsaSighashType,
  high_s: bool,
) -> Vec<u8> {
  let sig = secp.sign_ecdsa(msg, seckey);
  let mut encoded = if high_s {
    make_high_s_der(&sig)
  } else {
    sig.serialize_der().to_vec()
  };
  encoded.push(sighash_type.to_u32() as u8);
  encoded
}

/// Converts a low-S ECDSA signature `(r, s)` into its valid high-S twin `(r, N - s)` in strict DER.
pub fn make_high_s_der(sig: &ecdsa::Signature) -> Vec<u8> {
  let compact = sig.serialize_compact();
  let mut r = [0u8; 32];
  let mut s = [0u8; 32];
  r.copy_from_slice(&compact[..32]);
  s.copy_from_slice(&compact[32..]);

  let high_s = sub_be256(&SECP256K1_ORDER, &s);
  let r_der = encode_der_int(&r);
  let s_der = encode_der_int(&high_s);

  let mut out = Vec::with_capacity(6 + r_der.len() + s_der.len());
  out.push(0x30);
  out.push((4 + r_der.len() + s_der.len()) as u8);
  out.push(0x02);
  out.push(r_der.len() as u8);
  out.extend_from_slice(&r_der);
  out.push(0x02);
  out.push(s_der.len() as u8);
  out.extend_from_slice(&s_der);
  out
}

fn sub_be256(a: &[u8; 32], b: &[u8; 32]) -> [u8; 32] {
  let mut out = [0u8; 32];
  let mut borrow: i16 = 0;
  for i in (0..32).rev() {
    let diff = i16::from(a[i]) - i16::from(b[i]) - borrow;
    if diff < 0 {
      out[i] = (diff + 256) as u8;
      borrow = 1;
    } else {
      out[i] = diff as u8;
      borrow = 0;
    }
  }
  assert_eq!(borrow, 0, "high-S subtraction underflowed");
  out
}

fn encode_der_int(bytes: &[u8; 32]) -> Vec<u8> {
  let first_nonzero = bytes.iter().position(|&b| b != 0).unwrap_or(31);
  let slice = &bytes[first_nonzero..];
  let mut out = Vec::with_capacity(slice.len() + 1);
  if slice[0] & 0x80 != 0 {
    out.push(0x00);
  }
  out.extend_from_slice(slice);
  out
}

/// Signs a Schnorr message with optional explicit `0x00` default sighash byte.
pub fn schnorr_sign_keypair_encoded(
  secp: &Secp256k1<bitcoin::secp256k1::All>,
  msg: &Message,
  keypair: &Keypair,
  sighash_type: TapSighashType,
  explicit_tap_default: bool,
) -> Vec<u8> {
  let sig = secp.sign_schnorr_no_aux_rand(msg, keypair);
  let mut out = sig.as_ref().to_vec();
  match sighash_type {
    TapSighashType::Default => {
      if explicit_tap_default {
        out.push(0x00);
      }
    }
    other => out.push(other as u8),
  }
  out
}

/// Encodes `data` as a non-minimal `OP_PUSHDATA1 <len> <data>` push (valid when `len <= 255`).
pub fn push_bytes_non_minimal(data: &[u8]) -> Vec<u8> {
  assert!(data.len() <= 255);
  let mut out = Vec::with_capacity(2 + data.len());
  out.push(OP_PUSHDATA1.to_u8());
  out.push(data.len() as u8);
  out.extend_from_slice(data);
  out
}

/// Pushes a single `script` as a minimal scriptSig push (used for nested P2SH-SegWit).
pub fn push_script_bytes(script: &Script) -> ScriptBuf {
  let push = PushBytesBuf::try_from(script.to_bytes()).expect("script fits push bytes");
  Builder::new().push_slice(push).into_script()
}

/// Signs `tx.input[input_index]` for `target` using `target.signing_keys()` and `opts`.
pub fn sign_input_with_options(
  tx: &mut Transaction,
  input_index: usize,
  prevouts: &[TxOut],
  target: &SpendTarget,
  opts: &SigningOptions,
) {
  sign_input_with_custom_keys(
    tx,
    input_index,
    prevouts,
    target,
    target.signing_keys(),
    opts,
  );
}

/// Signs `tx.input[input_index]` using `signing_keys` (which may belong to an attacker,
/// be a below-threshold subset, out of order, or contain duplicates).
pub fn sign_input_with_custom_keys(
  tx: &mut Transaction,
  input_index: usize,
  prevouts: &[TxOut],
  target: &SpendTarget,
  signing_keys: &[PrivateKey],
  opts: &SigningOptions,
) {
  let secp = Secp256k1::new();
  let mut cache = SighashCache::new(&*tx);

  match target.spend_type {
    SpendType::P2pkh => {
      let key = signing_keys[0];
      let pubkey = key.public_key(&secp);
      let script_code = &prevouts[input_index].script_pubkey;
      let sighash = cache
        .legacy_signature_hash(input_index, script_code, opts.ecdsa_sighash.to_u32())
        .expect("legacy sighash");
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = ecdsa_sign_encoded(&secp, &msg, &key.inner, opts.ecdsa_sighash, opts.high_s);

      let script_sig = if opts.non_minimal_push {
        let mut raw = push_bytes_non_minimal(&sig);
        let pk_bytes = pubkey.to_bytes();
        raw.push(pk_bytes.len() as u8);
        raw.extend_from_slice(&pk_bytes);
        ScriptBuf::from_bytes(raw)
      } else {
        Builder::new()
          .push_slice(PushBytesBuf::try_from(sig).unwrap())
          .push_key(&pubkey)
          .into_script()
      };
      tx.input[input_index].script_sig = script_sig;
      tx.input[input_index].witness = Witness::new();
    }
    SpendType::P2wpkhCompressed | SpendType::P2wpkhUncompressed => {
      let key = signing_keys[0];
      let pubkey = key.public_key(&secp);
      let sighash = cache
        .p2wpkh_signature_hash(
          input_index,
          &prevouts[input_index].script_pubkey,
          prevouts[input_index].value,
          opts.ecdsa_sighash,
        )
        .expect("p2wpkh sighash");
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = ecdsa_sign_encoded(&secp, &msg, &key.inner, opts.ecdsa_sighash, opts.high_s);

      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(pubkey.to_bytes());
      tx.input[input_index].script_sig = ScriptBuf::new();
      tx.input[input_index].witness = witness;
    }
    SpendType::P2shP2wpkh => {
      let key = signing_keys[0];
      let pubkey = key.public_key(&secp);
      let redeem = target.redeem_script.as_ref().expect("redeem script");
      let sighash = cache
        .p2wpkh_signature_hash(
          input_index,
          redeem,
          prevouts[input_index].value,
          opts.ecdsa_sighash,
        )
        .expect("p2sh-p2wpkh sighash");
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = ecdsa_sign_encoded(&secp, &msg, &key.inner, opts.ecdsa_sighash, opts.high_s);

      let script_sig = if opts.non_minimal_push {
        ScriptBuf::from_bytes(push_bytes_non_minimal(redeem.as_bytes()))
      } else {
        push_script_bytes(redeem)
      };
      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(pubkey.to_bytes());
      tx.input[input_index].script_sig = script_sig;
      tx.input[input_index].witness = witness;
    }
    SpendType::P2shMultisig { .. } => {
      let redeem = target.redeem_script.as_ref().expect("redeem script");
      let sighash = cache
        .legacy_signature_hash(input_index, redeem, opts.ecdsa_sighash.to_u32())
        .expect("p2sh multisig sighash");
      let msg = Message::from_digest(sighash.to_byte_array());

      let mut raw = Vec::new();
      if opts.non_minimal_push {
        // Non-minimal push for the OP_0 dummy: OP_PUSHDATA1 0x00
        raw.push(OP_PUSHDATA1.to_u8());
        raw.push(0x00);
        for key in signing_keys {
          let sig = ecdsa_sign_encoded(&secp, &msg, &key.inner, opts.ecdsa_sighash, opts.high_s);
          raw.push(sig.len() as u8);
          raw.extend_from_slice(&sig);
        }
        let redeem_push = push_script_bytes(redeem);
        raw.extend_from_slice(redeem_push.as_bytes());
        tx.input[input_index].script_sig = ScriptBuf::from_bytes(raw);
      } else {
        let mut builder = Builder::new().push_int(0);
        for key in signing_keys {
          let sig = ecdsa_sign_encoded(&secp, &msg, &key.inner, opts.ecdsa_sighash, opts.high_s);
          builder = builder.push_slice(PushBytesBuf::try_from(sig).unwrap());
        }
        builder = builder.push_slice(PushBytesBuf::try_from(redeem.to_bytes()).unwrap());
        tx.input[input_index].script_sig = builder.into_script();
      }
      tx.input[input_index].witness = Witness::new();
    }
    SpendType::P2wshMultisig { .. } | SpendType::P2shP2wshMultisig { .. } => {
      let witness_script = target.witness_script.as_ref().expect("witness script");
      let sighash = cache
        .p2wsh_signature_hash(
          input_index,
          witness_script,
          prevouts[input_index].value,
          opts.ecdsa_sighash,
        )
        .expect("p2wsh multisig sighash");
      let msg = Message::from_digest(sighash.to_byte_array());

      let mut witness = Witness::new();
      witness.push([]);
      for key in signing_keys {
        let sig = ecdsa_sign_encoded(&secp, &msg, &key.inner, opts.ecdsa_sighash, opts.high_s);
        witness.push(sig);
      }
      witness.push(witness_script.as_bytes());

      tx.input[input_index].script_sig = match &target.redeem_script {
        Some(redeem) if opts.non_minimal_push => {
          ScriptBuf::from_bytes(push_bytes_non_minimal(redeem.as_bytes()))
        }
        Some(redeem) => push_script_bytes(redeem),
        None => ScriptBuf::new(),
      };
      tx.input[input_index].witness = witness;
    }
    SpendType::P2trKeyPath => {
      let key = signing_keys[0];
      let keypair = Keypair::from_secret_key(&secp, &key.inner);
      let tweaked: TweakedKeypair = keypair.tap_tweak(&secp, None);
      let annex = opts
        .annex
        .as_deref()
        .map(|a| Annex::new(a).expect("valid annex starting with 0x50"));

      let sighash = cache
        .taproot_signature_hash(
          input_index,
          &Prevouts::All(prevouts),
          annex,
          None,
          opts.tap_sighash,
        )
        .expect("taproot keypath sighash");
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = schnorr_sign_keypair_encoded(
        &secp,
        &msg,
        &tweaked.to_keypair(),
        opts.tap_sighash,
        opts.explicit_tap_default,
      );

      let mut witness = Witness::new();
      witness.push(sig);
      if let Some(annex_bytes) = &opts.annex {
        witness.push(annex_bytes);
      }
      tx.input[input_index].script_sig = ScriptBuf::new();
      tx.input[input_index].witness = witness;
    }
    SpendType::P2trScriptPath { .. } => {
      let info = target.taproot_script.as_ref().expect("taproot script info");
      let key = signing_keys[0];
      let keypair = Keypair::from_secret_key(&secp, &key.inner);
      let leaf_hash = TapLeafHash::from_script(&info.leaf_script, info.leaf_version);
      let annex = opts
        .annex
        .as_deref()
        .map(|a| Annex::new(a).expect("valid annex starting with 0x50"));

      let sighash = cache
        .taproot_signature_hash(
          input_index,
          &Prevouts::All(prevouts),
          annex,
          Some((leaf_hash, opts.codesep_pos)),
          opts.tap_sighash,
        )
        .expect("taproot scriptpath sighash");
      let msg = Message::from_digest(sighash.to_byte_array());
      let sig = schnorr_sign_keypair_encoded(
        &secp,
        &msg,
        &keypair,
        opts.tap_sighash,
        opts.explicit_tap_default,
      );

      let mut witness = Witness::new();
      witness.push(sig);
      witness.push(info.leaf_script.as_bytes());
      witness.push(info.control_block.serialize());
      if let Some(annex_bytes) = &opts.annex {
        witness.push(annex_bytes);
      }
      tx.input[input_index].script_sig = ScriptBuf::new();
      tx.input[input_index].witness = witness;
    }
  }
}

/// Constructs an unsigned BIP-322 `to_sign` transaction for `(address, message, locks)`.
pub fn build_unsigned_to_sign(
  address: &Address,
  message: &str,
  locks: LockParams,
) -> (Transaction, Transaction) {
  let to_spend = create_to_spend(address, message);
  let to_sign = Transaction {
    version: locks.version(),
    lock_time: locks.lock_time,
    input: vec![TxIn {
      previous_output: OutPoint {
        txid: to_spend.compute_txid(),
        vout: 0,
      },
      script_sig: ScriptBuf::new(),
      sequence: locks.sequence,
      witness: Witness::new(),
    }],
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: Builder::new().push_opcode(OP_RETURN).into_script(),
    }],
  };
  (to_spend, to_sign)
}

/// Builds a genuinely valid BIP-322 full `to_sign` transaction for any `SpendTarget`.
pub fn build_valid_full(target: &SpendTarget, message: &str, locks: LockParams) -> Transaction {
  let (to_spend, mut to_sign) = build_unsigned_to_sign(&target.address, message, locks);
  sign_input_with_options(
    &mut to_sign,
    0,
    &to_spend.output,
    target,
    &SigningOptions::default(),
  );
  to_sign
}

/// Builds a genuinely valid BIP-322 simple `Witness` for a native segwit `SpendTarget`.
pub fn build_valid_simple(target: &SpendTarget, message: &str) -> Witness {
  assert!(
    target.spend_type.supports_simple(),
    "{:?} does not support simple format",
    target.spend_type
  );
  let tx = build_valid_full(target, message, LockParams::default());
  tx.input[0].witness.clone()
}

/// Builds a genuinely valid multi-input Proof-of-Funds PSBT along with its resolved prevouts.
pub fn build_valid_pof(
  challenge: &SpendTarget,
  message: &str,
  extra_targets: &[(SpendTarget, Amount)],
  locks: LockParams,
  seed: u64,
) -> (Psbt, Vec<TxOut>) {
  assert!(!extra_targets.is_empty(), "PoF needs at least 1 extra UTXO");
  let to_spend = create_to_spend(&challenge.address, message);

  let mut inputs = Vec::with_capacity(1 + extra_targets.len());
  let mut prevouts = Vec::with_capacity(1 + extra_targets.len());
  let mut funding_txs: Vec<Option<Transaction>> = Vec::with_capacity(1 + extra_targets.len());

  inputs.push(TxIn {
    previous_output: OutPoint {
      txid: to_spend.compute_txid(),
      vout: 0,
    },
    script_sig: ScriptBuf::new(),
    sequence: locks.sequence,
    witness: Witness::new(),
  });
  prevouts.push(to_spend.output[0].clone());
  funding_txs.push(if challenge.spend_type.is_witness() {
    None
  } else {
    Some(to_spend.clone())
  });

  for (idx, (target, amount)) in extra_targets.iter().enumerate() {
    // Build a unique funding transaction for every extra UTXO so outpoints are never duplicated
    // and legacy inputs have a real matching `non_witness_utxo`.
    let funding_tx = Transaction {
      version: Version(2),
      lock_time: LockTime::from_height((seed as u32 % 500_000) + idx as u32 + 1).unwrap(),
      input: vec![TxIn {
        previous_output: OutPoint::null(),
        script_sig: Builder::new()
          .push_int(i64::try_from(idx + 1).unwrap())
          .push_int(i64::from((seed & 0xFFFF) as u32))
          .into_script(),
        sequence: Sequence::ZERO,
        witness: Witness::new(),
      }],
      output: vec![TxOut {
        value: *amount,
        script_pubkey: target.script_pubkey.clone(),
      }],
    };
    let outpoint = OutPoint {
      txid: funding_tx.compute_txid(),
      vout: 0,
    };
    inputs.push(TxIn {
      previous_output: outpoint,
      script_sig: ScriptBuf::new(),
      sequence: Sequence::ZERO,
      witness: Witness::new(),
    });
    prevouts.push(funding_tx.output[0].clone());
    funding_txs.push(Some(funding_tx));
  }

  let unsigned_tx = Transaction {
    version: locks.version(),
    lock_time: locks.lock_time,
    input: inputs,
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: Builder::new().push_opcode(OP_RETURN).into_script(),
    }],
  };

  let mut signed_tx = unsigned_tx.clone();
  let opts = SigningOptions::default();
  sign_input_with_options(&mut signed_tx, 0, &prevouts, challenge, &opts);
  for (idx, (target, _)) in extra_targets.iter().enumerate() {
    sign_input_with_options(&mut signed_tx, idx + 1, &prevouts, target, &opts);
  }

  let mut psbt = Psbt::from_unsigned_tx(unsigned_tx).expect("unsigned tx");
  psbt.unknown.insert(
    bitcoin::psbt::raw::Key {
      type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
      key: Vec::new(),
    },
    message.as_bytes().to_vec(),
  );

  // Input 0 UTXO & finalized scripts
  if challenge.spend_type.is_witness() {
    psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
  } else {
    psbt.inputs[0].non_witness_utxo = Some(to_spend);
  }
  if !signed_tx.input[0].script_sig.is_empty() {
    psbt.inputs[0].final_script_sig = Some(signed_tx.input[0].script_sig.clone());
  }
  if !signed_tx.input[0].witness.is_empty() {
    psbt.inputs[0].final_script_witness = Some(signed_tx.input[0].witness.clone());
  }

  // Extra inputs UTXO & finalized scripts
  for (idx, (target, _)) in extra_targets.iter().enumerate() {
    let i = idx + 1;
    if target.spend_type.is_witness() {
      psbt.inputs[i].witness_utxo = Some(prevouts[i].clone());
    } else {
      psbt.inputs[i].non_witness_utxo = funding_txs[i].clone();
    }
    if !signed_tx.input[i].script_sig.is_empty() {
      psbt.inputs[i].final_script_sig = Some(signed_tx.input[i].script_sig.clone());
    }
    if !signed_tx.input[i].witness.is_empty() {
      psbt.inputs[i].final_script_witness = Some(signed_tx.input[i].witness.clone());
    }
  }

  (psbt, prevouts)
}

/// Strategy generating any `(m, n)` multisig configuration (`1 <= m <= n <= 3`).
pub fn arb_multisig_params() -> impl Strategy<Value = (u8, u8)> {
  prop_oneof![
    Just((1, 1)),
    Just((1, 2)),
    Just((2, 2)),
    Just((1, 3)),
    Just((2, 3)),
    Just((3, 3)),
  ]
}

/// Strategy generating any of the 9 supported spend types.
pub fn arb_spend_type() -> impl Strategy<Value = SpendType> {
  prop_oneof![
    Just(SpendType::P2pkh),
    Just(SpendType::P2wpkhCompressed),
    Just(SpendType::P2wpkhUncompressed),
    Just(SpendType::P2shP2wpkh),
    arb_multisig_params().prop_map(|(m, n)| SpendType::P2shMultisig { m, n }),
    arb_multisig_params().prop_map(|(m, n)| SpendType::P2wshMultisig { m, n }),
    arb_multisig_params().prop_map(|(m, n)| SpendType::P2shP2wshMultisig { m, n }),
    Just(SpendType::P2trKeyPath),
    (0u8..=3u8).prop_map(|sibling_leaves| SpendType::P2trScriptPath { sibling_leaves }),
  ]
}

/// Strategy generating only ECDSA spend types.
pub fn arb_ecdsa_spend_type() -> impl Strategy<Value = SpendType> {
  prop_oneof![
    Just(SpendType::P2pkh),
    Just(SpendType::P2wpkhCompressed),
    Just(SpendType::P2wpkhUncompressed),
    Just(SpendType::P2shP2wpkh),
    arb_multisig_params().prop_map(|(m, n)| SpendType::P2shMultisig { m, n }),
    arb_multisig_params().prop_map(|(m, n)| SpendType::P2wshMultisig { m, n }),
    arb_multisig_params().prop_map(|(m, n)| SpendType::P2shP2wshMultisig { m, n }),
  ]
}

/// Strategy generating only multisig spend types with `m >= 2` (or `n >= 2`).
pub fn arb_nontrivial_multisig_spend_type() -> impl Strategy<Value = SpendType> {
  let params = prop_oneof![Just((2, 2)), Just((2, 3)), Just((3, 3))];
  prop_oneof![
    params
      .clone()
      .prop_map(|(m, n)| SpendType::P2shMultisig { m, n }),
    params
      .clone()
      .prop_map(|(m, n)| SpendType::P2wshMultisig { m, n }),
    params.prop_map(|(m, n)| SpendType::P2shP2wshMultisig { m, n }),
  ]
}

/// Strategy generating only Taproot spend types.
pub fn arb_taproot_spend_type() -> impl Strategy<Value = SpendType> {
  prop_oneof![
    Just(SpendType::P2trKeyPath),
    (0u8..=3u8).prop_map(|sibling_leaves| SpendType::P2trScriptPath { sibling_leaves }),
  ]
}

/// Strategy generating varied UTF-8 messages (empty, ASCII, Unicode).
pub fn arb_message() -> impl Strategy<Value = String> {
  prop_oneof![
    Just(String::new()),
    Just("Hello World".to_string()),
    Just("UTF-8: öäüéàè 测试文本 😄".to_string()),
    "[a-zA-Z0-9 _\\-.:/]{1,64}",
  ]
}

/// Strategy generating valid BIP-322 `LockParams`.
pub fn arb_lock_params() -> impl Strategy<Value = LockParams> {
  prop_oneof![
    Just(LockParams::default()),
    (0u32..=500_000u32, any::<u32>()).prop_map(|(h, seq)| LockParams {
      lock_time: LockTime::from_consensus(h),
      sequence: Sequence(seq),
    }),
    (500_000_000u32..=1_900_000_000u32, any::<u32>()).prop_map(|(t, seq)| LockParams {
      lock_time: LockTime::from_consensus(t),
      sequence: Sequence(seq),
    }),
  ]
}

/// Strategy generating realistic UTXO amounts in satoshis.
pub fn arb_amount() -> impl Strategy<Value = Amount> {
  prop_oneof![
    Just(Amount::ZERO),
    (546u64..=100_000_000u64).prop_map(Amount::from_sat),
    (100_000_000u64..=21_000_000_000_000u64).prop_map(Amount::from_sat),
  ]
}
