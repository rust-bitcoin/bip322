#![forbid(unsafe_code)]

use {
  base64::{engine::general_purpose, Engine},
  bitcoin::{
    absolute::LockTime,
    address::AddressData,
    consensus::Decodable,
    consensus::Encodable,
    hashes::{sha256, Hash, HashEngine},
    key::{Keypair, TapTweak},
    opcodes,
    psbt::Psbt,
    script::{Instruction, PushBytes, PushBytesBuf},
    secp256k1::{self, schnorr::Signature, Message, Secp256k1, XOnlyPublicKey},
    sighash::{self, SighashCache, TapSighashType},
    sign_message::MessageSignature,
    transaction::Version,
    Address, Amount, EcdsaSighashType, OutPoint, PrivateKey, PublicKey, Script, ScriptBuf,
    Sequence, Transaction, TxIn, TxOut, Witness,
  },
  snafu::{ResultExt, Snafu},
  std::{str::FromStr, sync::OnceLock},
};

mod error;
mod limits;
mod message;
mod proof;
mod psbt;
mod script;
mod sign;
mod transaction;
mod verify;

pub mod compat;

pub use {
  error::Error,
  limits::{MAX_POF_DECODED_SIZE, MAX_PROOF_INPUTS},
  message::*,
  proof::{ClaimedUtxo, Proof, Variant},
  psbt::*,
  sign::*,
  verify::*,
};
pub(crate) use {limits::*, script::*, transaction::*};

type Result<T = (), E = Error> = std::result::Result<T, E>;

/// Shared static secp256k1 verification context, avoiding per-call heap
/// allocations on verification hot paths.
pub(crate) fn secp_verify() -> &'static Secp256k1<secp256k1::VerifyOnly> {
  static SECP: OnceLock<Secp256k1<secp256k1::VerifyOnly>> = OnceLock::new();
  SECP.get_or_init(Secp256k1::verification_only)
}

#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod preflight {
  pub use crate::{
    limits::{MAX_ENCODING_SIZE, MAX_PSBT_MAP_PAIRS, MAX_WITNESS_ITEMS},
    verify::preflight::{
      psbt, psbt_pair_count, psbt_with_limit, transaction, transaction_with_limit, witness,
      witness_with_limit, Check, PsbtShape,
    },
  };
}

#[cfg(test)]
mod tests;
