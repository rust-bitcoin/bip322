use std::fmt;

use super::{verify::legacy::decode_legacy_bytes, *};

/// The four signature variants supported by this crate: BIP-322 simple, full,
/// and full proof-of-funds, plus BIP-137 legacy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Variant {
  /// BIP-322 simple format (consensus-encoded `Witness`, native SegWit only).
  Simple,
  /// BIP-322 full format (consensus-encoded `Transaction`).
  Full,
  /// BIP-322 full proof-of-funds format (finalized `Psbt`).
  ProofOfFunds,
  /// BIP-137 legacy format (65-byte recoverable ECDSA signature, P2PKH only).
  Legacy,
}

impl Variant {
  /// The string prefix associated with this variant (`smp`, `ful`, `pof`, or
  /// `None` for legacy, which has no prefix).
  pub const fn prefix(self) -> Option<&'static str> {
    match self {
      Variant::Simple => Some(SIMPLE_SIGNATURE_PREFIX),
      Variant::Full => Some(FULL_SIGNATURE_PREFIX),
      Variant::ProofOfFunds => Some(POF_SIGNATURE_PREFIX),
      Variant::Legacy => None,
    }
  }

  /// A short human-readable name (`"simple"`, `"full"`, `"pof"`, `"legacy"`).
  pub const fn as_str(self) -> &'static str {
    match self {
      Variant::Simple => "simple",
      Variant::Full => "full",
      Variant::ProofOfFunds => "pof",
      Variant::Legacy => "legacy",
    }
  }
}

impl fmt::Display for Variant {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.as_str())
  }
}

/// A parsed message-signature proof in one of the four supported variants.
///
/// `Proof` owns encoding and decoding of Base64 signatures, including the
/// `smp`, `ful`, and `pof` prefixes, so callers never need to strip prefixes
/// or guess formats by trial verification.
///
/// # Examples
///
/// ```
/// use bip322::{Proof, Variant};
/// use bitcoin::Witness;
///
/// let witness = Witness::from_slice(&[b"signature".as_slice(), b"pubkey".as_slice()]);
/// let proof = Proof::Simple(witness);
/// let encoded = proof.to_string();
/// assert!(encoded.starts_with("smp"));
/// assert_eq!(encoded.parse::<Proof>().unwrap(), proof);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
  /// A BIP-322 simple witness.
  Simple(Witness),
  /// A BIP-322 full `to_sign` transaction.
  Full(Transaction),
  /// A BIP-322 proof-of-funds finalized PSBT.
  ProofOfFunds(Psbt),
  /// A BIP-137 legacy signature.
  Legacy(MessageSignature),
}

impl Proof {
  /// The variant of this proof.
  pub fn variant(&self) -> Variant {
    match self {
      Proof::Simple(_) => Variant::Simple,
      Proof::Full(_) => Variant::Full,
      Proof::ProofOfFunds(_) => Variant::ProofOfFunds,
      Proof::Legacy(_) => Variant::Legacy,
    }
  }

  /// Borrows the inner [`Witness`] if this is [`Proof::Simple`].
  pub fn as_witness(&self) -> Option<&Witness> {
    match self {
      Proof::Simple(witness) => Some(witness),
      _ => None,
    }
  }

  /// Borrows the inner `to_sign` [`Transaction`] if this is [`Proof::Full`].
  pub fn as_transaction(&self) -> Option<&Transaction> {
    match self {
      Proof::Full(to_sign) => Some(to_sign),
      _ => None,
    }
  }

  /// Borrows the inner finalized [`Psbt`] if this is [`Proof::ProofOfFunds`].
  pub fn as_psbt(&self) -> Option<&Psbt> {
    match self {
      Proof::ProofOfFunds(psbt) => Some(psbt),
      _ => None,
    }
  }

  /// Borrows the inner [`MessageSignature`] if this is [`Proof::Legacy`].
  pub fn as_legacy(&self) -> Option<&MessageSignature> {
    match self {
      Proof::Legacy(signature) => Some(signature),
      _ => None,
    }
  }

  /// Encodes the proof to its canonical Base64 string representation:
  /// prefixed with `smp`/`ful`/`pof` for those variants, and standard Base64
  /// without a prefix for [`Variant::Legacy`]. Identical to [`fmt::Display`].
  pub fn to_base64(&self) -> String {
    self.to_string()
  }

