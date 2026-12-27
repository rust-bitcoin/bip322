use super::*;

pub const BIP322_TAG: &str = "BIP0322-signed-message";

/// PSBT global key type for the BIP-322 generic signed message
/// (PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE).
pub const PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE: u8 = 0x09;

/// Signature variant prefixes.
pub const SIMPLE_SIGNATURE_PREFIX: &str = "smp";
pub const FULL_SIGNATURE_PREFIX: &str = "ful";
pub const POF_SIGNATURE_PREFIX: &str = "pof";

/// Timelock fields for signatures in the full format, including proofs of
/// funds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockParams {
  /// `nLockTime` of the `to_sign` transaction — the time T at which the proof
  /// is valid.
  pub lock_time: LockTime,
  /// `nSequence` of `to_sign`'s first input — the age S of the proof.
  pub sequence: Sequence,
}

impl Default for LockParams {
  fn default() -> Self {
    Self {
      lock_time: LockTime::ZERO,
      sequence: Sequence(0),
    }
  }
}

impl LockParams {
  pub fn version(&self) -> Version {
    if self.lock_time != LockTime::ZERO || self.sequence != Sequence(0) {
      Version(2)
    } else {
      Version(0)
    }
  }

  /// Whether both `lock_time` and `sequence` are zero (`LockParams::default()`),
  /// matching BIP-322 simple, legacy, and default full/proof-of-funds proofs.
  pub fn is_zero(&self) -> bool {
    self.lock_time == LockTime::ZERO && self.sequence == Sequence::ZERO
  }

  /// Whether neither an absolute timelock (`lock_time != 0`) nor a non-zero
  /// BIP-68 relative timelock (`sequence`) is active.
  ///
  /// Accepts both `Sequence::ZERO` (the BIP-322 default, representing a 0-block
  /// relative locktime) and sequences with the BIP-68 disable flag set (such as
  /// `Sequence::MAX` or `Sequence::ENABLE_LOCKTIME_NO_RBF`, commonly emitted by
  /// wallets). Note that calling `!sequence.is_relative_lock_time()` directly
  /// would wrongly reject `Sequence::ZERO`; use this helper instead.
  pub fn is_unconstrained(&self) -> bool {
    self.lock_time == LockTime::ZERO
      && self.sequence.to_relative_lock_time().map_or(true, |rl| {
        matches!(
          rl,
          bitcoin::relative::LockTime::Blocks(height) if height.value() == 0
        ) || matches!(
          rl,
          bitcoin::relative::LockTime::Time(time) if time.value() == 0
        )
      })
  }
}

/// Create the tagged message hash.
pub fn tagged_hash(tag: &str, message: impl AsRef<[u8]>) -> [u8; 32] {
  let tag_hash = sha256::Hash::hash(tag.as_bytes());
  let mut engine = sha256::Hash::engine();
  engine.input(tag_hash.as_byte_array());
  engine.input(tag_hash.as_byte_array());
  engine.input(message.as_ref());
  sha256::Hash::from_engine(engine).to_byte_array()
}

/// Create the `to_spend` transaction.
pub fn create_to_spend(address: &Address, message: impl AsRef<[u8]>) -> Transaction {
  create_to_spend_from_script(&address.script_pubkey(), message)
}

/// Create the `to_spend` transaction from a raw script pubkey.
pub fn create_to_spend_from_script(
  script_pubkey: &ScriptBuf,
  message: impl AsRef<[u8]>,
) -> Transaction {
  Transaction {
    version: Version(0),
    lock_time: LockTime::ZERO,
    input: vec![TxIn {
      previous_output: OutPoint {
        txid: "0000000000000000000000000000000000000000000000000000000000000000"
          .parse()
          .unwrap(),
        vout: 0xFFFFFFFF,
      },
      script_sig: bitcoin::script::Builder::new()
        .push_int(0)
        .push_slice::<&PushBytes>(
          tagged_hash(BIP322_TAG, message)
            .as_slice()
            .try_into()
            .unwrap(),
        )
        .into_script(),
      sequence: Sequence(0),
      witness: Witness::new(),
    }],
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: script_pubkey.clone(),
    }],
  }
}

