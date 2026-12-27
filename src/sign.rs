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
  /// Witness script (for P2WSH or P2SH-P2WSH) or redeem script (for bare P2SH
  /// multisig). Not needed for P2WPKH, P2TR, or P2SH-P2WPKH (derived from the
  /// key).
  pub witness_script: Option<&'a ScriptBuf>,
  /// Timelocks for `to_sign` (`nLockTime` and first-input `nSequence`).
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

/// Signs a message in the BIP-137 legacy format and returns [`Proof::Legacy`].
///
/// Per BIP-322 v2.2.0, legacy signatures are restricted to P2PKH addresses.
/// `message` may be arbitrary bytes (not restricted to UTF-8). Call
/// `.to_string()` on the returned [`Proof`] for the Base64 encoding.
pub fn sign_legacy(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_key: &PrivateKey,
) -> Result<Proof> {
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

  Ok(Proof::Legacy(MessageSignature::new(
    recoverable,
    pubkey.compressed,
  )))
}

/// Signs a BIP-322 simple proof and returns [`Proof::Simple`].
///
/// The simple variant is restricted to native SegWit addresses (`P2WPKH`,
/// `P2WSH`, `P2TR`) without timelocks. Use `witness_script` for `P2WSH`
/// multisig scripts; pass `None` for single-sig `P2WPKH`/`P2TR`. Call
/// `.to_string()` on the returned [`Proof`] for the canonical `smp`-prefixed
/// Base64 signature.
pub fn sign_simple(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
) -> Result<Proof> {
  require_simple_format(address)?;

  let tx = sign_full_tx(
    address,
    message,
    private_keys,
    SignOptions {
      witness_script,
      locks: LockParams::default(),
    },
  )?;

  Ok(Proof::Simple(
    tx.input
      .into_iter()
      .next()
      .expect("to_sign has a challenge input")
      .witness,
  ))
}

/// Signs a BIP-322 full proof with default timelocks (`nLockTime = 0`,
/// `nSequence = 0`) and returns [`Proof::Full`].
///
/// Supports all script types (`P2WPKH`, `P2WSH`, `P2TR`, `P2SH-P2WPKH`,
/// `P2SH-P2WSH`, `P2SH` multisig, `P2PKH`). For custom timelocks, use
/// [`sign_full_with_options`]. Call `.to_string()` on the returned [`Proof`]
/// for the canonical `ful`-prefixed Base64 signature.
pub fn sign_full(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
) -> Result<Proof> {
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
/// witness script) and returns [`Proof::Full`].
pub fn sign_full_with_options(
  address: &Address,
  message: impl AsRef<[u8]>,
  private_keys: &[PrivateKey],
  options: SignOptions,
) -> Result<Proof> {
  sign_full_tx(address, message, private_keys, options).map(Proof::Full)
}

fn sign_full_tx(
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

  let secp = Secp256k1::new();
  let prevout = to_spend.output[0].clone();
  sign_input(
    &secp,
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

/// Signs a BIP-322 proof of funds with default timelocks and returns
/// [`Proof::ProofOfFunds`].
///
/// `message` must be UTF-8 because BIP-174 / BIP-322 embeds it in the PSBT
/// global field `PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE` (`0x09`), which is
/// specified as a UTF-8 string. Call `.to_string()` on the returned [`Proof`]
/// for the canonical `pof`-prefixed Base64 signature.
pub fn sign_pof(
  address: &Address,
  message: &str,
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
  inputs: &[ProofInput],
) -> Result<Proof> {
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
/// and/or challenge witness script) and returns [`Proof::ProofOfFunds`].
pub fn sign_pof_with_options(
  address: &Address,
  message: &str,
  private_keys: &[PrivateKey],
  inputs: &[ProofInput],
  options: SignOptions,
) -> Result<Proof> {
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

  let secp = Secp256k1::new();
  sign_input(
    &secp,
    &mut to_sign,
    &prevouts,
    private_keys,
    options.witness_script,
    0,
  )?;

  for (proof_index, input) in inputs.iter().enumerate() {
    sign_input(
      &secp,
      &mut to_sign,
      &prevouts,
      &input.private_keys,
      input.witness_script.as_ref(),
      proof_index + 1,
    )?;
  }

  validate_weight(&extract_tx_from_ref(&to_sign))?;
  Ok(Proof::ProofOfFunds(to_sign))
}
