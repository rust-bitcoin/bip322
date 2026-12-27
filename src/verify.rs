use super::*;

mod bound;
pub(crate) mod decode;
mod interpreter;
pub(crate) mod legacy;
pub(crate) mod preflight;
mod spend;
mod taproot;
mod templates;

pub use self::legacy::*;
use self::{bound::*, decode::*, interpreter::*, spend::*, taproot::*, templates::*};

/// Outcome of BIP-322 verification, per the spec's three validator states.
/// The verify functions always return a verdict: [`Verification::Invalid`]
/// covers both malformed encodings and proofs that failed a required check.
#[must_use]
#[derive(Debug)]
pub enum Verification {
  /// "valid at time T and age S": `time` is `to_sign`'s `nLockTime`, `age`
  /// is the `nSequence` of its first input.
  Valid {
    /// `nLockTime` of `to_sign` — the time T at which the proof is valid.
    time: LockTime,
    /// `nSequence` of `to_sign`'s first input — the age S.
    age: Sequence,
  },
  /// The validator could not establish full consensus validity; neither
  /// accepted nor rejected.
  Inconclusive,
  /// The proof failed a required check.
  Invalid(Error),
}

/// Detailed result from [`verify_detailed`] or [`crate::compat::verify_detailed`],
/// pairing the detected variant and [`Verification`] verdict with any UTXOs
/// claimed by a valid proof-of-funds signature.
#[must_use]
#[derive(Debug)]
pub struct VerifyReport<V = Variant> {
  /// The detected signature variant (or compat format).
  pub variant: V,
  /// The verification verdict (`Valid`, `Inconclusive`, or `Invalid`).
  pub verification: Verification,
  /// Proven UTXOs resolved from a valid [`Variant::ProofOfFunds`] PSBT without
  /// re-decoding the signature. Empty unless `verification` is
  /// [`Verification::Valid`] for a proof-of-funds signature.
  ///
  /// **Important:** These UTXOs are self-reported by the prover. Always
  /// independently confirm every outpoint's existence, script, value, and
  /// unspent status against the UTXO set.
  pub claimed_utxos: Vec<ClaimedUtxo>,
}

/// Error returned by [`Verification::into_result`] when a verification did
/// not succeed. Unlike a plain `Result<(), Error>`, this never conflates
/// [`Verification::Inconclusive`] with [`Verification::Invalid`].
#[derive(Debug, Snafu)]
pub enum VerifyError {
  /// The validator could not establish full consensus validity.
  #[snafu(display("Signature verification inconclusive"))]
  Inconclusive,
  /// The proof was malformed or failed a required check.
  #[snafu(transparent)]
  Invalid { source: Error },
}

/// Per-input outcome: `Valid`, or `Inconclusive` when this validator cannot
/// fully verify the input's script. Failed checks travel in the `Err` channel
/// of the internal helpers and become [`Verification::Invalid`] at the public
/// boundary.
#[derive(Debug)]
enum InputVerification {
  /// The input's script was interpreted and its signature(s) check out.
  Valid,
  /// The input's script cannot be fully verified by this validator
  Inconclusive,
}

impl Verification {
  /// A `Valid` verdict at time `LockTime::ZERO` and age `Sequence(0)` (used
  /// by formats without timelocks, such as legacy BIP-137 signatures).
  pub fn valid() -> Self {
    Verification::Valid {
      time: LockTime::ZERO,
      age: Sequence(0),
    }
  }

  /// Whether the proof verified.
  pub fn is_valid(&self) -> bool {
    matches!(self, Verification::Valid { .. })
  }

  /// Whether the validator could not interpret the script; the proof is
  /// neither accepted nor rejected.
  pub fn is_inconclusive(&self) -> bool {
    matches!(self, Verification::Inconclusive)
  }

  /// Whether the proof was malformed or failed a required check.
  pub fn is_invalid(&self) -> bool {
    matches!(self, Verification::Invalid(_))
  }

  /// The failure error, if this verdict is [`Verification::Invalid`].
  pub fn error(&self) -> Option<&Error> {
    match self {
      Verification::Invalid(error) => Some(error),
      _ => None,
    }
  }

  /// Consumes the verdict, returning the failure error if it is
  /// [`Verification::Invalid`].
  pub fn into_error(self) -> Option<Error> {
    match self {
      Verification::Invalid(error) => Some(error),
      _ => None,
    }
  }

