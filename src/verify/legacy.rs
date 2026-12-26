use super::*;

/// Verifies a BIP-137 legacy proof from a Base64 string encoding.
///
/// Per BIP-322 v2.2.0, legacy signatures are restricted to P2PKH addresses
/// with recovery flags `27..=34`. Returns [`Verification::Valid`] (with zero
/// time and age) on success and [`Verification::Invalid`] on any failure.
pub fn verify_legacy_encoded(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Verification {
  match decode_legacy_signature(signature) {
    Ok(signature) => verify_legacy(address, message, &signature),
    Err(error) => Verification::Invalid(error),
  }
}

/// Verifies a BIP-137 legacy proof from a typed [`MessageSignature`].
///
/// Per BIP-322 v2.2.0, legacy signatures are restricted to P2PKH addresses.
/// Never returns [`Verification::Inconclusive`].
pub fn verify_legacy(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &MessageSignature,
) -> Verification {
  match verify_legacy_checked(address, message.as_ref(), signature) {
    Ok(()) => Verification::valid(),
    Err(error) => Verification::Invalid(error),
  }
}

fn verify_legacy_checked(
  address: &Address,
  message: &[u8],
  signature: &MessageSignature,
) -> Result<()> {
  if !matches!(address.to_address_data(), AddressData::P2pkh { .. }) {
    return Err(Error::UnsupportedAddress {
      address: address.to_string(),
    });
  }

  let recovered = signature
    .recover_pubkey(
      &Secp256k1::verification_only(),
      signed_msg_hash_bytes(message),
    )
    .context(error::LegacyRecover)?;

  if address.script_pubkey() != ScriptBuf::new_p2pkh(&recovered.pubkey_hash()) {
    return Err(Error::PublicKeyMismatch);
  }

  Ok(())
}

/// Decodes and validates the structure of a Base64-encoded BIP-137 P2PKH
/// signature (65 bytes, recovery flag `27..=34`).
pub(crate) fn decode_legacy_signature(signature: &str) -> Result<MessageSignature> {
  // A BIP-137 signature is always 65 bytes, so anything longer than its
  // Base64 encoding is malformed. Reject it before allocating the decoded
  // buffer.
  if signature.len() > MAX_LEGACY_ENCODED_SIZE {
    return Err(Error::EncodedSignatureTooLong {
      length: signature.len(),
      max: MAX_LEGACY_ENCODED_SIZE,
    });
  }

  let signature_bytes = general_purpose::STANDARD
    .decode(signature)
    .context(error::SignatureDecode { signature })?;

  decode_legacy_bytes(&signature_bytes)
}

/// Decodes 65 raw BIP-137 P2PKH signature bytes (recovery flag `27..=34`).
pub(crate) fn decode_legacy_bytes(bytes: &[u8]) -> Result<MessageSignature> {
  if bytes.len() != 65 {
    return Err(Error::SignatureLength {
      length: bytes.len(),
      encoded_signature: bytes[..bytes.len().min(65)].to_vec(),
    });
  }

  let flag = bytes[0];
  if !(27..=34).contains(&flag) {
    return Err(Error::InvalidRecoveryFlag { flag });
  }

  MessageSignature::from_slice(bytes).context(error::LegacyRecover)
}
