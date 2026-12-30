use super::*;

#[derive(Debug, Snafu)]
#[snafu(context(suffix(false)), visibility(pub))]
#[non_exhaustive]
pub enum Error {
  #[snafu(display("Unsupported address `{address}`"))]
  UnsupportedAddress { address: String },
  #[snafu(display(
    "Address `{address}` cannot use the simple format, which requires native segwit"
  ))]
  SimpleFormatUnsupported { address: String },
  #[snafu(display("Unsupported script pubkey `{script_pubkey}`"))]
  UnsupportedScriptPubkey { script_pubkey: ScriptBuf },
  #[snafu(display("Witness script does not match the script pubkey"))]
  WitnessScriptMismatch,
  #[snafu(display("Message is not valid UTF-8"))]
  MessageNotUtf8,
  #[snafu(display("Decode error for signature `{signature}`"))]
  SignatureDecode {
    source: base64::DecodeError,
    signature: String,
  },
  #[snafu(display("Transaction extract error"))]
  TransactionExtract {
    #[snafu(source(from(bitcoin::psbt::ExtractTxError, Box::new)))]
    source: Box<bitcoin::psbt::ExtractTxError>,
  },
  #[snafu(display("To spend transaction invalid"))]
  ToSpendInvalid,
  #[snafu(display("To sign transaction invalid"))]
  ToSignInvalid,
  #[snafu(display("Base64 decode error for transaction `{transaction}`"))]
  TransactionBase64Decode {
    source: base64::DecodeError,
    transaction: String,
  },
  #[snafu(display("Consensus decode error for transaction `{transaction}`"))]
  TransactionConsensusDecode {
    source: bitcoin::consensus::encode::Error,
    transaction: String,
  },
  #[snafu(display("Witness malformed"))]
  WitnessMalformed {
    source: bitcoin::consensus::encode::Error,
  },
  #[snafu(display("Witness empty"))]
  WitnessEmpty,
  #[snafu(display("Signature of wrong length `{length}`"))]
  SignatureLength {
    length: usize,
    encoded_signature: Vec<u8>,
  },
  #[snafu(display("Encoded signature is {length} bytes, maximum is {max}"))]
  EncodedSignatureTooLong { length: usize, max: usize },
  #[snafu(display("Invalid signature"))]
  SignatureInvalid { source: bitcoin::secp256k1::Error },
  #[snafu(display("Invalid sighash"))]
  SigHashTypeInvalid {
    source: bitcoin::sighash::InvalidSighashTypeError,
  },
  #[snafu(display("Non-standard sighash type"))]
  SigHashTypeNonStandard {
    source: bitcoin::sighash::NonStandardSighashTypeError,
  },
  #[snafu(display("Unsupported sighash type `{sighash_type}`"))]
  SigHashTypeUnsupported { sighash_type: String },
  #[snafu(display("Invalid public key"))]
  InvalidPublicKey,
  #[snafu(display("Invalid witness"))]
  InvalidWitness,
  #[snafu(display("Public key does not match"))]
  PublicKeyMismatch,
  #[snafu(display("At least one private key is required"))]
  NoPrivateKeys,
  #[snafu(display("At least one proof input is required"))]
  NoProofInputs,
  #[snafu(display("Proof of funds has {count} total inputs, maximum is {max}"))]
  TooManyProofInputs { count: usize, max: usize },
  #[snafu(display("Signer's public key not present in multisig script"))]
  UnknownSigner,
  #[snafu(display("Duplicate private key provided"))]
  DuplicateSigner,
  #[snafu(display("Expected exactly {required} private keys, got {provided}"))]
  SignatureCount { required: usize, provided: usize },
  #[snafu(display("P2WPKH requires a compressed public key"))]
  UncompressedPublicKey {
    source: bitcoin::key::UncompressedPublicKeyError,
  },
  #[snafu(display("Invalid BIP-137 recovery flag `{flag}`"))]
  InvalidRecoveryFlag { flag: u8 },
  #[snafu(display("Invalid legacy signature"))]
  LegacyRecover {
    source: bitcoin::sign_message::MessageSignatureError,
  },
  #[snafu(display("Invalid proof input at index {index}: {reason}"))]
  InvalidProofInput { index: usize, reason: String },
  #[snafu(display("Signature is a `{found}` variant, expected `{expected}`"))]
  SignatureVariantMismatch { expected: String, found: String },
  #[snafu(display("PSBT is not a BIP-322 signing request"))]
  OrdinaryPsbt,
  #[snafu(display("Script was interpreted but the witness does not satisfy it"))]
  ScriptNotSatisfied,
  #[snafu(display("Script uses OP_CODESEPARATOR, which BIP-322 forbids"))]
  CodeSeparator,
  #[snafu(display("Encoding has trailing bytes after the decoded value"))]
  TrailingBytes,
  #[snafu(display("Proof exceeds local resource limits"))]
  ResourceLimit,
  #[snafu(display("Proof is timelocked (nLockTime={lock_time}, nSequence={sequence})"))]
  Timelocked {
    lock_time: LockTime,
    sequence: Sequence,
  },
  #[snafu(display("Signature variant `{variant}` is not allowed by verifier policy"))]
  VariantNotAllowed { variant: Variant },
}

/// Bounds attacker-supplied text embedded in decode errors so malformed
/// multi-megabyte inputs cannot bloat error strings or logs.
pub(crate) fn truncate_for_error(input: &str) -> String {
  const MAX_LEN: usize = 256;
  if input.len() <= MAX_LEN {
    return input.to_owned();
  }
  let end = (0..=MAX_LEN)
    .rev()
    .find(|&i| input.is_char_boundary(i))
    .unwrap_or(0);
  format!("{}... ({} bytes)", &input[..end], input.len())
}