  /// The `(lock_time, sequence)` parameters the proof is valid at, if it is
  /// [`Verification::Valid`].
  pub fn lock_params(&self) -> Option<LockParams> {
    match self {
      Verification::Valid { time, age } => Some(LockParams {
        lock_time: *time,
        sequence: *age,
      }),
      _ => None,
    }
  }

  /// Converts into a `Result` yielding `LockParams` on success.
  ///
  /// [`Verification::Inconclusive`] maps to [`VerifyError::Inconclusive`] and
  /// [`Verification::Invalid`] maps to [`VerifyError::Invalid`], so callers
  /// using `?` never accidentally accept an inconclusive proof.
  pub fn into_result(self) -> std::result::Result<LockParams, VerifyError> {
    match self {
      Verification::Valid { time, age } => Ok(LockParams {
        lock_time: time,
        sequence: age,
      }),
      Verification::Inconclusive => Err(VerifyError::Inconclusive),
      Verification::Invalid(source) => Err(VerifyError::Invalid { source }),
    }
  }
}

/// Verifies a BIP-322 simple signature (Base64 with an optional `smp` prefix).
///
/// `message` is arbitrary bytes: BIP-322 messages are not restricted to UTF-8.
/// A malformed encoding is reported as [`Verification::Invalid`], like any
/// other failed check.
///
/// Simple signatures are restricted to native SegWit addresses (`P2WPKH`,
/// `P2WSH`, `P2TR`) without timelocks. Verification binds `address`'s
/// `scriptPubKey`, not its network prefix; callers requiring a particular
/// network must check `address` themselves (e.g.
/// `Address::from_str(s)?.require_network(network)?`), while network-agnostic
/// verifiers (websites, CLIs) can use `Address::from_str(s)?.assume_checked()`.
pub fn verify_simple(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> Verification {
  match decode_simple(address, signature) {
    Ok(Some(witness)) => verify_witness(address, message, &witness),
    Ok(None) => Verification::Inconclusive,
    Err(error) => Verification::Invalid(error),
  }
}

/// Verifies a BIP-322 full signature (Base64 with an optional `ful` prefix).
///
/// `message` is arbitrary bytes: BIP-322 messages are not restricted to UTF-8.
/// A malformed encoding is reported as [`Verification::Invalid`], like any
/// other failed check.
///
/// Verification binds `address`'s `scriptPubKey`, not its network prefix.
pub fn verify_full(address: &Address, message: impl AsRef<[u8]>, to_sign: &str) -> Verification {
  match decode_full(address, to_sign) {
    Ok(Some(to_sign)) => verify_transaction(address, message, &to_sign),
    Ok(None) => Verification::Inconclusive,
    Err(error) => Verification::Invalid(error),
  }
}

/// Verifies a BIP-322 proof-of-funds signature (Base64 finalized PSBT with an
/// optional `pof` prefix).
///
/// **Important:** a `Valid` verdict here only means the signatures over the
/// UTXO data *claimed inside the PSBT* are cryptographically valid. It does
/// **not** mean those UTXOs exist, are unspent, or belong to the claim on any
/// blockchain. Callers must verify each proven outpoint against the UTXO set.
///
/// See [`verify_pof_with_utxos`] to obtain the claimed UTXOs in the same pass
/// without re-decoding the PSBT, and [`verify_psbt`] for how each proven
/// input's previous output is resolved.
///
/// A malformed encoding is reported as [`Verification::Invalid`], like any
/// other failed check. A proof with more than [`MAX_PROOF_INPUTS`] inputs or
/// larger than [`MAX_POF_DECODED_SIZE`] is [`Verification::Inconclusive`].
///
/// Verification binds `address`'s `scriptPubKey`, not its network prefix.
pub fn verify_pof(address: &Address, message: impl AsRef<[u8]>, to_sign: &str) -> Verification {
  verify_pof_inner(address, message, to_sign, false).0
}

/// Verifies a BIP-322 proof-of-funds signature and returns the proven UTXOs
/// resolved from the PSBT without decoding it a second time.
///
/// The returned `Vec<ClaimedUtxo>` is populated only when the verdict is
/// [`Verification::Valid`], and is empty on `Inconclusive` or `Invalid`.
///
/// **Important:** These UTXOs are self-reported by the prover. Always
/// independently confirm every returned outpoint's existence, script, value,
/// and unspent status against the UTXO set.
pub fn verify_pof_with_utxos(
  address: &Address,
  message: impl AsRef<[u8]>,
  to_sign: &str,
) -> (Verification, Vec<ClaimedUtxo>) {
  verify_pof_inner(address, message, to_sign, true)
}

fn verify_pof_inner(
  address: &Address,
  message: impl AsRef<[u8]>,
  to_sign: &str,
  collect_utxos: bool,
) -> (Verification, Vec<ClaimedUtxo>) {
  match decode_pof(to_sign) {
    Ok(Some(psbt)) => verify_psbt_inner(address, message, &psbt, collect_utxos),
    Ok(None) => (Verification::Inconclusive, Vec::new()),
    Err(error) => (Verification::Invalid(error), Vec::new()),
  }
}

/// Auto-detects a standard BIP-322 (or BIP-137 legacy) signature variant and
/// verifies it, returning the detected [`Variant`] alongside the verdict.
///
/// Detection is deterministic — it never guesses by retrying on specific
/// errors:
/// - `smp`, `ful`, and `pof` prefixes select Simple, Full, and Proof of Funds
///   respectively (mismatched or malformed payloads are `Invalid` for that
///   variant, never retried as another variant).
/// - Unprefixed payloads are classified by structure: PSBT magic selects
///   Proof of Funds; exact consensus `Witness` encodings take precedence and
///   select Simple (matching BIP-322's backwards-compat guidance); otherwise a
///   65-byte BIP-137 header (`27..=42`) selects Legacy (where strict
///   verification rejects SegWit flags `35..=42` with
///   [`Error::InvalidRecoveryFlag`]), an exact non-empty consensus
///   `Transaction` selects Full, and everything else is verified as Simple.
///
/// Verification binds `address`'s `scriptPubKey`, not its network prefix:
/// single-network services should parse with
/// `Address::from_str(s)?.require_network(network)?`, while network-agnostic
/// verifiers (websites, CLIs) can use `Address::from_str(s)?.assume_checked()`.
///
/// For non-standard wallet encodings (such as Xverse P2SH-P2WPKH simple
/// witnesses or BIP-137 SegWit flags `35..=42`), see [`crate::compat::verify`].
///
/// **Proof of funds caveat:** if [`Variant::ProofOfFunds`] is returned, a
/// `Valid` verdict only checks signatures over claimed UTXO data, not that the
/// UTXOs exist or are unspent on-chain. Use [`verify_detailed`] to inspect
/// claimed UTXOs without re-decoding the PSBT.
pub fn verify(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> (Variant, Verification) {
  let report = verify_auto(address, message, signature, false, false);
  (report.variant.variant(), report.verification)
}

/// Like [`verify`], but returns a [`VerifyReport`] that also includes the
/// [`ClaimedUtxo`]s resolved from a valid [`Variant::ProofOfFunds`] signature
/// without re-decoding the PSBT.
///
/// `claimed_utxos` is populated only when the verdict is [`Verification::Valid`]
/// for a proof-of-funds proof, and is empty otherwise.
///
/// For non-standard wallet formats, see [`crate::compat::verify_detailed`].
pub fn verify_detailed(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
) -> VerifyReport<Variant> {
  let report = verify_auto(address, message, signature, false, true);
  VerifyReport {
    variant: report.variant.variant(),
    verification: report.verification,
    claimed_utxos: report.claimed_utxos,
  }
}

/// Variant detected from an explicit BIP-322 prefix or Base64 PSBT magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrefixedVariant {
  Simple,
  Full,
  ProofOfFunds,
}

impl PrefixedVariant {
  pub(crate) const fn into_variant(self) -> Variant {
    match self {
      PrefixedVariant::Simple => Variant::Simple,
      PrefixedVariant::Full => Variant::Full,
      PrefixedVariant::ProofOfFunds => Variant::ProofOfFunds,
    }
  }
}

/// Variant detected structurally from decoded unprefixed non-PSBT bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnprefixedVariant {
  Simple,
  Full,
  Legacy,
}