/// Create the unsigned `to_sign` PSBT for a single-input full proof.
///
/// This is a low-level builder: it does not set the `scriptSig` (required for
/// P2SH and P2PKH spends) and does not set the PSBT message field (`0x09`).
/// For a PSBT to hand to a signer or wallet, use [`crate::create_bip322_psbt`],
/// which sets field `0x09` and the script metadata a signer needs. To build a
/// final `to_sign` [`Transaction`] directly (including `scriptSig`), use
/// [`create_to_sign_tx`].
///
/// Validates that `to_spend` matches the BIP-322 virtual transaction format,
/// returning [`Error::ToSpendInvalid`] otherwise.
pub fn create_to_sign(
  to_spend: &Transaction,
  witness: Option<Witness>,
  locks: LockParams,
) -> Result<Psbt> {
  if !is_valid_to_spend(to_spend) {
    return Err(Error::ToSpendInvalid);
  }

  let mut psbt = Psbt::from_unsigned_tx(to_sign_transaction(to_spend, &[], locks))
    .expect("unsigned transaction has empty script_sigs and witnesses");

  psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
  psbt.inputs[0].final_script_witness = witness;

  Ok(psbt)
}

/// Create a `to_sign` [`Transaction`] directly from its `scriptSig`, witness,
/// and timelocks, without a PSBT round-trip.
///
/// Pass an empty `ScriptBuf` for `script_sig` on native SegWit and Taproot
/// spends; P2SH and P2PKH spends push their redeem script (or signature and
/// public key) in `script_sig`.
pub fn create_to_sign_tx(
  to_spend: &Transaction,
  script_sig: ScriptBuf,
  witness: Witness,
  locks: LockParams,
) -> Result<Transaction> {
  if !is_valid_to_spend(to_spend) {
    return Err(Error::ToSpendInvalid);
  }

  let mut tx = to_sign_transaction(to_spend, &[], locks);
  tx.input[0].script_sig = script_sig;
  tx.input[0].witness = witness;
  Ok(tx)
}

fn is_valid_to_spend(to_spend: &Transaction) -> bool {
  let [input] = to_spend.input.as_slice() else {
    return false;
  };
  let [output] = to_spend.output.as_slice() else {
    return false;
  };
  let script = input.script_sig.as_bytes();

  to_spend.version == Version(0)
    && to_spend.lock_time == LockTime::ZERO
    && input.previous_output.is_null()
    && input.sequence == Sequence(0)
    && input.witness.is_empty()
    && script.len() == 34
    && script[0] == opcodes::OP_0.to_u8()
    && script[1] == opcodes::all::OP_PUSHBYTES_32.to_u8()
    && output.value == Amount::ZERO
}

/// The unsigned `to_sign` transaction: the challenge input, then one input
/// per proven outpoint, and the single OP_RETURN output.
fn to_sign_transaction(
  to_spend: &Transaction,
  proof_inputs: &[ProofInput],
  locks: LockParams,
) -> Transaction {
  let challenge = TxIn {
    previous_output: OutPoint {
      txid: to_spend.compute_txid(),
      vout: 0,
    },
    script_sig: ScriptBuf::new(),
    sequence: locks.sequence,
    witness: Witness::new(),
  };

  let proofs = proof_inputs.iter().map(|input| TxIn {
    previous_output: input.outpoint,
    script_sig: ScriptBuf::new(),
    sequence: Sequence::ZERO,
    witness: Witness::new(),
  });

  Transaction {
    version: locks.version(),
    lock_time: locks.lock_time,
    input: std::iter::once(challenge).chain(proofs).collect(),
    output: vec![TxOut {
      value: Amount::ZERO,
      script_pubkey: op_return(),
    }],
  }
}

/// Builds the unsigned PSBT for a full proof or proof of funds: the
/// `to_sign` transaction, the message field, and the UTXO fields BIP-174
/// requires of every input. Shared by [`sign_pof`] and
/// [`create_bip322_psbt`]; returns `to_spend` alongside.
pub(crate) fn create_proof_psbt(
  address: &Address,
  message: &str,
  witness_script: Option<&ScriptBuf>,
  proof_inputs: &[ProofInput],
  locks: LockParams,
) -> Result<(Transaction, Psbt)> {
  check_input_count(proof_inputs.len().saturating_add(1))?;

  let to_spend = create_to_spend(address, message);
  let unsigned = to_sign_transaction(&to_spend, proof_inputs, locks);
  validate_outpoints(&unsigned)?;
  let mut psbt = Psbt::from_unsigned_tx(unsigned).map_err(|_| Error::ToSignInvalid)?;

  // rust-bitcoin has no typed field for PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE
  // yet, so it goes in the unknown map. Switch once upstream adds one.
  psbt
    .unknown
    .insert(signed_message_key(), message.as_bytes().to_vec());

  // BIP-174: a segwit challenge carries its witness_utxo, a legacy one the
  // full to_spend transaction.
  let challenge = &to_spend.output[0].script_pubkey;
  let redeem_script = witness_script.map(|script| p2sh_redeem_script(challenge, script));
  if spends_witness(challenge, redeem_script.as_deref()) {
    psbt.inputs[0].witness_utxo = Some(to_spend.output[0].clone());
  } else {
    psbt.inputs[0].non_witness_utxo = Some(to_spend.clone());
  }

  let mut total = Amount::ZERO;
  for (index, input) in proof_inputs.iter().enumerate() {
    total =
      checked_add_money(total, input.prevout.value).ok_or_else(|| Error::InvalidProofInput {
        index,
        reason: "proven value exceeds MAX_MONEY".into(),
      })?;
    set_proof_input_utxo(&mut psbt.inputs[index + 1], input, index)?;
  }

  Ok((to_spend, psbt))
}

