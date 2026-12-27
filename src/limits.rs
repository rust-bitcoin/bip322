use super::*;

pub(crate) use bitcoin::constants::MAX_SCRIPT_ELEMENT_SIZE;

/// Maximum number of stack items, Bitcoin Core's `MAX_STACK_SIZE`.
pub(crate) const MAX_STACK_SIZE: usize = 1000;

/// Maximum size of a legacy or v0 witness script, Bitcoin Core's
/// `MAX_SCRIPT_SIZE`. Tapscripts are not limited.
pub(crate) const MAX_SCRIPT_SIZE: usize = 10_000;

/// Maximum number of non-push opcodes in a legacy or v0 witness script,
/// Bitcoin Core's `MAX_OPS_PER_SCRIPT`.
pub(crate) const MAX_OPS_PER_SCRIPT: usize = 201;

/// Maximum transaction signature operation cost, Bitcoin Core's
/// `MAX_BLOCK_SIGOPS_COST`.
pub(crate) const MAX_BLOCK_SIGOPS_COST: usize = 80_000;

/// Legacy and P2SH sigops are weighted by `WITNESS_SCALE_FACTOR`, while
/// witness v0 sigops have weight 1 (BIP-141).
pub(crate) const WITNESS_SCALE_FACTOR: usize = 4;

/// Inaccurate sigop count for `OP_CHECKMULTISIG(VERIFY)`, Bitcoin Core's
/// `MAX_PUBKEYS_PER_MULTISIG`.
pub(crate) const MAX_PUBKEYS_PER_MULTISIG: usize = 20;

/// Maximum size of an encoded transaction, witness, or PSBT map value (such as
/// `non_witness_utxo`), matching rust-bitcoin's `MAX_VEC_SIZE` and the
/// consensus transaction weight limit.
pub const MAX_ENCODING_SIZE: usize = 4_000_000;

/// Maximum length of the Base64 text encoding of [`MAX_ENCODING_SIZE`] bytes.
pub(crate) const MAX_ENCODED_SIZE: usize = base64_length(MAX_ENCODING_SIZE);

/// Maximum decoded size of a proof of funds accepted by the encoded
/// verifier. Larger proofs are reported as [`Verification::Inconclusive`].
pub const MAX_POF_DECODED_SIZE: usize = 16 * 1024 * 1024;

/// Maximum length of the Base64 text encoding of [`MAX_POF_DECODED_SIZE`]
/// bytes.
pub(crate) const MAX_POF_ENCODED_SIZE: usize = base64_length(MAX_POF_DECODED_SIZE);

/// Maximum total key-value pairs across all maps (global, input, output) of a
/// decoded proof-of-funds PSBT. Bounds heap amplification from millions of
/// tiny unused PSBT map entries; larger PSBTs are reported as
/// [`Verification::Inconclusive`].
pub const MAX_PSBT_MAP_PAIRS: usize = 16_384;

/// Maximum total witness stack items summed across all `final_script_witness`
/// and `non_witness_utxo` fields in a proof-of-funds PSBT. Bounds memory when
/// decoding large PSBTs; larger PSBTs are reported as
/// [`Verification::Inconclusive`].
pub(crate) const MAX_PSBT_WITNESS_ITEMS: usize = 65_536;

/// Maximum estimated uncached legacy sighash bytes hashed across all inputs of
/// a transaction (`sum(legacy_sighashes * base_size)`). Bounds worst-case CPU
/// in multi-input proofs; proofs exceeding the budget are reported as
/// [`Verification::Inconclusive`].
pub(crate) const MAX_LEGACY_SIGHASH_BYTES: usize = 256 * 1024 * 1024;

/// Maximum estimated sighash bytes for inputs evaluated by the miniscript
/// interpreter fallback, which never returns `Valid` and hashes uncached per
/// signature check.
pub(crate) const MAX_INTERPRETER_SIGHASH_BYTES: usize = 32 * 1024 * 1024;

/// Maximum script size (in bytes) passed to the miniscript interpreter
/// fallback. Legacy and v0 scripts are already consensus-capped at
/// [`MAX_SCRIPT_SIZE`]; this prevents multi-megabyte BIP-342 tapscripts from
/// building large miniscript ASTs only to return [`Verification::Inconclusive`].
pub(crate) const MAX_INTERPRETER_SCRIPT_SIZE: usize = MAX_SCRIPT_SIZE;

/// Maximum total signature-checking operations allowed across all inputs
/// evaluated by the miniscript interpreter fallback, independent of
/// transaction `base_size`. Prevents single-input tapscripts (small
/// `base_size`) from triggering hundreds or thousands of Schnorr verifications
/// only to return [`Verification::Inconclusive`].
pub(crate) const MAX_INTERPRETER_SIGOPS: usize = 64;

/// Maximum length of the Base64 text encoding of a BIP-137 signature, which is
/// always 65 bytes.
pub(crate) const MAX_LEGACY_ENCODED_SIZE: usize = base64_length(65);

/// Maximum number of items in a v0 or v1 witness: the stack, witness script,
/// control block, and annex.
#[cfg(any(test, feature = "fuzzing"))]
pub const MAX_WITNESS_ITEMS: usize = MAX_STACK_SIZE + 3;

/// The length of the padded Base64 encoding of `bytes` bytes.
const fn base64_length(bytes: usize) -> usize {
  let groups = match bytes.checked_add(2) {
    Some(bytes) => bytes / 3,
    None => return usize::MAX,
  };
  match groups.checked_mul(4) {
    Some(length) => length,
    None => usize::MAX,
  }
}

/// Maximum total inputs (challenge plus proven UTXOs) allowed in a Proof of
/// Funds. Verification bounds its work to this many inputs and reports
/// larger proofs as [`Verification::Inconclusive`], so producers reject them
/// rather than create proofs this crate cannot verify.
pub const MAX_PROOF_INPUTS: usize = 1024;

/// Rejects a proof of funds with more than [`MAX_PROOF_INPUTS`] inputs in
/// total, which this crate would not verify.
pub(crate) fn check_input_count(total: usize) -> Result<()> {
  if total > MAX_PROOF_INPUTS {
    return Err(Error::TooManyProofInputs {
      count: total,
      max: MAX_PROOF_INPUTS,
    });
  }
  Ok(())
}