/// Detects an explicit BIP-322 variant prefix (`smp`, `ful`, `pof`) or
/// unprefixed Base64 PSBT magic (`psbt\xff`).
pub(crate) fn prefixed_or_pof_variant(encoded: &str) -> Option<PrefixedVariant> {
  if encoded.starts_with(SIMPLE_SIGNATURE_PREFIX) {
    Some(PrefixedVariant::Simple)
  } else if encoded.starts_with(FULL_SIGNATURE_PREFIX) {
    Some(PrefixedVariant::Full)
  } else if encoded.starts_with(POF_SIGNATURE_PREFIX) || has_base64_psbt_magic(encoded) {
    Some(PrefixedVariant::ProofOfFunds)
  } else {
    None
  }
}

/// Classifies decoded bytes from an unprefixed, non-PSBT signature payload.
///
/// Exact consensus witnesses take precedence over Legacy/Full so a valid
/// unprefixed simple witness can never be misclassified if its bytes also
/// happen to parse as a 65-byte BIP-137 header or a non-segwit transaction.
pub(crate) fn classify_unprefixed(bytes: &[u8]) -> UnprefixedVariant {
  if !preflight::is_exact_witness(bytes) {
    if bytes.len() == 65 && (27..=42).contains(&bytes[0]) {
      return UnprefixedVariant::Legacy;
    }
    if preflight::is_exact_non_empty_transaction(bytes) {
      return UnprefixedVariant::Full;
    }
  }
  UnprefixedVariant::Simple
}

