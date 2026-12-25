use super::*;

/// Signs input.
pub(super) fn sign_input(
  to_sign: &mut Psbt,
  prevouts: &[TxOut],
  private_keys: &[PrivateKey],
  witness_script: Option<&ScriptBuf>,
  input_index: usize,
) -> Result<()> {
  if private_keys.is_empty() {
    return Err(Error::NoPrivateKeys);
  }

  let spk = &prevouts[input_index].script_pubkey;

  let witness = if spk.is_p2tr() {
    create_message_signature_taproot(
      to_sign,
      single_key(private_keys)?,
      prevouts,
      input_index,
      default_aux_rand(),
    )?
  } else if spk.is_p2wsh() {
    let ws = witness_script.ok_or(Error::InvalidWitness)?;

    create_message_signature_p2wsh(
      to_sign,
      private_keys,
      ws,
      &prevouts[input_index],
      input_index,
    )?
  } else if spk.is_p2wpkh() {
    create_message_signature_p2wpkh(
      to_sign,
      single_key(private_keys)?,
      &prevouts[input_index],
      input_index,
    )?
  } else if spk.is_p2sh() {
    match witness_script {
      Some(ws) => {
        let p2wsh_redeem = ScriptBuf::new_p2wsh(&ws.wscript_hash());

        if *spk == ScriptBuf::new_p2sh(&ws.script_hash()) {
          sign_p2sh_multisig(to_sign, private_keys, ws, input_index)?
        } else if *spk == ScriptBuf::new_p2sh(&p2wsh_redeem.script_hash()) {
          sign_p2sh_p2wsh(
            to_sign,
            private_keys,
            ws,
            &p2wsh_redeem,
            prevouts[input_index].value,
            input_index,
          )?
        } else {
          return Err(Error::WitnessScriptMismatch);
        }
      }
      None => create_message_signature_p2sh_p2wpkh(
        to_sign,
        single_key(private_keys)?,
        &prevouts[input_index],
        input_index,
      )?,
    }
  } else if spk.is_p2pkh() {
    create_message_signature_p2pkh(
      to_sign,
      single_key(private_keys)?,
      &prevouts[input_index],
      input_index,
    )?
  } else {
    return Err(Error::UnsupportedScriptPubkey {
      script_pubkey: spk.clone(),
    });
  };

  if !witness.is_empty() {
    to_sign.inputs[input_index].final_script_witness = Some(witness);
  }

  Ok(())
}

/// Sign for native P2WPKH inputs.
pub fn create_message_signature_p2wpkh(
  to_sign: &Psbt,
  private_key: &PrivateKey,
  prevout: &TxOut,
  input_index: usize,
) -> Result<Witness> {
  if input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  let secp = Secp256k1::new();
  let pub_key = private_key.public_key(&secp);
  let p2wpkh_script = ScriptBuf::new_p2wpkh(
    &pub_key
      .wpubkey_hash()
      .context(error::UncompressedPublicKey)?,
  );

  if prevout.script_pubkey != p2wpkh_script {
    return Err(Error::PublicKeyMismatch);
  }

  sign_p2wpkh_witness(
    to_sign,
    &secp,
    private_key,
    &pub_key,
    &p2wpkh_script,
    prevout.value,
    input_index,
  )
}

/// Sign for P2SH-wrapped P2WPKH inputs, setting `final_script_sig` on
/// `to_sign` and returning the witness.
pub fn create_message_signature_p2sh_p2wpkh(
  to_sign: &mut Psbt,
  private_key: &PrivateKey,
  prevout: &TxOut,
  input_index: usize,
) -> Result<Witness> {
  if input_index >= to_sign.inputs.len() || input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  let secp = Secp256k1::new();
  let pub_key = private_key.public_key(&secp);
  let p2wpkh_script = ScriptBuf::new_p2wpkh(
    &pub_key
      .wpubkey_hash()
      .context(error::UncompressedPublicKey)?,
  );

  if prevout.script_pubkey != ScriptBuf::new_p2sh(&p2wpkh_script.script_hash()) {
    return Err(Error::PublicKeyMismatch);
  }

  let witness = sign_p2wpkh_witness(
    to_sign,
    &secp,
    private_key,
    &pub_key,
    &p2wpkh_script,
    prevout.value,
    input_index,
  )?;

  to_sign.inputs[input_index].final_script_sig = Some(push_only_script(&p2wpkh_script));

  Ok(witness)
}

