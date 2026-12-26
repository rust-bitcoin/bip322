use std::fmt;

use super::{
  verify::legacy::{decode_legacy_bytes, decode_legacy_signature},
  *,
};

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

/// A UTXO claimed by a [`Proof::ProofOfFunds`] proof.
///
/// Both `outpoint` and `prevout` come from the prover's PSBT: verifying a proof
/// of funds checks the cryptographic signatures against these claimed values,
/// **not** that the outpoint exists or remains unspent on-chain. Callers must
/// independently check each claimed UTXO against the UTXO set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedUtxo {
  /// The outpoint (`txid:vout`) spent by the proof input.
  pub outpoint: OutPoint,
  /// The claimed previous output (`value` and `script_pubkey`), resolved from
  /// the PSBT's `witness_utxo` or `non_witness_utxo`.
  pub prevout: TxOut,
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

  /// Resolves the proven UTXOs claimed by a [`Proof::ProofOfFunds`] (inputs
  /// `1..`), handling `witness_utxo`, `non_witness_utxo`, and same-transaction
  /// `non_witness_utxo` inheritance.
  ///
  /// Returns an empty `Vec` for non-[`Proof::ProofOfFunds`] variants.
  ///
  /// This is a lightweight prevout extractor: it checks PSBT structure,
  /// prevout consistency, and `MAX_MONEY` bounds, but does not verify
  /// signatures or BIP-174 legacy `non_witness_utxo` requirements.
  ///
  /// **Important:** These UTXOs are self-reported by the prover. Always verify
  /// the proof with [`Proof::verify`] **and** confirm every returned outpoint's
  /// existence, script, value, and unspent status against the UTXO set.
  pub fn claimed_utxos(&self) -> Result<Vec<ClaimedUtxo>> {
    let Proof::ProofOfFunds(psbt) = self else {
      return Ok(Vec::new());
    };

    check_input_count(psbt.unsigned_tx.input.len())?;
    validate_psbt_structure(psbt)?;
    if psbt.unsigned_tx.input.len() < 2 {
      return Err(Error::ToSignInvalid);
    }

    let resolver = PrevoutResolver::new(psbt)?;
    let mut claimed = Vec::with_capacity(psbt.unsigned_tx.input.len() - 1);
    let mut total = Amount::ZERO;
    for (index, txin) in psbt.unsigned_tx.input.iter().enumerate().skip(1) {
      let prevout = resolver.resolve(index)?;
      total = checked_add_money(total, prevout.value).ok_or(Error::ToSignInvalid)?;
      claimed.push(ClaimedUtxo {
        outpoint: txin.previous_output,
        prevout,
      });
    }

    Ok(claimed)
  }

  /// Encodes the proof to standard Base64 *without* any variant prefix.
  ///
  /// Useful for callers interoperating with software that expects raw Base64
  /// witnesses, transactions, PSBTs, or legacy signatures. For the canonical
  /// BIP-322 v2.2.0 prefixed format (`smp…`/`ful…`/`pof…`), use
  /// [`fmt::Display`] (`.to_string()`).
  pub fn to_unprefixed_base64(&self) -> String {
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
  /// 2. Exact consensus `Witness` encodings take precedence over Legacy/Full
  ///    -> [`Variant::Simple`].
  /// 3. Otherwise, exactly 65 bytes with a BIP-137 recovery flag (`27..=42`)
  ///    -> [`Variant::Legacy`] (rejecting SegWit flags `35..=42` with
  ///    [`Error::InvalidRecoveryFlag`]).
  /// 4. Otherwise, an exact non-empty consensus-encoded transaction ->
  ///    [`Variant::Full`].
  /// 5. Otherwise decoded as a consensus `Witness` -> [`Variant::Simple`]
  ///    (or the corresponding decode error).
  ///
  /// To require a specific variant regardless of payload structure, use
  /// [`Proof::from_base64_for_variant`]. To verify directly without parsing
  /// into a `Proof` (preserving address-specific `Inconclusive` results for
  /// over-limit witnesses), use [`crate::verify`].
  pub fn from_base64(encoded: &str) -> Result<Self> {
    if let Some(variant) = verify::prefixed_or_pof_variant(encoded) {
      return Self::from_base64_for_variant(encoded, variant.into_variant());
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

    match verify::classify_unprefixed(&bytes) {
      verify::UnprefixedVariant::Legacy => decode_legacy_bytes(&bytes).map(Proof::Legacy),
      verify::UnprefixedVariant::Full => {
        verify::decode::transaction_from_bytes(&bytes).map(Proof::Full)
      }
      verify::UnprefixedVariant::Simple => {
        verify::decode::witness_from_bytes(&bytes).map(Proof::Simple)
      }
    }
  }

  /// Parses a Base64-encoded proof for a specific `variant`.
  ///
  /// Accepts the variant's matching prefix (if it has one) or unprefixed
  /// Base64, and rejects prefixes belonging to other variants with
  /// [`Error::SignatureVariantMismatch`]. Payload decoding is strict about
  /// trailing bytes and bounded against malformed length prefixes.
  pub fn from_base64_for_variant(encoded: &str, variant: Variant) -> Result<Self> {
    match variant {
      Variant::Simple => {
        let (_, bytes) = decode_bounded_payload(
          encoded,
          ExpectedPrefix::Simple,
          MAX_ENCODED_SIZE,
          |signature| error::SignatureDecode { signature },
        )?
        .ok_or(Error::ToSignInvalid)?;
        verify::decode::witness_from_bytes(&bytes).map(Proof::Simple)
      }
      Variant::Full => {
        let (_, bytes) = decode_bounded_payload(
          encoded,
          ExpectedPrefix::Full,
          MAX_ENCODED_SIZE,
          |transaction| error::TransactionBase64Decode { transaction },
        )?
        .ok_or(Error::ToSignInvalid)?;
        verify::decode::transaction_from_bytes(&bytes).map(Proof::Full)
      }
      Variant::ProofOfFunds => {
        let (_, bytes) = decode_bounded_payload(
          encoded,
          ExpectedPrefix::ProofOfFunds,
          MAX_POF_ENCODED_SIZE,
          |transaction| error::TransactionBase64Decode { transaction },
        )?
        .ok_or(Error::ResourceLimit)?;
        verify::decode::psbt_from_bytes(&bytes).map(Proof::ProofOfFunds)
      }
      Variant::Legacy => decode_legacy_signature(encoded).map(Proof::Legacy),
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
    if let Some(prefix) = self.variant().prefix() {
      f.write_str(prefix)?;
    }
    f.write_str(&self.to_unprefixed_base64())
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
