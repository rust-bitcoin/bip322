use super::*;

/// Enforces the consensus transaction weight limit.
pub(crate) fn validate_weight(transaction: &Transaction) -> Result<()> {
  if transaction.weight() > bitcoin::Weight::MAX_BLOCK {
    return Err(Error::ToSignInvalid);
  }
  Ok(())
}

/// Validates transaction outpoints against consensus structural rules.
pub(crate) fn validate_outpoints(transaction: &Transaction) -> Result<()> {
  let mut outpoints = std::collections::HashSet::with_capacity(transaction.input.len());
  if transaction
    .input
    .iter()
    .any(|input| input.previous_output.is_null() || !outpoints.insert(input.previous_output))
  {
    return Err(Error::ToSignInvalid);
  }
  Ok(())
}

/// Validates PSBT map cardinality, BIP-174 unsigned transaction invariants
/// (empty `script_sig` and `witness`), and transaction outpoints.
pub(crate) fn validate_psbt_structure(psbt: &Psbt) -> Result<()> {
  if psbt.inputs.len() != psbt.unsigned_tx.input.len()
    || psbt.outputs.len() != psbt.unsigned_tx.output.len()
    || psbt
      .unsigned_tx
      .input
      .iter()
      .any(|txin| !txin.script_sig.is_empty() || !txin.witness.is_empty())
  {
    return Err(Error::ToSignInvalid);
  }
  validate_outpoints(&psbt.unsigned_tx)
}

/// Extracts the finalized transaction from a borrowed PSBT without cloning
/// `non_witness_utxo` or `unknown` maps.
pub(crate) fn extract_tx_from_ref(psbt: &Psbt) -> Transaction {
  debug_assert_eq!(psbt.unsigned_tx.input.len(), psbt.inputs.len());
  let mut tx = psbt.unsigned_tx.clone();
  for (txin, psbt_in) in tx.input.iter_mut().zip(&psbt.inputs) {
    txin.script_sig = psbt_in.final_script_sig.clone().unwrap_or_default();
    txin.witness = psbt_in.final_script_witness.clone().unwrap_or_default();
  }
  tx
}