fn sign_p2wpkh_witness(
  to_sign: &Psbt,
  secp: &Secp256k1<secp256k1::All>,
  private_key: &PrivateKey,
  pub_key: &PublicKey,
  p2wpkh_script: &Script,
  value: Amount,
  input_index: usize,
) -> Result<Witness> {
  let sighash_type = EcdsaSighashType::All;
  let mut sighash_cache = SighashCache::new(to_sign.unsigned_tx.clone());

  let sighash = sighash_cache
    .p2wpkh_signature_hash(input_index, p2wpkh_script, value, sighash_type)
    .map_err(|_| Error::ToSignInvalid)?;

  let signature = secp.sign_ecdsa(
    &secp256k1::Message::from_digest_slice(sighash.as_ref())
      .expect("should be cryptographically secure hash"),
    &private_key.inner,
  );

  let mut witness = Witness::new();
  witness.push(
    bitcoin::ecdsa::Signature {
      signature,
      sighash_type,
    }
    .to_vec(),
  );
  witness.push(pub_key.to_bytes());

  Ok(witness)
}

/// Sign for taproot inputs
pub fn create_message_signature_taproot(
  to_sign: &Psbt,
  private_key: &PrivateKey,
  prevouts: &[TxOut],
  input_index: usize,
  aux_rand: Option<[u8; 32]>,
) -> Result<Witness> {
  if input_index >= to_sign.inputs.len()
    || input_index >= to_sign.unsigned_tx.input.len()
    || prevouts.len() != to_sign.unsigned_tx.input.len()
  {
    return Err(Error::ToSignInvalid);
  }

  let mut to_sign = to_sign.clone();

  let secp = Secp256k1::new();
  let key_pair = Keypair::from_secret_key(&secp, &private_key.inner);

  let (x_only_public_key, _parity) = XOnlyPublicKey::from_keypair(&key_pair);
  to_sign.inputs[input_index].tap_internal_key = Some(x_only_public_key);

  let sighash_type = TapSighashType::All;

  let mut sighash_cache = SighashCache::new(to_sign.unsigned_tx.clone());

  let sighash = sighash_cache
    .taproot_key_spend_signature_hash(input_index, &sighash::Prevouts::All(prevouts), sighash_type)
    .map_err(|_| Error::ToSignInvalid)?;

  let key_pair = key_pair
    .tap_tweak(&secp, to_sign.inputs[input_index].tap_merkle_root)
    .to_keypair();

  let (output_key, _parity) = XOnlyPublicKey::from_keypair(&key_pair);
  if prevouts[input_index].script_pubkey
    != ScriptBuf::new_p2tr_tweaked(output_key.dangerous_assume_tweaked())
  {
    return Err(Error::PublicKeyMismatch);
  }

  let signature = if let Some(aux_rand) = aux_rand {
    secp.sign_schnorr_with_aux_rand(
      &secp256k1::Message::from_digest_slice(sighash.as_ref())
        .expect("should be cryptographically secure hash"),
      &key_pair,
      &aux_rand,
    )
  } else {
    secp.sign_schnorr_no_aux_rand(
      &secp256k1::Message::from_digest_slice(sighash.as_ref())
        .expect("should be cryptographically secure hash"),
      &key_pair,
    )
  };

  let witness = sighash_cache
    .witness_mut(input_index)
    .ok_or(Error::ToSignInvalid)?;

  witness.push(
    bitcoin::taproot::Signature {
      signature,
      sighash_type,
    }
    .to_vec(),
  );

  Ok(witness.to_owned())
}

