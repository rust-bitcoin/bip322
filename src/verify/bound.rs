//! Proof data bound to the output it spends.
//!
//! Every type here keeps its fields private, so the only way to obtain one is
//! through a constructor that checks the proof data against trusted context:
//! the spent scriptPubKey, a script it commits to, or the Taproot output key.
//! Signature verification only accepts these types, so proof data that was
//! never checked against the address cannot reach it.

use {
  super::*,
  bitcoin::{
    secp256k1::ecdsa,
    taproot::{ControlBlock, LeafVersion},
    PubkeyHash, WPubkeyHash,
  },
};

/// A script the spent output commits to: a P2SH redeem script or a P2WSH
/// witness script.
#[derive(Clone, Copy)]
pub(crate) struct CommittedScript<'a>(&'a Script);

impl<'a> CommittedScript<'a> {
  /// `redeem_script`, if `script_pubkey` is its P2SH output.
  pub(crate) fn p2sh(script_pubkey: &Script, redeem_script: &'a Script) -> Option<Self> {
    (script_pubkey.as_bytes() == ScriptBuf::new_p2sh(&redeem_script.script_hash()).as_bytes())
      .then_some(Self(redeem_script))
  }

  /// `witness_script`, if `program` is its P2WSH witness program.
  pub(crate) fn p2wsh(program: &[u8], witness_script: &'a Script) -> Option<Self> {
    (witness_script.wscript_hash().as_byte_array() == program).then_some(Self(witness_script))
  }

  pub(crate) fn script(self) -> &'a Script {
    self.0
  }

  /// The threshold and keys of an `m <keys> n CHECKMULTISIG` script. The keys
  /// are bound because the script that names them is.
  pub(crate) fn multisig(self) -> Option<(usize, Vec<BoundPublicKey>)> {
    let (required, keys) = parse_multisig(self.0).ok()?;
    Some((required, keys.into_iter().map(BoundPublicKey).collect()))
  }
}

/// A public key bound to the spent output: it hashes to the output's key
/// hash, or a committed script names it.
#[derive(Clone, Copy)]
pub(crate) struct BoundPublicKey(PublicKey);

impl BoundPublicKey {
  /// The key `bytes` encode, if it hashes to the P2WPKH program `hash`.
  ///
  /// BIP-322 enforces `STRICTENC` (which rejects hybrid keys) rather than
  /// `WITNESS_PUBKEYTYPE`, so uncompressed keys are accepted in verification
  /// to match Bitcoin consensus and the official BIP-322 test vectors.
  pub(crate) fn p2wpkh(hash: &WPubkeyHash, bytes: &[u8]) -> Result<Self> {
    let key = PublicKey::from_slice(bytes).map_err(|_| Error::InvalidPublicKey)?;

    if WPubkeyHash::hash(bytes) != *hash {
      return Err(Error::PublicKeyMismatch);
    }

    Ok(Self(key))
  }

  /// The key `bytes` encode, if it hashes to the P2PKH key hash `hash`.
  pub(crate) fn p2pkh(hash: &PubkeyHash, bytes: &[u8]) -> Result<Self> {
    let key = PublicKey::from_slice(bytes).map_err(|_| Error::InvalidPublicKey)?;

    if key.pubkey_hash() != *hash {
      return Err(Error::PublicKeyMismatch);
    }

    Ok(Self(key))
  }

  /// Whether `signature` signs `sighash` under this key.
  pub(crate) fn verifies(&self, sighash: &Message, signature: &ecdsa::Signature) -> bool {
    Secp256k1::verification_only()
      .verify_ecdsa(sighash, signature, &self.0.inner)
      .is_ok()
  }
}

/// An x-only public key bound to the spent Taproot output: either the output
/// key from its scriptPubKey or a key named by a committed tapscript leaf.
#[derive(Clone, Copy)]
pub(crate) struct BoundXOnlyKey(XOnlyPublicKey);

impl BoundXOnlyKey {
  /// The output key of a P2TR `script_pubkey`.
  pub(crate) fn p2tr(script_pubkey: &Script) -> Result<Self> {
    if !script_pubkey.is_p2tr() {
      return Err(Error::ToSignInvalid);
    }

    XOnlyPublicKey::from_slice(&script_pubkey.as_bytes()[2..])
      .map(Self)
      .map_err(|_| Error::InvalidPublicKey)
  }

  /// Verifies that `signature` signs `sighash` under this key.
  pub(crate) fn verify(&self, sighash: &Message, signature: &Signature) -> Result<()> {
    Secp256k1::verification_only()
      .verify_schnorr(signature, sighash, &self.0)
      .context(error::SignatureInvalid)
  }
}

