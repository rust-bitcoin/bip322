//! Proving control of a set of UTXOs alongside a signed message, using the
//! BIP-322 "full (proof of funds)" variant.

use {
  bip322::{sign_pof, verify_pof_encoded, Proof, Variant},
  bitcoin::{Address, Amount, Network, OutPoint, PrivateKey, TxOut},
  std::str::FromStr,
};

const ADDRESS: &str = "bc1q9vza2e8x573nczrlzms0wvx3gsqjx7vavgkx0l";
const WIF_PRIVATE_KEY: &str = "L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k";
const MESSAGE: &str = "I control these coins; (50, 000sat) and (125,000sat)";

fn main() {
  let address: Address = Address::from_str(ADDRESS)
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
    .map(|(outpoint, sats)| bip322::ProofInput {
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

  // sign_pof returns the finalized PSBT (also kept intact as the proof packet).
  let psbt = sign_pof(&address, MESSAGE, &[private_key], None, &inputs).unwrap();
  let proof = Proof::from(psbt);
  println!("signature: {proof}");

  if proof.variant() != Variant::ProofOfFunds || !proof.verify(&address, MESSAGE).is_valid() {
    panic!("proof of funds verification failed");
  }

  // Or verify straight from the encoded string without manual prefix handling.
  assert!(verify_pof_encoded(&address, MESSAGE, &proof.to_string()).is_valid());

  // Inspect the proven UTXOs directly from the typed Proof — no base64 or prefix work.
  if let Proof::ProofOfFunds(psbt) = &proof {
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
}