/// Shared auto-detection path for [`verify`], [`verify_detailed`]
/// (`compat = false`), and [`crate::compat::verify`] /
/// [`crate::compat::verify_detailed`] (`compat = true`).
pub(crate) fn verify_auto(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &str,
  compat: bool,
  collect_utxos: bool,
) -> VerifyReport<crate::compat::DetectedVariant> {
  use crate::compat::DetectedVariant;

  let report = |variant: DetectedVariant, verification: Verification| VerifyReport {
    variant,
    verification,
    claimed_utxos: Vec::new(),
  };

  if let Some(variant) = prefixed_or_pof_variant(signature) {
    return match variant {
      PrefixedVariant::Simple => report(
        DetectedVariant::Standard(Variant::Simple),
        verify_simple(address, message, signature),
      ),
      PrefixedVariant::Full => report(
        DetectedVariant::Standard(Variant::Full),
        verify_full(address, message, signature),
      ),
      PrefixedVariant::ProofOfFunds => {
        let (verification, claimed_utxos) =
          verify_pof_inner(address, message, signature, collect_utxos);
        VerifyReport {
          variant: DetectedVariant::Standard(Variant::ProofOfFunds),
          verification,
          claimed_utxos,
        }
      }
    };
  }

  if signature.len() > MAX_ENCODED_SIZE {
    return report(
      DetectedVariant::Standard(Variant::Simple),
      Verification::Invalid(Error::ToSignInvalid),
    );
  }

  let bytes = match general_purpose::STANDARD.decode(signature) {
    Ok(bytes) => bytes,
    Err(source) => {
      return report(
        DetectedVariant::Standard(Variant::Simple),
        Verification::Invalid(Error::SignatureDecode {
          source,
          signature: error::truncate_for_error(signature),
        }),
      );
    }
  };

  if bytes.len() > MAX_ENCODING_SIZE {
    return report(
      DetectedVariant::Standard(Variant::Simple),
      Verification::Invalid(Error::ToSignInvalid),
    );
  }

  match classify_unprefixed(&bytes) {
    UnprefixedVariant::Legacy => {
      if compat {
        let detected = match bytes[0] {
          35..=38 => DetectedVariant::Bip137P2shP2wpkh,
          39..=42 => DetectedVariant::Bip137P2wpkh,
          _ => DetectedVariant::Standard(Variant::Legacy),
        };
        report(
          detected,
          crate::compat::verify_bip137_bytes(address, message, &bytes),
        )
      } else {
        report(
          DetectedVariant::Standard(Variant::Legacy),
          verify_legacy_bytes(address, message, &bytes),
        )
      }
    }
    UnprefixedVariant::Full => {
      let verdict = match decode_tx_bytes(address, &bytes, signature) {
        Ok(Some(to_sign)) => verify_transaction(address, message, &to_sign),
        Ok(None) => Verification::Inconclusive,
        Err(error) => Verification::Invalid(error),
      };
      report(DetectedVariant::Standard(Variant::Full), verdict)
    }
    UnprefixedVariant::Simple => {
      if compat && address.script_pubkey().is_p2sh() {
        return report(
          DetectedVariant::P2shSimple,
          crate::compat::verify_p2sh_simple_bytes(address, message, &bytes),
        );
      }

      if let Err(error) = require_simple_format(address) {
        return report(
          DetectedVariant::Standard(Variant::Simple),
          Verification::Invalid(error),
        );
      }

      let verdict = match decode_witness_bytes(address, &bytes) {
        Ok(Some(witness)) => verify_witness(address, message, &witness),
        Ok(None) => Verification::Inconclusive,
        Err(error) => Verification::Invalid(error),
      };
      report(DetectedVariant::Standard(Variant::Simple), verdict)
    }
  }
}

