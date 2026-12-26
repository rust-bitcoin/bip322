use bip322::{sign_simple_encoded, verify_simple_encoded};
use bitcoin::{Address, Network, PrivateKey};
use std::str::FromStr;

fn main() {
  let address: Address =
    Address::from_str("bc1ppv609nr0vr25u07u95waq5lucwfm6tde4nydujnu8npg4q75mr5sxq8lt3")
      .unwrap()
      .require_network(Network::Bitcoin)
      .unwrap();
  let message = "Hello World";
  let private_key =
    PrivateKey::from_wif("L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k").unwrap();

  let base64_signature = sign_simple_encoded(&address, message, &[private_key], None).unwrap();

  assert!(verify_simple_encoded(&address, message, &base64_signature).is_valid());
}
