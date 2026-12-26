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
//! - **Xverse** `signMessage` without a `protocol` parameter — and Electrum
//!   or `protocol: "ECDSA"` — produces BIP-137 ECDSA signatures on SegWit
//!   addresses, using recovery flags `35..=38` (P2SH-P2WPKH) or `39..=42`
//!   (P2WPKH), which rust-bitcoin's `MessageSignature` type does not model.
//!
//! Use this module when you explicitly choose to accept those formats.
//! Strict policy checks (such as requiring `Valid` and rejecting
//! `Inconclusive`, or enforcing a Bitcoin network on `address`) are still up
//! to the caller.

use super::*;
use bitcoin::secp256k1::ecdsa::{RecoverableSignature, RecoveryId};

/// Maximum Base64 length accepted for a non-standard P2SH-P2WPKH simple
/// witness. A valid 2-item P2SH-P2WPKH witness is ~107–150 bytes; 1024 bytes
/// of Base64 leaves generous headroom without allocating large buffers.
const MAX_P2SH_SIMPLE_ENCODED_SIZE: usize = 1024;

/// Decodes an unprefixed Base64-encoded non-standard P2SH-P2WPKH simple
/// witness (such as Xverse `signMessage` output with `protocol: "BIP322"` on
/// a `3...` address) and upgrades it to a spec-compliant [`Proof::Full`].
///
/// Explicit BIP-322 prefixes (`smp`, `ful`, `pof`) are rejected with
/// [`Error::SignatureVariantMismatch`] because prefixed signatures follow
/// strict BIP-322 v2.2.0 rules (Xverse emits unprefixed Base64).
///
/// The returned proof formats with the canonical `ful` prefix via
/// `.to_string()`. This performs structural checks only — call
/// [`Proof::verify`] or [`verify_p2sh_simple`] to verify the signature.
pub fn upgrade_p2sh_simple_to_full(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Result<Proof> {
  let witness = decode_p2sh_simple_witness(signature)?;
  upgrade_p2sh_simple_witness_to_full(address, message, &witness)
}

/// Upgrades a decoded non-standard 2-item P2SH-P2WPKH [`Witness`]
/// (`[ecdsa_sig, pubkey]`) into a spec-compliant [`Proof::Full`] transaction.
///
/// Derives the P2WPKH redeem script from the compressed public key in
/// `witness[1]`, checks its P2SH hash against `address`, sets `scriptSig` to
/// push that redeem script, and builds the `to_sign` transaction.
///
/// This performs structural checks only — it does not verify the ECDSA
/// signature. Call [`Proof::verify`] or [`verify_p2sh_simple_witness`] to
/// verify it.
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

  Ok(Proof::Full(to_sign))
}