/// Sets the UTXO field a proof input requires per BIP-174, validating
/// `prev_tx` against the outpoint for legacy inputs.
fn set_proof_input_utxo(
  psbt_input: &mut bitcoin::psbt::Input,
  input: &ProofInput,
  index: usize,
) -> Result<()> {
  let script_pubkey = &input.prevout.script_pubkey;
  let redeem_script = input
    .witness_script
    .as_ref()
    .map(|script| p2sh_redeem_script(script_pubkey, script));
  if spends_witness(script_pubkey, redeem_script.as_deref()) {
    psbt_input.witness_utxo = Some(input.prevout.clone());
    return Ok(());
  }

  let invalid = |reason: &str| Error::InvalidProofInput {
    index,
    reason: reason.into(),
  };

  let prev_tx = input
    .prev_tx
    .as_ref()
    .ok_or_else(|| invalid("legacy input requires prev_tx"))?;

  if prev_tx.total_size() > MAX_ENCODING_SIZE {
    return Err(invalid("prev_tx exceeds maximum PSBT value size"));
  }

  if prev_tx.compute_txid() != input.outpoint.txid {
    return Err(invalid("prev_tx txid does not match outpoint"));
  }

  let claimed = prev_tx
    .output
    .get(input.outpoint.vout as usize)
    .ok_or_else(|| invalid("outpoint vout exceeds prev_tx outputs"))?;

  if *claimed != input.prevout {
    return Err(invalid("prevout does not match prev_tx output"));
  }

  psbt_input.non_witness_utxo = Some(prev_tx.clone());

  Ok(())
}

/// Rejects an address the simple format cannot prove. Per BIP-322, the simple
/// format is restricted to `P2WPKH`, `P2WSH`, and `P2TR`.
pub(crate) fn require_simple_format(address: &Address) -> Result<()> {
  let spk = address.script_pubkey();
  if !(spk.is_p2wpkh() || spk.is_p2wsh() || spk.is_p2tr()) {
    return Err(Error::SimpleFormatUnsupported {
      address: address.to_string(),
    });
  }
  Ok(())
}

/// The bare `OP_RETURN` script of `to_sign`'s only output.
pub(crate) fn op_return() -> ScriptBuf {
  ScriptBuf::builder()
    .push_opcode(opcodes::all::OP_RETURN)
    .into_script()
}

/// Whether `outputs` is exactly `to_sign`'s single zero-value bare
/// `OP_RETURN` output.
pub(crate) fn is_bip322_output(outputs: &[TxOut]) -> bool {
  matches!(outputs, [output] if output.value == Amount::ZERO && output.script_pubkey == op_return())
}

/// The key of the PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE field.
pub(crate) fn signed_message_key() -> bitcoin::psbt::raw::Key {
  bitcoin::psbt::raw::Key {
    type_value: PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE,
    key: Vec::new(),
  }
}

/// Extracts `PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE` (`0x09`) if present,
/// rejecting any `0x09` entry carrying non-empty key data per BIP-174 / BIP-322.
pub(crate) fn signed_message_field(psbt: &Psbt) -> Result<Option<&[u8]>> {
  let mut found = None;
  for (key, value) in &psbt.unknown {
    if key.type_value == PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE {
      if !key.key.is_empty() {
        return Err(Error::ToSignInvalid);
      }
      found = Some(value.as_slice());
    }
  }
  Ok(found)
}

/// The BIP-137 double-SHA256 message hash for arbitrary message bytes.
pub(crate) fn signed_msg_hash_bytes(message: impl AsRef<[u8]>) -> bitcoin::hashes::sha256d::Hash {
  let message = message.as_ref();
  let mut engine = bitcoin::hashes::sha256d::Hash::engine();
  engine.input(bitcoin::sign_message::BITCOIN_SIGNED_MSG_PREFIX);
  bitcoin::consensus::encode::VarInt(message.len() as u64)
    .consensus_encode(&mut engine)
    .expect("hash engines do not fail");
  engine.input(message);
  bitcoin::hashes::sha256d::Hash::from_engine(engine)
}