/// Sign for native P2WSH multisig inputs.
pub fn create_message_signature_p2wsh(
  to_sign: &Psbt,
  private_keys: &[PrivateKey],
  witness_script: &ScriptBuf,
  prevout: &TxOut,
  input_index: usize,
) -> Result<Witness> {
  if input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  if prevout.script_pubkey != ScriptBuf::new_p2wsh(&witness_script.wscript_hash()) {
    return Err(Error::WitnessScriptMismatch);
  }

  sign_p2wsh_witness(
    to_sign,
    private_keys,
    witness_script,
    prevout.value,
    input_index,
  )
}

/// Sign for P2SH-wrapped P2WSH multisig inputs, setting `final_script_sig` on
/// `to_sign` and returning the witness.
pub fn create_message_signature_p2sh_p2wsh(
  to_sign: &mut Psbt,
  private_keys: &[PrivateKey],
  witness_script: &ScriptBuf,
  prevout: &TxOut,
  input_index: usize,
) -> Result<Witness> {
  if input_index >= to_sign.inputs.len() || input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  let p2wsh_redeem = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());
  if prevout.script_pubkey != ScriptBuf::new_p2sh(&p2wsh_redeem.script_hash()) {
    return Err(Error::WitnessScriptMismatch);
  }

  sign_p2sh_p2wsh(
    to_sign,
    private_keys,
    witness_script,
    &p2wsh_redeem,
    prevout.value,
    input_index,
  )
}

fn sign_p2sh_p2wsh(
  to_sign: &mut Psbt,
  private_keys: &[PrivateKey],
  witness_script: &ScriptBuf,
  p2wsh_redeem: &Script,
  value: Amount,
  input_index: usize,
) -> Result<Witness> {
  if input_index >= to_sign.inputs.len() || input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  let witness = sign_p2wsh_witness(to_sign, private_keys, witness_script, value, input_index)?;

  to_sign.inputs[input_index].final_script_sig = Some(push_only_script(p2wsh_redeem));

  Ok(witness)
}

fn sign_p2wsh_witness(
  to_sign: &Psbt,
  private_keys: &[PrivateKey],
  witness_script: &ScriptBuf,
  value: Amount,
  input_index: usize,
) -> Result<Witness> {
  let secp = Secp256k1::new();
  let sighash_type = EcdsaSighashType::All;
  let mut sighash_cache = SighashCache::new(to_sign.unsigned_tx.clone());

  let sighash = sighash_cache
    .p2wsh_signature_hash(input_index, witness_script, value, sighash_type)
    .map_err(|_| Error::ToSignInvalid)?;

  let message = secp256k1::Message::from_digest_slice(sighash.as_ref())
    .expect("should be cryptographically secure hash");

  let mut witness = Witness::new();
  witness.push::<&[u8]>(&[]);

  let signatures = ordered_multisig_signatures(&secp, witness_script, private_keys, &message)?;

  for signature in signatures {
    witness.push(signature)
  }

  witness.push(witness_script.as_bytes());

  Ok(witness)
}

/// Sign for bare P2SH multisig inputs, setting `final_script_sig` on `to_sign`
/// and returning an empty witness.
pub fn create_message_signature_p2sh_multisig(
  to_sign: &mut Psbt,
  private_keys: &[PrivateKey],
  redeem_script: &ScriptBuf,
  prevout: &TxOut,
  input_index: usize,
) -> Result<Witness> {
  if redeem_script.len() > MAX_SCRIPT_ELEMENT_SIZE {
    return Err(Error::InvalidWitness);
  }

  if input_index >= to_sign.inputs.len() || input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  if prevout.script_pubkey != ScriptBuf::new_p2sh(&redeem_script.script_hash()) {
    return Err(Error::WitnessScriptMismatch);
  }

  sign_p2sh_multisig(to_sign, private_keys, redeem_script, input_index)
}

