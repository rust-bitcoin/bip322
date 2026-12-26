use super::*;

/// Builds an unsigned single-input BIP-322 message-signing PSBT with UTXO and
/// script fields set and the `PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE` (`0x09`)
/// field populated so wallets and PSBT signers recognize it as a message
/// signing request (not a spendable transaction).
///
/// This is the front door for PSBT-based message signing (BIP-174 roles):
/// pass `None` for `witness_script` for single-sig addresses (`P2WPKH`,
/// `P2TR`, `P2SH-P2WPKH`, `P2PKH`) and `Some(script)` for multisig. Sign with
/// [`crate::sign_bip322_psbt_input`] or an external wallet (e.g. Xverse or
/// Bitcoin Core `walletprocesspsbt`), then assemble with
/// [`crate::finalize_bip322_psbt`].
///
/// `message` is `&str` because PSBT field `0x09` is specified as UTF-8.
/// For additional proven UTXOs (proof of funds) or custom timelocks, use
/// [`create_bip322_psbt_with_options`].
pub fn create_bip322_psbt(
  address: &Address,
  message: &str,
  witness_script: Option<&ScriptBuf>,
) -> Result<Psbt> {
  create_bip322_psbt_with_options(
    address,
    message,
    &[],
    SignOptions {
      witness_script,
      locks: LockParams::default(),
    },
  )
}

/// Builds an unsigned BIP-322 PSBT with explicit proof inputs and
/// [`SignOptions`]. `inputs` are additional UTXOs to prove control of (making
/// this a proof of funds); pass `&[]` for a message-only proof.
pub fn create_bip322_psbt_with_options(
  address: &Address,
  message: &str,
  inputs: &[ProofInput],
  options: SignOptions,
) -> Result<Psbt> {
  let witness_script = options.witness_script;
  let (_, mut psbt) = create_proof_psbt(address, message, witness_script, inputs, options.locks)?;

  for (proof_index, input) in inputs.iter().enumerate() {
    if let Some(script) = &input.witness_script {
      set_input_script(
        &mut psbt.inputs[proof_index + 1],
        script,
        &input.prevout.script_pubkey,
      )?;
    }
  }

  let spk = address.script_pubkey();

  if spk.is_p2wpkh() || spk.is_p2tr() || spk.is_p2pkh() {
    if witness_script.is_some() {
      return Err(Error::InvalidWitness);
    }
    return Ok(psbt);
  }

  let Some(witness_script) = witness_script else {
    // P2SH-P2WPKH: the signer derives the redeem script from its key.
    if spk.is_p2sh() {
      return Ok(psbt);
    }
    return Err(Error::InvalidWitness);
  };

  set_input_script(&mut psbt.inputs[0], witness_script, &spk)?;
  Ok(psbt)
}

/// Supplies the script metadata a signer needs for a multisig input.
fn set_input_script(
  input: &mut bitcoin::psbt::Input,
  witness_script: &ScriptBuf,
  script_pubkey: &Script,
) -> Result<()> {
  let p2wsh_program = ScriptBuf::new_p2wsh(&witness_script.wscript_hash());

  if *script_pubkey == p2wsh_program {
    input.witness_script = Some(witness_script.clone());
  } else if *script_pubkey == ScriptBuf::new_p2sh(&p2wsh_program.script_hash()) {
    input.witness_script = Some(witness_script.clone());
    input.redeem_script = Some(p2wsh_program);
  } else if *script_pubkey == ScriptBuf::new_p2sh(&witness_script.script_hash()) {
    if witness_script.len() > MAX_SCRIPT_ELEMENT_SIZE {
      return Err(Error::InvalidWitness);
    }
    input.redeem_script = Some(witness_script.clone());
  } else {
    return Err(Error::WitnessScriptMismatch);
  }

  Ok(())
}