/// Whether `encoded` begins with Base64-encoded PSBT magic (`b"psbt\xff"`),
/// checked on the stack from the first 8 characters without allocating.
pub(crate) fn has_base64_psbt_magic(encoded: &str) -> bool {
  let Some(prefix) = encoded.as_bytes().get(..8) else {
    return false;
  };
  let mut decoded = [0u8; 6];
  matches!(
    general_purpose::STANDARD.decode_slice(prefix, &mut decoded),
    Ok(n) if n >= 5 && decoded.starts_with(b"psbt\xff")
  )
}

/// Expected BIP-322 prefix domain when decoding an encoded signature string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExpectedPrefix {
  Simple,
  Full,
  ProofOfFunds,
  Legacy,
  Unprefixed,
}

impl ExpectedPrefix {
  const fn prefix(self) -> Option<&'static str> {
    match self {
      Self::Simple => Some(SIMPLE_SIGNATURE_PREFIX),
      Self::Full => Some(FULL_SIGNATURE_PREFIX),
      Self::ProofOfFunds => Some(POF_SIGNATURE_PREFIX),
      Self::Legacy | Self::Unprefixed => None,
    }
  }

  const fn name(self) -> &'static str {
    match self {
      Self::Simple => Variant::Simple.as_str(),
      Self::Full => Variant::Full.as_str(),
      Self::ProofOfFunds => Variant::ProofOfFunds.as_str(),
      Self::Legacy => Variant::Legacy.as_str(),
      Self::Unprefixed => "unprefixed",
    }
  }
}

/// Strips the variant prefix from an encoded proof, checks `max_encoded_size`
/// (returning `Ok(None)` when exceeded), and decodes the Base64 payload,
/// returning both the stripped payload text and its decoded bytes. `context`
/// builds the decode error from the truncated payload text.
pub(crate) fn decode_bounded_payload<C>(
  encoded: &str,
  expected: ExpectedPrefix,
  max_encoded_size: usize,
  context: impl FnOnce(String) -> C,
) -> Result<Option<(&str, Vec<u8>)>>
where
  C: snafu::IntoError<Error, Source = base64::DecodeError>,
{
  let payload = strip_variant_prefix(encoded, expected)?;
  if payload.len() > max_encoded_size {
    return Ok(None);
  }
  let bytes = general_purpose::STANDARD
    .decode(payload)
    .with_context(|_| context(error::truncate_for_error(payload)))?;
  Ok(Some((payload, bytes)))
}

/// Variant detected from an explicit BIP-322 prefix or Base64 PSBT magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrefixedVariant {
  Simple,
  Full,
  ProofOfFunds,
}

impl PrefixedVariant {
  pub(crate) const fn prefix(self) -> &'static str {
    match self {
      Self::Simple => SIMPLE_SIGNATURE_PREFIX,
      Self::Full => FULL_SIGNATURE_PREFIX,
      Self::ProofOfFunds => POF_SIGNATURE_PREFIX,
    }
  }

  pub(crate) const fn into_variant(self) -> Variant {
    match self {
      Self::Simple => Variant::Simple,
      Self::Full => Variant::Full,
      Self::ProofOfFunds => Variant::ProofOfFunds,
    }
  }
}

/// Splits a BIP-322 variant prefix (`smp`, `ful`, or `pof`) when `signature` is
/// not Base64-aligned (`len % 4 != 0`).
///
/// Standard padded Base64 always has `len % 4 == 0`, whereas a prefixed
/// BIP-322 signature (`smp`/`ful`/`pof` + padded Base64) has `len % 4 == 3`.
/// Ignoring prefixes when `signature.len() % 4 == 0` prevents valid unprefixed
/// Base64 payloads that happen to start with `"smp"`, `"ful"`, or `"pof"` from
/// being misclassified as prefixed.
pub(crate) fn split_variant_prefix(signature: &str) -> Option<(PrefixedVariant, &str)> {
  if signature.len() % 4 == 0 {
    return None;
  }
  for variant in [
    PrefixedVariant::Simple,
    PrefixedVariant::Full,
    PrefixedVariant::ProofOfFunds,
  ] {
    if let Some(rest) = signature.strip_prefix(variant.prefix()) {
      return Some((variant, rest));
    }
  }
  None
}

/// Strips the variant prefix, rejecting a signature encoded for a different variant.
/// An unprefixed signature is returned unchanged.
pub(crate) fn strip_variant_prefix(signature: &str, expected: ExpectedPrefix) -> Result<&str> {
  if let Some((variant, rest)) = split_variant_prefix(signature) {
    if Some(variant.prefix()) != expected.prefix() {
      return Err(Error::SignatureVariantMismatch {
        expected: expected.name().into(),
        found: variant.into_variant().as_str().into(),
      });
    }
    return Ok(rest);
  }

  Ok(signature)
}