  /// Encodes the proof to standard Base64 *without* any variant prefix.
  ///
  /// Useful for callers interoperating with software that expects raw Base64
  /// witnesses, transactions, PSBTs, or legacy signatures.
  pub fn encode_unprefixed(&self) -> String {
    match self {
      Proof::Simple(witness) => {
        general_purpose::STANDARD.encode(bitcoin::consensus::serialize(witness))
      }
      Proof::Full(to_sign) => {
        general_purpose::STANDARD.encode(bitcoin::consensus::serialize(to_sign))
      }
      Proof::ProofOfFunds(psbt) => general_purpose::STANDARD.encode(psbt.serialize()),
      Proof::Legacy(signature) => general_purpose::STANDARD.encode(signature.serialize()),
    }
  }

  /// Parses a Base64-encoded proof.
  ///
  /// Known prefixes (`smp`, `ful`, `pof`) deterministically select the
  /// variant. For unprefixed strings, classification is structural and
  /// deterministic (never trial-and-error verification):
  /// 1. PSBT magic (`psbt\xff`) -> [`Variant::ProofOfFunds`].
  /// 2. Exactly 65 bytes with a BIP-137 recovery flag (`27..=42`, not an exact
  ///    witness) -> [`Variant::Legacy`] (rejecting SegWit flags `35..=42` with
  ///    [`Error::InvalidRecoveryFlag`]).
  /// 3. An exact consensus-encoded transaction -> [`Variant::Full`].
  /// 4. Otherwise decoded as a consensus `Witness` -> [`Variant::Simple`]
  ///    (or the corresponding decode error).
  ///
  /// To require a specific variant regardless of payload structure, use
  /// [`Proof::from_base64_for_variant`]. To verify directly without parsing
  /// into a `Proof` (preserving address-specific `Inconclusive` results for
  /// over-limit witnesses), use [`crate::verify`].
  pub fn from_base64(encoded: &str) -> Result<Self> {
    for variant in [Variant::Simple, Variant::Full, Variant::ProofOfFunds] {
      if variant
        .prefix()
        .is_some_and(|prefix| encoded.starts_with(prefix))
      {
        return Self::from_base64_for_variant(encoded, variant);
      }
    }

    if has_base64_psbt_magic(encoded) {
      return Self::from_base64_for_variant(encoded, Variant::ProofOfFunds);
    }

    if encoded.len() > MAX_ENCODED_SIZE {
      return Err(Error::ToSignInvalid);
    }

    let bytes = general_purpose::STANDARD
      .decode(encoded)
      .with_context(|_| error::SignatureDecode {
        signature: error::truncate_for_error(encoded),
      })?;

    if bytes.len() > MAX_ENCODING_SIZE {
      return Err(Error::ToSignInvalid);
    }

    if bytes.len() == 65
      && (27..=42).contains(&bytes[0])
      && !verify::preflight::is_exact_witness(&bytes)
    {
      return decode_legacy_bytes(&bytes).map(Proof::Legacy);
    }
    if verify::preflight::is_exact_non_empty_transaction(&bytes) {
      return verify::decode::transaction_from_bytes(&bytes).map(Proof::Full);
    }

    verify::decode::witness_from_bytes(&bytes).map(Proof::Simple)
  }

  /// Parses a Base64-encoded proof for a specific `variant`.
  ///
  /// Accepts the variant's matching prefix (if it has one) or unprefixed
  /// Base64, and rejects prefixes belonging to other variants with
  /// [`Error::SignatureVariantMismatch`]. Payload decoding is strict about
  /// trailing bytes and bounded against malformed length prefixes.
  pub fn from_base64_for_variant(encoded: &str, variant: Variant) -> Result<Self> {
    let payload = strip_variant_prefix(encoded, variant.prefix().unwrap_or("legacy"))?;

    match variant {
      Variant::Simple => {
        if payload.len() > MAX_ENCODED_SIZE {
          return Err(Error::ToSignInvalid);
        }
        let bytes = general_purpose::STANDARD
          .decode(payload)
          .with_context(|_| error::SignatureDecode {
            signature: error::truncate_for_error(payload),
          })?;
        verify::decode::witness_from_bytes(&bytes).map(Proof::Simple)
      }
      Variant::Full => {
        if payload.len() > MAX_ENCODED_SIZE {
          return Err(Error::ToSignInvalid);
        }
        let bytes = general_purpose::STANDARD
          .decode(payload)
          .with_context(|_| error::TransactionBase64Decode {
            transaction: error::truncate_for_error(payload),
          })?;
        verify::decode::transaction_from_bytes(&bytes).map(Proof::Full)
      }
      Variant::ProofOfFunds => {
        if payload.len() > MAX_POF_ENCODED_SIZE {
          return Err(Error::ResourceLimit);
        }
        let bytes = general_purpose::STANDARD
          .decode(payload)
          .with_context(|_| error::TransactionBase64Decode {
            transaction: error::truncate_for_error(payload),
          })?;
        verify::decode::psbt_from_bytes(&bytes).map(Proof::ProofOfFunds)
      }
      Variant::Legacy => {
        if payload.len() > MAX_LEGACY_ENCODED_SIZE {
          return Err(Error::EncodedSignatureTooLong {
            length: payload.len(),
            max: MAX_LEGACY_ENCODED_SIZE,
          });
        }
        let bytes = general_purpose::STANDARD
          .decode(payload)
          .with_context(|_| error::SignatureDecode {
            signature: error::truncate_for_error(payload),
          })?;
        decode_legacy_bytes(&bytes).map(Proof::Legacy)
      }
    }
  }