/// Verifies an unprefixed Base64-encoded non-standard P2SH-P2WPKH simple
/// witness — for example Xverse `signMessage` output with `protocol: "BIP322"`
/// on a `3...` address. Explicit `smp`/`ful`/`pof` prefixes are rejected.
pub fn verify_p2sh_simple(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Verification {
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
  match upgrade_p2sh_simple_witness_to_full(address, &message, witness) {
    Ok(Proof::Full(to_sign)) => verify_transaction(address, message, &to_sign),
    Ok(_) => unreachable!("upgrade_p2sh_simple_witness_to_full always returns Proof::Full"),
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
  let payload = match strip_variant_prefix(signature, "legacy") {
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
/// - `35..=38`: P2SH-P2WPKH (`3...`, used by Xverse default and Electrum)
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
///   BIP-322 variant (no fallback to non-standard formats).
/// - Unprefixed: PSBT magic -> Proof of Funds; 65 bytes with a BIP-137 flag
///   (`27..=42`) -> [`Variant::Legacy`] (via [`verify_bip137_bytes`]); exact
///   `Transaction` -> Full; otherwise witness -> Simple (using
///   [`verify_p2sh_simple_witness`] for 2-item witnesses on P2SH addresses,
///   and strict [`verify_witness`] otherwise).
///
/// Returns `(detected_variant, verdict)`. [`Variant::Legacy`] is reported for
/// all BIP-137 ECDSA signatures (including SegWit flags `35..=42`), and
/// [`Variant::Simple`] is reported for non-standard P2SH simple witnesses.
///
/// For standard-only verification, use [`crate::verify`].
pub fn verify(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> (Variant, Verification) {
  if signature.starts_with(SIMPLE_SIGNATURE_PREFIX)
    || signature.starts_with(FULL_SIGNATURE_PREFIX)
    || signature.starts_with(POF_SIGNATURE_PREFIX)
    || has_base64_psbt_magic(signature)
  {
    return crate::verify(address, message, signature);
  }

  if signature.len() > MAX_ENCODED_SIZE {
    return (Variant::Simple, Verification::Invalid(Error::ToSignInvalid));
  }

  let bytes = match general_purpose::STANDARD.decode(signature) {
    Ok(bytes) => bytes,
    Err(source) => {
      return (
        Variant::Simple,
        Verification::Invalid(Error::SignatureDecode {
          source,
          signature: error::truncate_for_error(signature),
        }),
      );
    }
  };

  if bytes.len() == 65
    && (27..=42).contains(&bytes[0])
    && !verify::preflight::is_exact_witness(&bytes)
  {
    return (
      Variant::Legacy,
      verify_bip137_bytes(address, message, &bytes),
    );
  }

  if bytes.len() <= MAX_ENCODING_SIZE && verify::preflight::is_exact_non_empty_transaction(&bytes) {
    let verdict = match verify::decode::decode_tx_bytes(address, &bytes, signature) {
      Ok(Some(to_sign)) => verify_transaction(address, message, &to_sign),
      Ok(None) => Verification::Inconclusive,
      Err(error) => Verification::Invalid(error),
    };
    return (Variant::Full, verdict);
  }

  if address.script_pubkey().is_p2sh() {
    let verdict = match verify::decode::witness_from_bytes(&bytes) {
      Ok(witness) if witness.len() == 2 => verify_p2sh_simple_witness(address, message, &witness),
      Ok(_) => Verification::Invalid(Error::SimpleFormatUnsupported {
        address: address.to_string(),
      }),
      Err(error) => Verification::Invalid(error),
    };
    return (Variant::Simple, verdict);
  }

  if let Err(error) = require_simple_format(address) {
    return (Variant::Simple, Verification::Invalid(error));
  }

  let verdict = match verify::decode::decode_witness_bytes(address, &bytes) {
    Ok(Some(witness)) => verify_witness(address, message, &witness),
    Ok(None) => Verification::Inconclusive,
    Err(error) => Verification::Invalid(error),
  };
  (Variant::Simple, verdict)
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
  let (recid, compressed) = match flag {
    27..=30 => {
      if !spk.is_p2pkh() {
        return Err(Error::UnsupportedAddress {
          address: address.to_string(),
        });
      }
      (flag - 27, false)
    }
    31..=34 => {
      if !spk.is_p2pkh() {
        return Err(Error::UnsupportedAddress {
          address: address.to_string(),
        });
      }
      (flag - 31, true)
    }
    35..=38 => {
      if !spk.is_p2sh() {
        return Err(Error::UnsupportedAddress {
          address: address.to_string(),
        });
      }
      (flag - 35, true)
    }
    39..=42 => {
      if !spk.is_p2wpkh() {
        return Err(Error::UnsupportedAddress {
          address: address.to_string(),
        });
      }
      (flag - 39, true)
    }
    _ => return Err(Error::InvalidRecoveryFlag { flag }),
  };

  let recovery_id = RecoveryId::from_i32(i32::from(recid))
    .map_err(|err| Error::LegacyRecover { source: err.into() })?;
  let recoverable = RecoverableSignature::from_compact(&signature[1..], recovery_id)
    .map_err(|err| Error::LegacyRecover { source: err.into() })?;

  let msg_hash = signed_msg_hash_bytes(message);
  let msg = Message::from_digest(msg_hash.to_byte_array());
  let pubkey_inner = Secp256k1::verification_only()
    .recover_ecdsa(&msg, &recoverable)
    .map_err(|err| Error::LegacyRecover { source: err.into() })?;

  let pubkey = PublicKey {
    inner: pubkey_inner,
    compressed,
  };

  let derived_spk = match flag {
    27..=34 => ScriptBuf::new_p2pkh(&pubkey.pubkey_hash()),
    35..=38 => {
      let wpk_hash = pubkey
        .wpubkey_hash()
        .context(error::UncompressedPublicKey)?;
      ScriptBuf::new_p2sh(&ScriptBuf::new_p2wpkh(&wpk_hash).script_hash())
    }
    _ => {
      let wpk_hash = pubkey
        .wpubkey_hash()
        .context(error::UncompressedPublicKey)?;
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
  let payload = strip_variant_prefix(signature, "unprefixed")?;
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