/// The key push of a committed `<key> OP_CHECKSIG` tapscript leaf.
pub(crate) enum TapscriptKey {
  /// The key push exceeds `MAX_SCRIPT_ELEMENT_SIZE`.
  Oversized,
  /// An empty key push (`OP_0 OP_CHECKSIG`), which always fails consensus.
  Empty,
  /// A non-empty key of length other than 32, reserved for BIP-342 upgrades.
  Unknown,
  /// A 32-byte key from the committed leaf, validated as an x-only public key.
  Known(Result<BoundXOnlyKey>),
}

/// A Taproot script-path leaf as the witness presents it: the control block,
/// the leaf script, and the number of initial stack items below them. Nothing
/// here is checked against the output key yet.
pub(crate) struct TapLeaf<'a> {
  control: ControlBlock,
  script: &'a Script,
  stack_len: usize,
}

impl<'a> TapLeaf<'a> {
  pub(crate) fn new(control: ControlBlock, script: &'a Script, stack_len: usize) -> Self {
    Self {
      control,
      script,
      stack_len,
    }
  }

  /// The number of initial stack items.
  pub(crate) fn stack_len(&self) -> usize {
    self.stack_len
  }

  /// The leaf script, if the control block claims it is an executable
  /// tapscript (version `0xc0` without `OP_SUCCESSx`). The claim is not
  /// committed to, so it may only feed required-rule scans, which can reject a
  /// proof but never accept one.
  pub(crate) fn claimed_tapscript(&self) -> Option<&'a Script> {
    (self.control.leaf_version == LeafVersion::TapScript && !contains_op_success(self.script))
      .then_some(self.script)
  }

  /// The leaf, if the control block commits `output_key` to it.
  pub(crate) fn commit(&self, output_key: BoundXOnlyKey) -> Option<CommittedLeaf<'a>> {
    self
      .control
      .verify_taproot_commitment(&Secp256k1::verification_only(), output_key.0, self.script)
      .then_some(CommittedLeaf {
        version: self.control.leaf_version,
        script: self.script,
      })
  }
}

/// A Taproot leaf the output key commits to.
#[derive(Clone, Copy)]
pub(crate) struct CommittedLeaf<'a> {
  version: LeafVersion,
  script: &'a Script,
}

impl<'a> CommittedLeaf<'a> {
  pub(crate) fn version(self) -> LeafVersion {
    self.version
  }

  pub(crate) fn script(self) -> &'a Script {
    self.script
  }

  /// The key push of a `<key> OP_CHECKSIG` tapscript leaf, if `self` is a
  /// BIP-342 tapscript matching that template. Any 32-byte key is bound
  /// because the leaf naming it is.
  pub(crate) fn checksig_key(self) -> Option<TapscriptKey> {
    if self.version != LeafVersion::TapScript {
      return None;
    }

    let mut instructions = self.script.instructions_minimal();
    let (
      Some(Ok(Instruction::PushBytes(key))),
      Some(Ok(Instruction::Op(opcodes::all::OP_CHECKSIG))),
      None,
    ) = (
      instructions.next(),
      instructions.next(),
      instructions.next(),
    )
    else {
      return None;
    };

    Some(match key.len() {
      len if len > MAX_SCRIPT_ELEMENT_SIZE => TapscriptKey::Oversized,
      0 => TapscriptKey::Empty,
      32 => TapscriptKey::Known(
        XOnlyPublicKey::from_slice(key.as_bytes())
          .map(BoundXOnlyKey)
          .map_err(|_| Error::InvalidPublicKey),
      ),
      _ => TapscriptKey::Unknown,
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use bitcoin::taproot::TaprootBuilder;

  #[test]
  fn committed_leaf_checksig_key_rejects_unknown_leaf_version() {
    let secp = Secp256k1::new();
    let keypair = Keypair::from_seckey_slice(&secp, &[1; 32]).unwrap();
    let (internal_key, _) = XOnlyPublicKey::from_keypair(&keypair);
    let script = ScriptBuf::builder()
      .push_x_only_key(&internal_key)
      .push_opcode(opcodes::all::OP_CHECKSIG)
      .into_script();
    let unknown_version = LeafVersion::from_consensus(0xc2).unwrap();
    let spend_info = TaprootBuilder::new()
      .add_leaf_with_ver(0, script.clone(), unknown_version)
      .unwrap()
      .finalize(&secp, internal_key)
      .unwrap();
    let output_key =
      BoundXOnlyKey::p2tr(&ScriptBuf::new_p2tr_tweaked(spend_info.output_key())).unwrap();
    let control = spend_info
      .control_block(&(script.clone(), unknown_version))
      .unwrap();
    let committed = TapLeaf::new(control, &script, 1)
      .commit(output_key)
      .unwrap();

    assert!(committed.checksig_key().is_none());
  }
}
