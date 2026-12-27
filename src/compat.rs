//! Opt-in helpers for non-standard wallet message-signing formats.
//!
//! BIP-322 v2.2.0 is strict: simple signatures only work for native SegWit
//! addresses without timelocks, full signatures are full transactions, and
//! legacy (BIP-137) signatures are restricted to P2PKH addresses with recovery
//! flags `27..=34`. The core verifiers ([`crate::verify`],
//! [`crate::verify_simple`], [`crate::verify_full`], [`crate::verify_legacy`])
//! enforce those rules and never fall back to wallet-specific formats.
//!
//! Real-world wallets do not always follow the spec:
//! - **Xverse** `signMessage` with `protocol: "BIP322"` on a P2SH-P2WPKH
//!   (`3...`) payment address returns a bare 2-item witness `[sig, pubkey]`
//!   (missing the redeem script in `scriptSig`) instead of a Full proof.
//! - **Xverse** `signMessage` without a `protocol` parameter — and other
//!   BIP-137 wallets such as Trezor, Sparrow, or `protocol: "ECDSA"` signers —
//!   produces BIP-137 ECDSA signatures on SegWit addresses, using recovery
//!   flags `35..=38` (P2SH-P2WPKH) or `39..=42` (P2WPKH), which
//!   rust-bitcoin's `MessageSignature` type does not model.
//!
//! Use this module when you explicitly choose to accept those formats.
//! Strict policy checks (such as requiring `Valid` and rejecting
//! `Inconclusive`, or enforcing a Bitcoin network on `address` via
//! `Address::from_str(s)?.require_network(network)?` — or using
//! `Address::from_str(s)?.assume_checked()` in network-agnostic verifiers)
//! are still up to the caller.

use super::*;
use bitcoin::secp256k1::ecdsa::{RecoverableSignature, RecoveryId};
use std::fmt;

/// Maximum Base64 length accepted for a non-standard P2SH-P2WPKH simple
/// witness. A valid 2-item P2SH-P2WPKH witness is ~107–150 bytes; 1024 bytes
/// of Base64 (768 decoded bytes) leaves generous headroom without allocating
/// large buffers.
const MAX_P2SH_SIMPLE_ENCODED_SIZE: usize = 1024;
const MAX_P2SH_SIMPLE_DECODED_SIZE: usize = 768;

/// Signature format detected by [`verify`] and [`verify_detailed`], explicitly
/// distinguishing spec-compliant BIP-322 / BIP-137 formats from non-standard
/// wallet compatibility quirks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DetectedVariant {
  /// A spec-compliant BIP-322 (`Simple`, `Full`, `ProofOfFunds`) or BIP-137
  /// P2PKH (`Legacy`, flags `27..=34`) signature.
  Standard(Variant),
  /// Non-standard unprefixed 2-item P2SH-P2WPKH simple witness (e.g. Xverse
  /// `signMessage` with `protocol: "BIP322"` on a `3...` address).
  P2shSimple,
  /// Non-standard BIP-137 ECDSA signature for P2SH-P2WPKH (recovery flags
  /// `35..=38`).
  Bip137P2shP2wpkh,
  /// Non-standard BIP-137 ECDSA signature for P2WPKH (recovery flags
  /// `39..=42`).
  Bip137P2wpkh,
}

impl DetectedVariant {
  /// Whether this signature used a spec-compliant BIP-322 / BIP-137 P2PKH
  /// format rather than a wallet compatibility quirk.
  pub const fn is_strict(self) -> bool {
    matches!(self, DetectedVariant::Standard(_))
  }

  /// The underlying [`Variant`] family (`Simple` for [`Self::P2shSimple`],
  /// `Legacy` for BIP-137 SegWit flags, or the inner variant for
  /// [`Self::Standard`]).
  pub const fn variant(self) -> Variant {
    match self {
      DetectedVariant::Standard(variant) => variant,
      DetectedVariant::P2shSimple => Variant::Simple,
      DetectedVariant::Bip137P2shP2wpkh | DetectedVariant::Bip137P2wpkh => Variant::Legacy,
    }
  }

  /// A short human-readable identifier (`"simple"`, `"full"`, `"pof"`,
  /// `"legacy"`, `"p2sh-simple"`, `"bip137-p2sh-p2wpkh"`, `"bip137-p2wpkh"`).
  pub const fn as_str(self) -> &'static str {
    match self {
      DetectedVariant::Standard(variant) => variant.as_str(),
      DetectedVariant::P2shSimple => "p2sh-simple",
      DetectedVariant::Bip137P2shP2wpkh => "bip137-p2sh-p2wpkh",
      DetectedVariant::Bip137P2wpkh => "bip137-p2wpkh",
    }
  }
}

impl fmt::Display for DetectedVariant {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.as_str())
  }
}