/// Verifies a decoded BIP-322 simple [`Witness`].
///
/// Simple proofs are restricted to native SegWit addresses. P2PKH and P2SH
/// addresses require the full format because their spends also need a
/// `scriptSig`.
pub fn verify_witness(
  address: &Address,
  message: impl AsRef<[u8]>,
  signature: &Witness,
) -> Verification {
  if let Err(error) = require_simple_format(address) {
    return Verification::Invalid(error);
  }

  let to_spend = create_to_spend(address, &message);
  let to_sign = create_to_sign_tx(
    &to_spend,
    ScriptBuf::new(),
    signature.clone(),
    LockParams::default(),
  )
  .expect("to_spend from create_to_spend is valid");

  verify_transaction_with_to_spend(&to_spend, &to_sign)
}

/// Verifies a decoded BIP-322 full `to_sign` [`Transaction`].
///
/// The `to_sign` transaction must have exactly one input, spending the
/// `to_spend` challenge output. The BIP's basic validation says "at least
/// one input", but additional inputs' prevouts cannot be resolved outside a
/// PSBT — proving further inputs is what [`verify_psbt`] is for — so a
/// multi-input `to_sign` is rejected.
pub fn verify_transaction(
  address: &Address,
  message: impl AsRef<[u8]>,
  to_sign: &Transaction,
) -> Verification {
  let to_spend = create_to_spend(address, &message);
  verify_transaction_with_to_spend(&to_spend, to_sign)
}

/// Verifies `to_sign` against a pre-built `to_spend` challenge transaction.
pub(crate) fn verify_transaction_with_to_spend(
  to_spend: &Transaction,
  to_sign: &Transaction,
) -> Verification {
  if !check_to_sign(to_spend, to_sign) {
    return Verification::Invalid(Error::ToSignInvalid);
  }

  // The challenge output carries no value, so `to_spend`'s only output is
  // exactly the previous output `to_sign` spends.
  match parse_spends(to_sign, &to_spend.output) {
    Ok(spends) => verify_spends(to_sign, &spends),
    Err(error) => Verification::Invalid(error),
  }
}

fn check_to_sign(to_spend: &Transaction, to_sign: &Transaction) -> bool {
  let to_spend_outpoint = OutPoint {
    txid: to_spend.compute_txid(),
    vout: 0,
  };

  to_sign.weight() <= bitcoin::Weight::MAX_BLOCK
    && to_sign.input.len() == 1
    && to_sign.input[0].previous_output == to_spend_outpoint
    && is_bip322_output(&to_sign.output)
}

/// Verifies a decoded BIP-322 proof-of-funds finalized [`Psbt`].
///
/// Each proven input's previous output is taken from the PSBT's own
/// `witness_utxo`, or from a `non_witness_utxo` on that input or on an
/// earlier input spending the same transaction. An input with neither is
/// rejected. The challenge input is always verified against the challenge
/// output itself; its UTXO data only has to agree with it.
///
/// A proof with more than [`MAX_PROOF_INPUTS`] inputs is
/// [`Verification::Inconclusive`], before any other check.
///
/// Note that the UTXO data is supplied by the prover: verification only
/// checks that it is internally consistent and signed for. Callers must
/// independently confirm on-chain that each outpoint exists with the claimed
/// script and value. See [`verify_psbt_with_utxos`] to obtain the resolved
/// [`ClaimedUtxo`]s alongside the verdict in a single pass.
pub fn verify_psbt(address: &Address, message: impl AsRef<[u8]>, psbt: &Psbt) -> Verification {
  verify_psbt_inner(address, message, psbt, false).0
}

