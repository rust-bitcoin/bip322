use super::*;

mod creator;
mod finalizer;
mod helpers;
mod prevouts;
mod signer;

pub(crate) use self::{helpers::*, prevouts::*};

pub use {
  creator::{create_bip322_psbt, create_bip322_psbt_with_options},
  finalizer::finalize_bip322_psbt,
  signer::sign_bip322_psbt_input,
};

/// Message and challenge extracted from a BIP-322 signing request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bip322Psbt {
  /// The UTF-8 message to be signed (from PSBT field `0x09`).
  pub message: String,
  /// The script pubkey being signed for.
  pub message_challenge: ScriptBuf,
}

/// Runs the detection checks on a PSBT.
///
/// Confirming `Some` only identifies the PSBT structure and extracts the
/// message and challenge; always display both to the user before signing.
pub fn detect_bip322_psbt(psbt: &Psbt) -> Option<Bip322Psbt> {
  let message_bytes = signed_message_field(psbt).ok()??;
  let message = String::from_utf8(message_bytes.to_vec()).ok()?;

  if psbt.inputs.len() != psbt.unsigned_tx.input.len()
    || psbt.outputs.len() != psbt.unsigned_tx.output.len()
  {
    return None;
  }

  let first = psbt.inputs.first()?;
  let first_txin = psbt.unsigned_tx.input.first()?;

  if first_txin.previous_output.vout != 0 {
    return None;
  }

  let non_witness_utxo = if let Some(tx) = &first.non_witness_utxo {
    if tx.total_size() > MAX_ENCODING_SIZE || tx.compute_txid() != first_txin.previous_output.txid {
      return None;
    }
    Some(tx.output.get(first_txin.previous_output.vout as usize)?)
  } else {
    None
  };

  if let (Some(witness), Some(non_witness)) = (&first.witness_utxo, non_witness_utxo) {
    if witness != non_witness {
      return None;
    }
  }

  let message_challenge = if let Some(txout) = &first.witness_utxo {
    if txout.value != Amount::ZERO {
      return None;
    }
    txout.script_pubkey.clone()
  } else {
    let txout = non_witness_utxo?;
    if txout.value != Amount::ZERO {
      return None;
    }
    txout.script_pubkey.clone()
  };

  let to_spend = create_to_spend_from_script(&message_challenge, &message);
  if first_txin.previous_output.txid != to_spend.compute_txid() {
    return None;
  }

  if !is_bip322_output(&psbt.unsigned_tx.output) {
    return None;
  }

  Some(Bip322Psbt {
    message,
    message_challenge,
  })
}
