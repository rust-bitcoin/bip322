use super::*;

mod input;

pub(crate) use self::input::*;

/// Extra UTXO included in a proof of funds.
#[derive(Clone, Debug)]
pub struct ProofInput {
  /// The outpoint of the UTXO being proven
  pub outpoint: OutPoint,
  /// The previous output being spent
  pub prevout: TxOut,
  /// Full previous transaction for this input's outpoint. Required for every
  /// legacy (non-segwit) input when constructing a proof. Verification may
  /// additionally inherit this data from an earlier input in the same PSBT.
  pub prev_tx: Option<Transaction>,
  /// Key(s) that satisfy the input: one for single-sig, `m` for an `m`-of-`n` multisig
  pub private_keys: Vec<PrivateKey>,
  /// Witness/redeem script.
  pub witness_script: Option<ScriptBuf>,
}

/// Optional parameters for full, proof-of-funds, and PSBT signing: a witness
/// or redeem script and timelocks.
///
/// Defaults to no witness script and zero timelocks (`LockParams::default()`),
/// which produces a standard `nVersion = 0`, `nLockTime = 0`, `nSequence = 0`
/// BIP-322 proof.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SignOptions<'a> {
  /// Witness script (for P2WSH) or redeem script (for bare P2SH multisig).
  /// Not needed for P2WPKH, P2TR, or P2SH-P2WPKH (derived from the key).
  pub witness_script: Option<&'a ScriptBuf>,
  /// Timelocks for `to_sign`. Must remain at `LockParams::default()` for
  /// simple-format proofs (simple proofs never carry timelocks).
  pub locks: LockParams,
}

impl<'a> SignOptions<'a> {
  /// Creates default options (no witness script, zero timelocks).
  pub fn new() -> Self {
    Self::default()
  }

  /// Sets the witness or redeem script for a multisig/script spend.
  pub fn witness_script(mut self, script: &'a ScriptBuf) -> Self {
    self.witness_script = Some(script);
    self
  }

  /// Sets `to_sign`'s timelocks (`lock_time` and `sequence`).
  pub fn locks(mut self, locks: LockParams) -> Self {
    self.locks = locks;
    self
  }

  /// Sets `to_sign`'s `nLockTime` (time T at which the proof becomes valid).
  pub fn lock_time(mut self, lock_time: LockTime) -> Self {
    self.locks.lock_time = lock_time;
    self
  }

  /// Sets `to_sign`'s first-input `nSequence` (age S).
  pub fn sequence(mut self, sequence: Sequence) -> Self {
    self.locks.sequence = sequence;
    self
  }
}

/// Signs a message in the BIP-137 legacy format and returns the signature.
///
/// Per BIP-322 v2.2.0, legacy signatures are only supported for P2PKH
/// addresses. `message` may be arbitrary bytes (not restricted to UTF-8).
pub fn sign_legacy(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_key: &PrivateKey,
) -> Result<MessageSignature> {
  if !matches!(address.to_address_data(), AddressData::P2pkh { .. }) {
    return Err(Error::UnsupportedAddress {
      address: address.to_string(),
    });
  }

  let secp = Secp256k1::new();
  let pubkey = private_key.public_key(&secp);

  if address.script_pubkey() != ScriptBuf::new_p2pkh(&pubkey.pubkey_hash()) {
    return Err(Error::PublicKeyMismatch);
  }

  let msg = Message::from_digest(signed_msg_hash_bytes(message).to_byte_array());

  let recoverable = secp.sign_ecdsa_recoverable(&msg, &private_key.inner);

  Ok(MessageSignature::new(recoverable, pubkey.compressed))
}

/// Signs a BIP-137 legacy proof and returns its standard Base64 encoding
/// (65-byte compact recoverable signature, unprefixed).
pub fn sign_legacy_encoded(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_key: &PrivateKey,
) -> Result<String> {
  Ok(general_purpose::STANDARD.encode(sign_legacy(address, message, private_key)?.serialize()))
}

/// Signs a BIP-322 simple proof and returns the witness.
///
/// The simple format is restricted to native SegWit addresses (`P2WPKH`,
/// `P2WSH`, `P2TR`) and never carries timelocks. Use `witness_script` for
/// `P2WSH` multisig scripts; pass `None` for single-sig `P2WPKH`/`P2TR`.
pub fn sign_simple(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
) -> Result<Witness> {
  require_simple_format(address)?;

  let tx = sign_full(address, message, private_keys, witness_script)?;

  Ok(tx.input[0].witness.clone())
}

/// Signs a BIP-322 simple proof and returns its Base64 encoding with the `smp`
/// prefix.
pub fn sign_simple_encoded(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
) -> Result<String> {
  Ok(Proof::Simple(sign_simple(address, message, private_keys, witness_script)?).to_string())
}