/// Verifies a decoded BIP-322 proof-of-funds finalized [`Psbt`] and returns the
/// resolved [`ClaimedUtxo`]s in a single pass.
///
/// The returned `Vec<ClaimedUtxo>` is populated only when the verdict is
/// [`Verification::Valid`], and is empty on `Inconclusive` or `Invalid`.
///
/// **Important:** These UTXOs are self-reported by the prover. Always
/// independently confirm every returned outpoint's existence, script, value,
/// and unspent status against the UTXO set.
pub fn verify_psbt_with_utxos(
  address: &Address,
  message: impl AsRef<[u8]>,
  psbt: &Psbt,
) -> (Verification, Vec<ClaimedUtxo>) {
  verify_psbt_inner(address, message, psbt, true)
}

fn verify_psbt_inner(
  address: &Address,
  message: impl AsRef<[u8]>,
  psbt: &Psbt,
  collect_utxos: bool,
) -> (Verification, Vec<ClaimedUtxo>) {
  // Legacy and third-party interpreter sighashes can require quadratic work.
  // Bound verification effort and report larger proofs as unverifiable rather
  // than returning a required-rule failure. This runs first, as it does for
  // an encoded proof before decoding, so both get the same verdict.
  if psbt.unsigned_tx.input.len() > MAX_PROOF_INPUTS {
    return (Verification::Inconclusive, Vec::new());
  }

  // The message is already a validator input and is bound by to_spend's
  // scriptSig; the PSBT field exists for the signing flow. Official BIP-322
  // proof-of-funds vectors omit it, so it is optional here — but when
  // present it must be UTF-8 and match the message.
  if let Some(val) = psbt.unknown.get(&signed_message_key()) {
    if std::str::from_utf8(val).is_err() {
      return (Verification::Invalid(Error::MessageNotUtf8), Vec::new());
    }
    if val != message.as_ref() {
      return (Verification::Invalid(Error::ToSignInvalid), Vec::new());
    }
  }

  let to_spend = create_to_spend(address, &message);
  let to_spend_outpoint = OutPoint {
    txid: to_spend.compute_txid(),
    vout: 0,
  };

  let unsigned_tx = &psbt.unsigned_tx;

  if unsigned_tx.input.len() < 2 || unsigned_tx.input[0].previous_output != to_spend_outpoint {
    return (Verification::Invalid(Error::ToSignInvalid), Vec::new());
  }
  if let Err(error) = validate_psbt_structure(psbt) {
    return (Verification::Invalid(error), Vec::new());
  }

  if !is_bip322_output(&unsigned_tx.output) || unsigned_tx.weight() > bitcoin::Weight::MAX_BLOCK {
    return (Verification::Invalid(Error::ToSignInvalid), Vec::new());
  }

  let resolver = match PrevoutResolver::new(psbt) {
    Ok(resolver) => resolver,
    Err(error) => return (Verification::Invalid(error), Vec::new()),
  };

  // The challenge input spends the challenge output, so that is what it is
  // verified against. The PSBT's UTXO data for it only has to agree.
  match resolver.resolve(0) {
    Ok(prevout) if prevout == to_spend.output[0] => {}
    Ok(_) => return (Verification::Invalid(Error::ToSignInvalid), Vec::new()),
    Err(error) => return (Verification::Invalid(error), Vec::new()),
  }
  let mut all_prevouts = Vec::with_capacity(unsigned_tx.input.len());
  all_prevouts.push(to_spend.output[0].clone());
  let mut total = Amount::ZERO;
  for index in 1..unsigned_tx.input.len() {
    match resolver.resolve(index) {
      Ok(prevout) => {
        let Some(sum) = checked_add_money(total, prevout.value) else {
          return (Verification::Invalid(Error::ToSignInvalid), Vec::new());
        };
        total = sum;
        all_prevouts.push(prevout);
      }
      Err(error) => return (Verification::Invalid(error), Vec::new()),
    }
  }

  let has_non_witness: Vec<bool> = (0..unsigned_tx.input.len())
    .map(|index| resolver.has_non_witness(index))
    .collect();
  let to_sign = extract_tx_from_ref(psbt);
  if to_sign.weight() > bitcoin::Weight::MAX_BLOCK {
    return (Verification::Invalid(Error::ToSignInvalid), Vec::new());
  }

  let verdict = {
    let spends = match parse_spends(&to_sign, &all_prevouts) {
      Ok(spends) => spends,
      Err(error) => return (Verification::Invalid(error), Vec::new()),
    };

    // BIP174 requires the full previous transaction for every legacy input. It
    // may be inherited from an earlier input spending the same transaction.
    if spends
      .iter()
      .any(|spend| !spend.is_witness() && !has_non_witness[spend.input_index()])
    {
      return (Verification::Invalid(Error::ToSignInvalid), Vec::new());
    }

    verify_spends(&to_sign, &spends)
  };

  let claimed_utxos = if collect_utxos && verdict.is_valid() {
    unsigned_tx
      .input
      .iter()
      .skip(1)
      .zip(all_prevouts.into_iter().skip(1))
      .map(|(txin, prevout)| ClaimedUtxo {
        outpoint: txin.previous_output,
        prevout,
      })
      .collect()
  } else {
    Vec::new()
  };

  (verdict, claimed_utxos)
}