  /// Verifies this proof against `address` and `message` using the strict
  /// spec verifier for its variant.
  ///
  /// For [`Variant::ProofOfFunds`], a `Valid` verdict checks only offline
  /// cryptographic and structural validity of the claimed UTXO data inside
  /// the PSBT — callers must independently verify that the proven outpoints
  /// exist and are unspent on-chain.
  pub fn verify(&self, address: &Address, message: impl AsRef<[u8]>) -> Verification {
    match self {
      Proof::Simple(witness) => verify_witness(address, message, witness),
      Proof::Full(to_sign) => verify_transaction(address, message, to_sign),
      Proof::ProofOfFunds(psbt) => verify_psbt(address, message, psbt),
      Proof::Legacy(signature) => verify_legacy_signature(address, message, signature),
    }
  }
}

impl fmt::Display for Proof {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Proof::Simple(_) | Proof::Full(_) | Proof::ProofOfFunds(_) => {
        f.write_str(self.variant().prefix().expect("prefixed variant"))
      }
      Proof::Legacy(_) => Ok(()),
    }?;
    f.write_str(&self.encode_unprefixed())
  }
}

impl FromStr for Proof {
  type Err = Error;

  fn from_str(s: &str) -> Result<Self> {
    Self::from_base64(s)
  }
}

impl From<Witness> for Proof {
  fn from(witness: Witness) -> Self {
    Proof::Simple(witness)
  }
}

impl From<Transaction> for Proof {
  fn from(to_sign: Transaction) -> Self {
    Proof::Full(to_sign)
  }
}

impl From<Psbt> for Proof {
  fn from(psbt: Psbt) -> Self {
    Proof::ProofOfFunds(psbt)
  }
}

impl From<MessageSignature> for Proof {
  fn from(signature: MessageSignature) -> Self {
    Proof::Legacy(signature)
  }
}

fn wrong_variant(expected: Variant, found: Variant) -> Error {
  Error::SignatureVariantMismatch {
    expected: expected.to_string(),
    found: found.to_string(),
  }
}

impl TryFrom<Proof> for Witness {
  type Error = Error;

  fn try_from(proof: Proof) -> Result<Self> {
    match proof {
      Proof::Simple(witness) => Ok(witness),
      other => Err(wrong_variant(Variant::Simple, other.variant())),
    }
  }
}

impl TryFrom<Proof> for Transaction {
  type Error = Error;

  fn try_from(proof: Proof) -> Result<Self> {
    match proof {
      Proof::Full(to_sign) => Ok(to_sign),
      other => Err(wrong_variant(Variant::Full, other.variant())),
    }
  }
}

impl TryFrom<Proof> for Psbt {
  type Error = Error;

  fn try_from(proof: Proof) -> Result<Self> {
    match proof {
      Proof::ProofOfFunds(psbt) => Ok(psbt),
      other => Err(wrong_variant(Variant::ProofOfFunds, other.variant())),
    }
  }
}

impl TryFrom<Proof> for MessageSignature {
  type Error = Error;

  fn try_from(proof: Proof) -> Result<Self> {
    match proof {
      Proof::Legacy(signature) => Ok(signature),
      other => Err(wrong_variant(Variant::Legacy, other.variant())),
    }
  }
}