/// Decodes, verifies, and upgrades an unprefixed Base64-encoded non-standard
/// P2SH-P2WPKH simple witness (such as Xverse `signMessage` output with
/// `protocol: "BIP322"` on a `3...` address) into a spec-compliant
/// [`Proof::Full`].
///
/// Explicit BIP-322 prefixes (`smp`, `ful`, `pof`) are rejected with
/// [`Error::SignatureVariantMismatch`] because prefixed signatures follow
/// strict BIP-322 v2.2.0 rules (Xverse emits unprefixed Base64).
///
/// The ECDSA signature is verified against `address` and `message` before
/// returning `Ok(Proof)`, so any returned proof is guaranteed to pass strict
/// [`Proof::verify`]. The returned proof formats with the canonical `ful`
/// prefix via `.to_string()`.
pub fn upgrade_p2sh_simple_to_full(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Result<Proof> {
  if !address.script_pubkey().is_p2sh() {
    return Err(Error::UnsupportedAddress {
      address: address.to_string(),
    });
  }
  let witness = decode_p2sh_simple_witness(signature)?;
  upgrade_p2sh_simple_witness_to_full(address, message, &witness)
}

/// Verifies and upgrades a decoded non-standard 2-item P2SH-P2WPKH [`Witness`]
/// (`[ecdsa_sig, pubkey]`) into a spec-compliant [`Proof::Full`] transaction.
///
/// Derives the P2WPKH redeem script from the compressed public key in
/// `witness[1]`, checks its P2SH hash against `address`, sets `scriptSig` to
/// push that redeem script, builds the `to_sign` transaction, and verifies the
/// ECDSA signature against `address` and `message` before returning `Ok(Proof)`.
pub fn upgrade_p2sh_simple_witness_to_full(
  address: &Address,
  message: impl AsRef<[u8]>,
  witness: &Witness,
) -> Result<Proof> {
  if !address.script_pubkey().is_p2sh() {
    return Err(Error::UnsupportedAddress {
      address: address.to_string(),
    });
  }

  if witness.len() != 2 {
    return Err(Error::InvalidWitness);
  }

  let pubkey = PublicKey::from_slice(&witness[1]).map_err(|_| Error::InvalidPublicKey)?;
  let wpk_hash = pubkey
    .wpubkey_hash()
    .context(error::UncompressedPublicKey)?;
  let redeem_script = ScriptBuf::new_p2wpkh(&wpk_hash);

  if address.script_pubkey() != ScriptBuf::new_p2sh(&redeem_script.script_hash()) {
    return Err(Error::PublicKeyMismatch);
  }

  let script_sig = push_only_script(&redeem_script);
  let to_spend = create_to_spend(address, &message);
  let to_sign = create_to_sign_tx(
    &to_spend,
    script_sig,
    witness.clone(),
    LockParams::default(),
  )?;
  validate_weight(&to_sign)?;

  match verify::verify_transaction_with_to_spend(&to_spend, &to_sign) {
    Verification::Valid { .. } => Ok(Proof::Full(to_sign)),
    Verification::Invalid(error) => Err(error),
    // A Version(0) P2SH-P2WPKH spend is always decided by the dedicated P2WPKH
    // verifier and never returns Inconclusive.
    Verification::Inconclusive => Err(Error::ToSignInvalid),
  }
}

/// Verifies an unprefixed Base64-encoded non-standard P2SH-P2WPKH simple
/// witness — for example Xverse `signMessage` output with `protocol: "BIP322"`
/// on a `3...` address. Explicit `smp`/`ful`/`pof` prefixes are rejected.
pub fn verify_p2sh_simple(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Verification {
  if !address.script_pubkey().is_p2sh() {
    return Verification::Invalid(Error::UnsupportedAddress {
      address: address.to_string(),
    });
  }
  match decode_p2sh_simple_witness(signature) {
    Ok(witness) => verify_p2sh_simple_witness(address, message, &witness),
    Err(error) => Verification::Invalid(error),
  }
}

/// Verifies a decoded non-standard 2-item P2SH-P2WPKH [`Witness`]
/// (`[ecdsa_sig, pubkey]`) against a P2SH address by upgrading it to a Full
/// proof and running strict BIP-322 full verification.
pub fn verify_p2sh_simple_witness(
  address: &Address,
  message: impl AsRef<[u8]>,
  witness: &Witness,
) -> Verification {
  match upgrade_p2sh_simple_witness_to_full(address, message, witness) {
    Ok(_) => Verification::valid(),
    Err(error) => Verification::Invalid(error),
  }
}

/// Verifies a Base64-encoded BIP-137 ECDSA signature across all BIP-137 header
/// flag ranges (`27..=42`, see [`verify_bip137_bytes`]). Useful for Xverse
/// `signMessage` default / `protocol: "ECDSA"` output on payment addresses.
pub fn verify_bip137(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Verification {
  let payload = match strip_variant_prefix(signature, ExpectedPrefix::Legacy) {
    Ok(payload) => payload,
    Err(error) => return Verification::Invalid(error),
  };

  if payload.len() > MAX_LEGACY_ENCODED_SIZE {
    return Verification::Invalid(Error::EncodedSignatureTooLong {
      length: payload.len(),
      max: MAX_LEGACY_ENCODED_SIZE,
    });
  }

  let bytes =
    match general_purpose::STANDARD
      .decode(payload)
      .with_context(|_| error::SignatureDecode {
        signature: error::truncate_for_error(payload),
      }) {
      Ok(bytes) => bytes,
      Err(error) => return Verification::Invalid(error),
    };

  verify_bip137_bytes(address, message, &bytes)
}

/// Verifies a raw 65-byte BIP-137 ECDSA signature across all BIP-137 header
/// flag ranges and their matching address types:
///
/// - `27..=30`: uncompressed P2PKH (`1...`)
/// - `31..=34`: compressed P2PKH (`1...`)
/// - `35..=38`: P2SH-P2WPKH (`3...`, used by Xverse default, Trezor, Sparrow)
/// - `39..=42`: P2WPKH (`bc1q...`)
///
/// The header range must match the address type, and the recovered public key
/// must hash to `address`. Never returns [`Verification::Inconclusive`].
///
/// Implemented directly over `secp256k1` recovery because rust-bitcoin's
/// `MessageSignature` only models `27..=34` and would corrupt flags `35..=42`.
pub fn verify_bip137_bytes(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &[u8],
) -> Verification {
  match verify_bip137_checked(address, message.as_ref(), signature) {
    Ok(()) => Verification::valid(),
    Err(error) => Verification::Invalid(error),
  }
}

/// Auto-detects a signature variant and verifies it, accepting non-standard
/// wallet formats in addition to standard BIP-322 / BIP-137 P2PKH.
///
/// Detection is deterministic by structure and never retries on specific
/// verification errors:
/// - Explicit `smp`, `ful`, `pof` prefixes are verified strictly as that
///   BIP-322 variant ([`DetectedVariant::Standard`], no fallback to
///   non-standard formats).
/// - Unprefixed: PSBT magic -> [`DetectedVariant::Standard`]`(`[`Variant::ProofOfFunds`]`)`;
///   exact consensus `Witness` encodings take precedence ->
///   [`DetectedVariant::P2shSimple`] on P2SH addresses (via
///   [`verify_p2sh_simple_witness`]) and strict [`Variant::Simple`] otherwise;
///   otherwise 65 bytes with a BIP-137 flag -> [`DetectedVariant::Standard`]`(`[`Variant::Legacy`]`)`
///   for `27..=34`, [`DetectedVariant::Bip137P2shP2wpkh`] for `35..=38`, or
///   [`DetectedVariant::Bip137P2wpkh`] for `39..=42`; exact non-empty
///   `Transaction` -> [`DetectedVariant::Standard`]`(`[`Variant::Full`]`)`;
///   everything else -> [`DetectedVariant::Standard`]`(`[`Variant::Simple`]`)`
///   (except bounded 2-item witnesses on P2SH addresses, which report
///   [`DetectedVariant::P2shSimple`]).
///
/// Returns `(detected_variant, verdict)`. Use
/// [`DetectedVariant::is_strict`] to distinguish spec-compliant proofs from
/// wallet quirks, and [`verify_detailed`] to also inspect [`ClaimedUtxo`]s
/// from a valid Proof of Funds without re-decoding the PSBT.
///
/// **Proof of funds & timelock caveats:** `ProofOfFunds` `Valid` verdicts do
/// not verify UTXOs on-chain, and `Full`/`ProofOfFunds` proofs may carry future
/// timelocks. Use [`crate::Verifier`] to disallow `ProofOfFunds` pre-decode,
/// pick individual compat flags, or require unconstrained timelocks.
///
/// For standard-only verification, use [`crate::verify`].
pub fn verify(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> (DetectedVariant, Verification) {
  let report = Verifier::new()
    .allow_compat(true)
    .verify_inner(address, message, signature, false);
  (report.variant, report.verification)
}

/// Like [`verify`], but returns a [`VerifyReport`] that also includes the
/// [`ClaimedUtxo`]s resolved from a valid [`Variant::ProofOfFunds`] signature
/// without re-decoding the PSBT.
///
/// `claimed_utxos` is populated only when the verdict is [`Verification::Valid`]
/// for a proof-of-funds proof, and is empty otherwise.
///
/// For standard-only verification, use [`crate::verify_detailed`].
pub fn verify_detailed(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> VerifyReport<DetectedVariant> {
  Verifier::new()
    .allow_compat(true)
    .verify_inner(address, message, signature, true)
}

/// Bounded 2-item P2SH witness verifier used by [`Verifier`] on unprefixed
/// P2SH inputs: returns `Some(verdict)` only when `bytes` decodes to a bounded
/// 2-item witness (`DetectedVariant::P2shSimple`), and `None` otherwise so
/// non-2-item / oversized / malformed payloads report as
/// `DetectedVariant::Standard(Variant::Simple)` with `SimpleFormatUnsupported`.
pub(crate) fn try_verify_p2sh_simple_bytes(
  address: &Address,
  message: &[u8],
  bytes: &[u8],
) -> Option<Verification> {
  if bytes.len() > MAX_P2SH_SIMPLE_DECODED_SIZE {
    return None;
  }
  match verify::decode::witness_from_bytes(bytes) {
    Ok(witness) if witness.len() == 2 => {
      Some(verify_p2sh_simple_witness(address, message, &witness))
    }
    _ => None,
  }
}

enum Bip137Kind {
  P2pkh { compressed: bool },
  P2shP2wpkh,
  P2wpkh,
}

fn verify_bip137_checked(address: &Address, message: &[u8], signature: &[u8]) -> Result<()> {
  if signature.len() != 65 {
    return Err(Error::SignatureLength {
      length: signature.len(),
      encoded_signature: signature[..signature.len().min(65)].to_vec(),
    });
  }

  let flag = signature[0];
  let spk = address.script_pubkey();
  let (recid, kind) = match flag {
    27..=30 => (flag - 27, Bip137Kind::P2pkh { compressed: false }),
    31..=34 => (flag - 31, Bip137Kind::P2pkh { compressed: true }),
    35..=38 => (flag - 35, Bip137Kind::P2shP2wpkh),
    39..=42 => (flag - 39, Bip137Kind::P2wpkh),
    _ => return Err(Error::InvalidRecoveryFlag { flag }),
  };

  let address_matches_kind = match kind {
    Bip137Kind::P2pkh { .. } => spk.is_p2pkh(),
    Bip137Kind::P2shP2wpkh => spk.is_p2sh(),
    Bip137Kind::P2wpkh => spk.is_p2wpkh(),
  };
  if !address_matches_kind {
    return Err(Error::UnsupportedAddress {
      address: address.to_string(),
    });
  }

  let recovery_id = RecoveryId::from_i32(i32::from(recid))
    .map_err(|err| Error::LegacyRecover { source: err.into() })?;
  let recoverable = RecoverableSignature::from_compact(&signature[1..], recovery_id)
    .map_err(|err| Error::LegacyRecover { source: err.into() })?;

  let msg_hash = signed_msg_hash_bytes(message);
  let msg = Message::from_digest(msg_hash.to_byte_array());
  let pubkey_inner = secp_verify()
    .recover_ecdsa(&msg, &recoverable)
    .map_err(|err| Error::LegacyRecover { source: err.into() })?;

  let derived_spk = match kind {
    Bip137Kind::P2pkh { compressed } => {
      let pubkey = PublicKey {
        inner: pubkey_inner,
        compressed,
      };
      ScriptBuf::new_p2pkh(&pubkey.pubkey_hash())
    }
    Bip137Kind::P2shP2wpkh => {
      let wpk_hash = bitcoin::CompressedPublicKey(pubkey_inner).wpubkey_hash();
      ScriptBuf::new_p2sh(&ScriptBuf::new_p2wpkh(&wpk_hash).script_hash())
    }
    Bip137Kind::P2wpkh => {
      let wpk_hash = bitcoin::CompressedPublicKey(pubkey_inner).wpubkey_hash();
      ScriptBuf::new_p2wpkh(&wpk_hash)
    }
  };

  if derived_spk != spk {
    return Err(Error::PublicKeyMismatch);
  }

  Ok(())
}

fn decode_p2sh_simple_witness(signature: &str) -> Result<Witness> {
  // Reject explicit BIP-322 prefixes (`smp`/`ful`/`pof`): prefixed signatures
  // are governed by strict BIP-322 v2.2.0 (Xverse emits unprefixed Base64).
  let payload = strip_variant_prefix(signature, ExpectedPrefix::Unprefixed)?;
  if payload.len() > MAX_P2SH_SIMPLE_ENCODED_SIZE {
    return Err(Error::EncodedSignatureTooLong {
      length: payload.len(),
      max: MAX_P2SH_SIMPLE_ENCODED_SIZE,
    });
  }
  let bytes = general_purpose::STANDARD
    .decode(payload)
    .with_context(|_| error::SignatureDecode {
      signature: error::truncate_for_error(payload),
    })?;
  verify::decode::witness_from_bytes(&bytes)
}
