use {super::*, rand::RngCore};

use crate::sign::{
  create_message_signature_p2pkh, create_message_signature_p2sh_multisig,
  create_message_signature_p2sh_p2wpkh, create_message_signature_p2sh_p2wsh,
  create_message_signature_p2wpkh, create_message_signature_p2wsh,
  create_message_signature_taproot,
};

mod codeseparator;
mod compat;
mod encoding;
mod fixtures;
mod interpreter;
mod legacy;
mod limits;
mod p2sh;
mod pof;
mod proof;
mod psbt;
mod signing;
mod taproot;
mod vectors;
mod verification;
