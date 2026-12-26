//! Signing and verifying a BIP-322 simple signature for a Taproot address.

use {
  bip322::{sign_simple, verify_simple},
  bitcoin::{Address, Network, PrivateKey},
  std::str::FromStr,
};

fn main() {
  let address = Address::from_str("bc1ppv609nr0vr25u07u95waq5lucwfm6tde4nydujnu8npg4q75mr5sxq8lt3")
    .unwrap()
    .require_network(Network::Bitcoin)
    .unwrap();
  let message = "Hello World";
  let private_key =
    PrivateKey::from_wif("L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k").unwrap();

  let proof = sign_simple(&address, message, &[private_key], None).unwrap();
  let signature = proof.to_string(); // "smp..."

  assert!(verify_simple(&address, message, &signature).is_valid());
}
