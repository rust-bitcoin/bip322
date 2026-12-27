use super::*;

pub(super) fn decode_simple(address: &Address, signature: &str) -> Result<Witness> {
  // A simple proof is only a witness, so reject addresses whose valid spend
  // needs a scriptSig before decoding attacker-controlled data.
  require_simple_format(address)?;
  let Some((_, bytes)) = decode_bounded_payload(
    signature,
    ExpectedPrefix::Simple,
    MAX_ENCODED_SIZE,
    |signature| error::SignatureDecode { signature },
  )?
  else {
    return Err(Error::ToSignInvalid);
  };

  witness_from_bytes(&bytes)
}

pub(super) fn decode_full(to_sign: &str) -> Result<Transaction> {
  let Some((to_sign, bytes)) = decode_bounded_payload(
    to_sign,
    ExpectedPrefix::Full,
    MAX_ENCODED_SIZE,
    |transaction| error::TransactionBase64Decode { transaction },
  )?
  else {
    return Err(Error::ToSignInvalid);
  };

  decode_tx_bytes(&bytes, to_sign)
}

/// Decodes a proof of funds. `Ok(None)` means it exceeds a local resource
/// limit, which makes verification inconclusive, or has more inputs than
/// verification is bounded to.
pub(super) fn decode_pof(to_sign: &str) -> Result<Option<Psbt>> {
  let Some((_, bytes)) = decode_bounded_payload(
    to_sign,
    ExpectedPrefix::ProofOfFunds,
    MAX_POF_ENCODED_SIZE,
    |transaction| error::TransactionBase64Decode { transaction },
  )?
  else {
    return Ok(None);
  };

  decode_psbt_bytes(&bytes)
}

/// Preflights and consensus-decodes a `to_sign` transaction.
pub(crate) fn decode_tx_bytes(bytes: &[u8], to_sign: &str) -> Result<Transaction> {
  decode_tx_inner(bytes, |source| Error::TransactionConsensusDecode {
    source,
    transaction: error::truncate_for_error(to_sign),
  })
}

/// Preflights and decodes a proof-of-funds PSBT. Structural errors (malformed
/// encoding, trailing bytes, or `outputs != 1`) are always rejected as `Err`
/// before local resource limits (`Ok(None)` -> `Inconclusive`) are applied.
pub(crate) fn decode_psbt_bytes(bytes: &[u8]) -> Result<Option<Psbt>> {
  if bytes.len() > MAX_POF_DECODED_SIZE {
    return Ok(None);
  }

  let Some(scan) = preflight::psbt_scan(bytes) else {
    return Err(Error::ToSignInvalid);
  };
  if scan.trailing_bytes {
    return Err(Error::TrailingBytes);
  }
  if scan.shape.inputs < 2 || scan.shape.outputs != 1 {
    return Err(Error::ToSignInvalid);
  }

  // Bound input count, total map pair count (heap amplification), and total
  // witness items before rust-bitcoin allocates maps and witness buffers.
  if scan.shape.inputs > MAX_PROOF_INPUTS
    || scan.pairs > MAX_PSBT_MAP_PAIRS
    || scan.total_witness_items > MAX_PSBT_WITNESS_ITEMS
  {
    return Ok(None);
  }

  decode_exact(bytes, |reader| {
    Psbt::deserialize_from_reader(reader).map_err(|_| Error::ToSignInvalid)
  })
  .map(Some)
}

/// Preflights and consensus-decodes a witness payload.
pub(crate) fn witness_from_bytes(bytes: &[u8]) -> Result<Witness> {
  // A witness this large exceeds the weight limit on its own.
  if bytes.len() > MAX_ENCODING_SIZE {
    return Err(Error::ToSignInvalid);
  }
  if !matches!(
    preflight::witness_with_limit(bytes, None),
    preflight::Check::Valid(())
  ) {
    return Err(Error::InvalidWitness);
  }

  decode_exact(bytes, |reader| {
    Witness::consensus_decode_from_finite_reader(reader).context(error::WitnessMalformed)
  })
}

/// Decodes an unprefixed transaction payload for [`crate::Proof`].
pub(crate) fn transaction_from_bytes(bytes: &[u8]) -> Result<Transaction> {
  decode_tx_inner(bytes, |_| Error::ToSignInvalid)
}

fn decode_tx_inner(
  bytes: &[u8],
  on_decode_err: impl FnOnce(bitcoin::consensus::encode::Error) -> Error,
) -> Result<Transaction> {
  // A transaction this large exceeds the weight limit.
  if bytes.len() > MAX_ENCODING_SIZE {
    return Err(Error::ToSignInvalid);
  }
  if !matches!(
    preflight::transaction_with_limit(bytes, None),
    preflight::Check::Valid(())
  ) {
    return Err(Error::ToSignInvalid);
  }

  decode_exact(bytes, |reader| {
    Transaction::consensus_decode_from_finite_reader(reader).map_err(on_decode_err)
  })
}

/// Decodes an unprefixed PSBT payload for [`crate::Proof`].
pub(crate) fn psbt_from_bytes(bytes: &[u8]) -> Result<Psbt> {
  match decode_psbt_bytes(bytes)? {
    Some(psbt) => Ok(psbt),
    None => Err(Error::ResourceLimit),
  }
}

/// Decodes a value that must span all of `bytes`.
fn decode_exact<'a, T>(
  bytes: &'a [u8],
  decode: impl FnOnce(&mut &'a [u8]) -> Result<T>,
) -> Result<T> {
  let mut reader = bytes;
  let value = decode(&mut reader)?;

  if !reader.is_empty() {
    return Err(Error::TrailingBytes);
  }

  Ok(value)
}