/// Signs a BIP-322 full proof with default timelocks (`nLockTime = 0`,
/// `nSequence = 0`) and returns the `to_sign` transaction.
///
/// Supports all script types (`P2WPKH`, `P2WSH`, `P2TR`, `P2SH-P2WPKH`,
/// `P2SH-P2WSH`, `P2SH` multisig, `P2PKH`). For custom timelocks or to pass a
/// script via [`SignOptions`], use [`sign_full_with_options`]. To get the
/// encoded string directly, convert with `Proof::from(tx).to_string()` or use
/// [`sign_full_encoded`].
pub fn sign_full(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
) -> Result<Transaction> {
  sign_full_with_options(
    address,
    message,
    private_keys,
    SignOptions {
      witness_script,
      locks: LockParams::default(),
    },
  )
}

/// Signs a BIP-322 full proof with custom [`SignOptions`] (timelocks and/or
/// witness script) and returns the `to_sign` transaction.
pub fn sign_full_with_options(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  options: SignOptions,
) -> Result<Transaction> {
  if private_keys.is_empty() {
    return Err(Error::NoPrivateKeys);
  }

  let to_spend = create_to_spend(address, &message);
  let mut to_sign = create_to_sign(&to_spend, None, options.locks)?;

  let prevout = to_spend.output[0].clone();
  sign_input(
    &mut to_sign,
    &[prevout],
    private_keys,
    options.witness_script,
    0,
  )?;

  let to_sign = to_sign.extract_tx().context(error::TransactionExtract)?;
  validate_weight(&to_sign)?;
  Ok(to_sign)
}

/// Signs a BIP-322 full proof with default timelocks and returns its Base64
/// encoding with the `ful` prefix.
pub fn sign_full_encoded(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
) -> Result<String> {
  Ok(Proof::Full(sign_full(address, message, private_keys, witness_script)?).to_string())
}

/// Signs a BIP-322 proof of funds with default timelocks and returns the
/// finalized PSBT.
///
/// `message` must be UTF-8 because BIP-174 / BIP-322 embeds it in the PSBT
/// global field `PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE` (`0x09`), which is
/// specified as a UTF-8 string. Use `&[u8]`-accepting [`sign_full`] for binary
/// non-UTF-8 messages.
///
/// Note that the PSBT returned by `sign_pof` also serves as the verifier
/// input for `verify_pof` (its UTXO fields carry the claimed prevouts), so
/// keeping them in the proof is intentional.
pub fn sign_pof(
  address: &Address,
  message: &str,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
  inputs: &[ProofInput],
) -> Result<Psbt> {
  sign_pof_with_options(
    address,
    message,
    private_keys,
    inputs,
    SignOptions {
      witness_script,
      locks: LockParams::default(),
    },
  )
}

/// Signs a BIP-322 proof of funds with custom [`SignOptions`] (timelocks
/// and/or challenge witness script) and returns the finalized PSBT.
pub fn sign_pof_with_options(
  address: &Address,
  message: &str,
  private_keys: &[PrivateKey],
  inputs: &[ProofInput],
  options: SignOptions,
) -> Result<Psbt> {
  if private_keys.is_empty() {
    return Err(Error::NoPrivateKeys);
  }

  if inputs.is_empty() {
    return Err(Error::NoProofInputs);
  }

  let (to_spend, mut to_sign) = create_proof_psbt(
    address,
    message,
    options.witness_script,
    inputs,
    options.locks,
  )?;

  let prevouts: Vec<TxOut> = std::iter::once(to_spend.output[0].clone())
    .chain(inputs.iter().map(|input| input.prevout.clone()))
    .collect();

  sign_input(
    &mut to_sign,
    &prevouts,
    private_keys,
    options.witness_script,
    0,
  )?;

  for (proof_index, input) in inputs.iter().enumerate() {
    sign_input(
      &mut to_sign,
      &prevouts,
      &input.private_keys,
      input.witness_script.as_ref(),
      proof_index + 1,
    )?;
  }

  validate_weight(&to_sign.clone().extract_tx_unchecked_fee_rate())?;
  Ok(to_sign)
}

/// Signs a BIP-322 proof of funds and returns its Base64 encoding with the
/// `pof` prefix. See [`sign_pof`] for UTF-8 and UTXO-set caveats.
pub fn sign_pof_encoded(
  address: &Address,
  message: &str,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
  inputs: &[ProofInput],
) -> Result<String> {
  let psbt = sign_pof(address, message, private_keys, witness_script, inputs)?;
  Ok(Proof::ProofOfFunds(psbt).to_string())
}
