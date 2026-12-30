//! Auto-detecting and verifying a signature from a user or wallet, with an
//! explicit choice between strict BIP-322 and opt-in wallet compatibility.

use {
  bip322::{
    compat::{self, DetectedVariant},
    sign_legacy, Proof, Variant,
  },
  bitcoin::{Address, Network, PrivateKey},
  std::str::FromStr,
};

fn main() {
  // Single-network services should check the network prefix with `require_network`.
  // Network-agnostic verifiers (websites, CLIs) can use `.assume_checked()` instead,
  // since BIP-322 binds `scriptPubKey` rather than the address's network prefix.
  let address = Address::from_str("14vV3aCHBeStb5bkenkNHbe2YAFinYdXgc")
    .unwrap()
    .require_network(Network::Bitcoin)
    .unwrap();
  let _network_agnostic = Address::from_str("14vV3aCHBeStb5bkenkNHbe2YAFinYdXgc")
    .unwrap()
    .assume_checked();
  let message = "Hello World";
  let key = PrivateKey::from_wif("L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k").unwrap();

  // BIP-137 legacy signature (unprefixed base64).
  let signature = sign_legacy(&address, message, &key).unwrap().to_string();

  // 1. Parse into a typed Proof (handles prefixes and base64 for you).
  let proof: Proof = signature.parse().unwrap();
  assert_eq!(proof.variant(), Variant::Legacy);
  assert!(proof.verify(&address, message).is_valid());

  // 2. Or verify a string directly with strict BIP-322 rules (Simple / Full / PoF / Legacy P2PKH).
  let (variant, verdict) = bip322::verify(&address, message, &signature);
  assert_eq!(variant, Variant::Legacy);
  verdict
    .into_result()
    .expect("proof must be Valid (not merely Inconclusive)");

  // 3. Or configure an explicit Verifier policy (e.g. for an authentication server:
  //    accept wallet compat quirks, reject Proof of Funds before decoding, skip
  //    the miniscript fallback interpreter, and reject future timelocks).
  let report = bip322::Verifier::new()
    .allow_compat(true)
    .allow_proof_of_funds(false)
    .allow_interpreter(false)
    .require_unconstrained(true)
    .verify(&address, message, &signature);
  assert_eq!(report.variant, DetectedVariant::Standard(Variant::Legacy));
  assert!(report.variant.is_strict());
  assert!(report.is_valid_unconstrained());
  report
    .into_result()
    .expect("proof must be Valid and unconstrained");

  // 4. `compat::verify` accepts all standard + compat formats (including PoF and
  //    timelocks); prefer `.is_valid_unconstrained()` if timelocks are disallowed.
  let (detected, verdict) = compat::verify(&address, message, &signature);
  assert_eq!(detected, DetectedVariant::Standard(Variant::Legacy));
  assert!(verdict.is_valid_unconstrained());
}
