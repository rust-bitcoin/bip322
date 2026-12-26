//! Proving control of a set of UTXOs alongside a signed message, using the
//! BIP-322 "full (proof of funds)" variant.

use {
  bip322::{sign_pof, verify_pof, Proof, ProofInput, Variant},
  bitcoin::{Address, Amount, Network, OutPoint, PrivateKey, TxOut},
  std::str::FromStr,
};

const ADDRESS: &str = "bc1q9vza2e8x573nczrlzms0wvx3gsqjx7vavgkx0l";
const WIF_PRIVATE_KEY: &str = "L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k";
const MESSAGE: &str = "I control these coins; (50, 000sat) and (125,000sat)";

fn main() {
  let address = Address::from_str(ADDRESS)
    .unwrap()
    .require_network(Network::Bitcoin)
    .unwrap();
  let private_key = PrivateKey::from_wif(WIF_PRIVATE_KEY).unwrap();

  let utxos = [
    (
      "1111111111111111111111111111111111111111111111111111111111111111:0",
      50_000,
    ),
    (
      "2222222222222222222222222222222222222222222222222222222222222222:1",
      125_000,
    ),
  ];

  let inputs = utxos
    .iter()
    .map(|(outpoint, sats)| ProofInput {
      outpoint: OutPoint::from_str(outpoint).unwrap(),
      prevout: TxOut {
        value: Amount::from_sat(*sats),
        script_pubkey: address.script_pubkey(),
      },
      // Only needed for legacy (non-segwit) inputs
      prev_tx: None,
      private_keys: vec![private_key],
      witness_script: None,
    })
    .collect::<Vec<_>>();

  // sign_pof returns Proof::ProofOfFunds wrapping the finalized PSBT.
  let proof = sign_pof(&address, MESSAGE, &[private_key], None, &inputs).unwrap();
  let signature = proof.to_string(); // "pof..."
  println!("signature: {signature}");

  assert_eq!(proof.variant(), Variant::ProofOfFunds);
  assert!(proof.verify(&address, MESSAGE).is_valid());
  assert!(verify_pof(&address, MESSAGE, &signature).is_valid());

  // On the verifier side, parse the signature string into a typed Proof and inspect the claimed UTXOs.
  let verified_proof: Proof = signature.parse().unwrap();
  assert!(verified_proof.verify(&address, MESSAGE).is_valid());
  let psbt = verified_proof
    .as_psbt()
    .expect("proof of funds wraps a PSBT");
  let claimed = &psbt.inputs[1..];
  let total = claimed
    .iter()
    .map(|input| input.witness_utxo.as_ref().unwrap().value)
    .sum::<Amount>();

  println!(
    "valid signatures: signer claims {} UTXOs worth {total} — check each outpoint against the UTXO set on-chain before trusting this!",
    claimed.len()
  );
}
