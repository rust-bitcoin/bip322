//! Auto-detecting and verifying a signature from a user or wallet, with an
//! explicit choice between strict BIP-322 and opt-in wallet compatibility.

use {
  bip322::{compat, sign_legacy_encoded, Proof, Variant},
  bitcoin::{Address, Network, PrivateKey},
  std::str::FromStr,
};

fn main() {
  let address: Address = Address::from_str("14vV3aCHBeStb5bkenkNHbe2YAFinYdXgc")
    .unwrap()
    .require_network(Network::Bitcoin)
    .unwrap();
  let message = "Hello World";
  let key = PrivateKey::from_wif("L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k").unwrap();

  // BIP-137 legacy signature (unprefixed base64).
  let legacy_b64 = sign_legacy_encoded(&address, message, &key).unwrap();

  // 1. Parse into a typed Proof (round-trips encoding and prefixes for you).
  let proof: Proof = legacy_b64.parse().unwrap();
  assert_eq!(proof.variant(), Variant::Legacy);
  assert!(proof.verify(&address, message).is_valid());

  // 2. Or verify a string directly with strict BIP-322 rules (Simple / Full / PoF / Legacy P2PKH).
  let (variant, verdict) = bip322::verify_encoded(&address, message, &legacy_b64);
  assert_eq!(variant, Some(Variant::Legacy));
  verdict
    .into_result()
    .expect("proof must be Valid (not merely Inconclusive)");

  // 3. Or accept non-standard wallet formats too (Xverse P2SH simple witnesses,
  //    BIP-137 ECDSA on SegWit addresses with flags 35..=42). Opt-in per service.
  let (_variant, verdict) = compat::verify_encoded(&address, message, &legacy_b64);
  assert!(verdict.is_valid());
}