/// Parses every input of `to_sign` against its previous output in
/// `prevouts`.
fn parse_spends<'a>(to_sign: &'a Transaction, prevouts: &'a [TxOut]) -> Result<Vec<Spend<'a>>> {
  (0..to_sign.input.len())
    .map(|input_index| Spend::parse(to_sign, prevouts, input_index))
    .collect()
}

/// Verifies every input of `to_sign`, the shared tail of the full and
/// proof-of-funds formats.
fn verify_spends(to_sign: &Transaction, spends: &[Spend]) -> Verification {
  let Some(first) = to_sign.input.first() else {
    return Verification::Invalid(Error::ToSignInvalid);
  };

  // Required rules take precedence over upgradeable rules and interpretation.
  if transaction_sigops_cost(to_sign, spends) > MAX_BLOCK_SIGOPS_COST {
    return Verification::Invalid(Error::ToSignInvalid);
  }
  if spends.iter().any(Spend::spends_codeseparator) {
    return Verification::Invalid(Error::CodeSeparator);
  }

  let mut sighash_cache = SighashCache::new(to_sign);
  let mut inconclusive = false;
  for spend in spends {
    match verify_input(spend, &mut sighash_cache) {
      Ok(InputVerification::Valid) => {}
      Ok(InputVerification::Inconclusive) => inconclusive = true,
      Err(error) => return Verification::Invalid(error),
    }
  }

  // Upgradeable rules are considered only after every required rule.
  if inconclusive || !matches!(to_sign.version, Version(0) | Version(2)) {
    return Verification::Inconclusive;
  }

  Verification::Valid {
    time: to_sign.lock_time,
    age: first.sequence,
  }
}

/// Verifies input.
fn verify_input(
  spend: &Spend,
  sighash_cache: &mut SighashCache<&Transaction>,
) -> Result<InputVerification> {
  if spend.has_naked_zero_timelock() {
    return Err(Error::ScriptNotSatisfied);
  }

  let verification = match spend.kind() {
    SpendKind::P2pkh(hash) => {
      verify_p2pkh(spend, hash, sighash_cache)?;
      Some(InputVerification::Valid)
    }
    SpendKind::P2sh { redeem, pushes } => {
      verify_p2sh_multisig(spend, *redeem, pushes, sighash_cache)?
    }
    SpendKind::P2wpkh(hash) => {
      verify_p2wpkh(spend, hash, sighash_cache)?;
      Some(InputVerification::Valid)
    }
    SpendKind::P2wsh(witness_script) => {
      verify_p2wsh_multisig(spend, *witness_script, sighash_cache)?
    }
    SpendKind::P2tr {
      output_key,
      annex,
      path,
    } => verify_p2tr(spend, *output_key, *annex, path, sighash_cache)?,
    // Segwit versions reserved for upgrades are an upgradeable rule.
    SpendKind::UnknownWitness => Some(InputVerification::Inconclusive),
    SpendKind::Bare => None,
  };

  match verification {
    Some(verification) => Ok(verification),
    None => verify_with_interpreter(spend),
  }
}