fn sign_p2sh_multisig(
  to_sign: &mut Psbt,
  private_keys: &[PrivateKey],
  redeem_script: &ScriptBuf,
  input_index: usize,
) -> Result<Witness> {
  if redeem_script.len() > MAX_SCRIPT_ELEMENT_SIZE {
    return Err(Error::InvalidWitness);
  }

  if input_index >= to_sign.inputs.len() || input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  let secp = Secp256k1::new();
  let sighash_type = EcdsaSighashType::All;

  let sighash = SighashCache::new(to_sign.unsigned_tx.clone())
    .legacy_signature_hash(input_index, redeem_script, sighash_type.to_u32())
    .map_err(|_| Error::ToSignInvalid)?;

  let message = secp256k1::Message::from_digest_slice(sighash.as_ref())
    .expect("should be cryptographically secure hash");

  let signatures = ordered_multisig_signatures(&secp, redeem_script, private_keys, &message)?;

  // OP_0 <sig_1> .. <sig_m> <redeemScript>
  let mut builder = ScriptBuf::builder().push_opcode(opcodes::OP_0);

  for signature in signatures {
    builder = builder.push_slice(push_bytes(&signature));
  }

  to_sign.inputs[input_index].final_script_sig = Some(
    builder
      .push_slice(push_bytes(redeem_script.as_bytes()))
      .into_script(),
  );

  Ok(Witness::new())
}

/// Sign for P2PKH inputs, setting `final_script_sig` on `to_sign` and
/// returning an empty witness.
pub fn create_message_signature_p2pkh(
  to_sign: &mut Psbt,
  private_key: &PrivateKey,
  prevout: &TxOut,
  input_index: usize,
) -> Result<Witness> {
  if input_index >= to_sign.inputs.len() || input_index >= to_sign.unsigned_tx.input.len() {
    return Err(Error::ToSignInvalid);
  }

  let secp = Secp256k1::new();
  let sighash_type = EcdsaSighashType::All;
  let pub_key = private_key.public_key(&secp);

  if prevout.script_pubkey != ScriptBuf::new_p2pkh(&pub_key.pubkey_hash()) {
    return Err(Error::PublicKeyMismatch);
  }

  let sighash = SighashCache::new(to_sign.unsigned_tx.clone())
    .legacy_signature_hash(input_index, &prevout.script_pubkey, sighash_type.to_u32())
    .map_err(|_| Error::ToSignInvalid)?;
  let msg = secp256k1::Message::from_digest_slice(sighash.as_ref())
    .expect("should be cryptographically secure hash");

  let sig_bytes = bitcoin::ecdsa::Signature {
    signature: secp.sign_ecdsa(&msg, &private_key.inner),
    sighash_type,
  }
  .to_vec();

  to_sign.inputs[input_index].final_script_sig = Some(
    ScriptBuf::builder()
      .push_slice(push_bytes(&sig_bytes))
      .push_slice(push_bytes(&pub_key.to_bytes()))
      .into_script(),
  );

  Ok(Witness::new())
}

/// Returns fresh BIP-340 auxiliary randomness when the `rand` feature is
/// enabled, or `None` for deterministic signing otherwise.
pub(crate) fn default_aux_rand() -> Option<[u8; 32]> {
  #[cfg(feature = "rand")]
  {
    use rand::RngCore;

    let mut aux_rand = [0u8; 32];
    rand::rng().fill_bytes(&mut aux_rand);
    Some(aux_rand)
  }
  #[cfg(not(feature = "rand"))]
  {
    None
  }
}

fn single_key(private_keys: &[PrivateKey]) -> Result<&PrivateKey> {
  if private_keys.len() != 1 {
    return Err(Error::SignatureCount {
      required: 1,
      provided: private_keys.len(),
    });
  }

  Ok(&private_keys[0])
}
