# BIP-322

Implements
[BIP-322](https://github.com/bitcoin/bips/blob/master/bip-0322.mediawiki) (v2.2.0),
generic message signing and verification, plus BIP-137 legacy signatures and
BIP-174 PSBT signing roles.

## Types of Signatures

| Variant | `Proof` variant | Compatible script types | Signature prefix | Signature format |
| --- | --- | --- | --- | --- |
| Legacy (BIP-137) | `Proof::Legacy` | `P2PKH` | n/a | 65-byte recoverable ECDSA signature, base64 |
| Simple | `Proof::Simple` | `P2WPKH`, `P2WSH` (no timelocks), `P2TR` (no timelocks) | `smp` | witness stack, consensus-encoded and base64 |
| Full | `Proof::Full` | all (`P2WPKH`, `P2WSH`, `P2TR`, `P2SH-P2WPKH`, `P2SH-P2WSH`, `P2SH`, `P2PKH`) | `ful` | `to_sign` transaction, consensus-encoded and base64 |
| Full (Proof of Funds) | `Proof::ProofOfFunds` | all | `pof` | finalized PSBT of `to_sign`, base64 |

Strict verifiers (`verify`, `verify_simple`, `verify_full`, `verify_pof`,
`verify_legacy`, plus typed `verify_witness`, `verify_transaction`,
`verify_psbt`, `verify_legacy_signature`) enforce BIP-322 v2.2.0 and do not
fall back to wallet-specific formats.

Simple, full, and legacy signing and verification accept arbitrary byte
messages (`impl AsRef<[u8]>`) — BIP-322 messages are not restricted to UTF-8.
PSBT creation and proof-of-funds signing take `&str` messages because PSBT
field `0x09` (`PSBT_GLOBAL_GENERIC_SIGNED_MESSAGE`) is specified as UTF-8.

Only the dedicated script templates can return `Verification::Valid`. Scripts
evaluated by the miniscript interpreter fallback return
`Verification::Inconclusive` when satisfied, since the fallback cannot prove
every consensus rule. It still returns `Verification::Invalid` when it can
prove a required-rule failure.

The goal is to provide a full signing and verifying library similar to
[this](https://github.com/ACken2/bip322-js/tree/main) Javascript library.

PSBT interoperability is currently limited to PSBTv0. PSBTv2 signing requests
are not supported by the PSBT creator, signer, or finalizer roles. Taproot
script-path PSBT signing and finalization are not supported; only key-path
spends are.

## Signing and Verification (`Proof` & `Variant`)

Every signer (`sign_simple`, `sign_full`, `sign_full_with_options`, `sign_pof`,
`sign_pof_with_options`, `sign_legacy`) and `finalize_bip322_psbt` returns
`Result<Proof>`. `Proof::to_string()` produces the canonical BIP-322 v2.2.0
signature string (`smp…`, `ful…`, `pof…`, or unprefixed base64 for legacy).

```rust
use bip322::{sign_full, verify, Proof, Variant};
use bitcoin::{Address, Network, PrivateKey};
use std::str::FromStr;

let address = Address::from_str("bc1q9vza2e8x573nczrlzms0wvx3gsqjx7vavgkx0l")?
  .require_network(Network::Bitcoin)?;
let key = PrivateKey::from_wif("L3VFeEujGtevx9w18HD1fhRbCH67Az2dpCymeRE1SoPK6XQtaN2k")?;
let message = "Hello World";

let proof = sign_full(&address, message, &[key], None)?;
let signature = proof.to_string(); // "ful..."

// Verify directly from a BIP-322 signature string (auto-detects variant):
let (variant, verdict) = verify(&address, message, &signature);
assert_eq!(variant, Variant::Full);
verdict.into_result()?; // Ok(LockParams) only on Valid; never conflates Inconclusive

// Or parse into a typed Proof first:
let parsed: Proof = signature.parse()?;
assert!(parsed.verify(&address, message).is_valid());
```

- `Verifier::new()` builds a configurable auto-detecting verifier for services:
  disable Proof of Funds before Base64 decoding (`.allow_proof_of_funds(false)`),
  skip the `miniscript` fallback interpreter for non-template scripts
  (`.allow_interpreter(false)`), selectively opt into wallet compatibility
  quirks (`.allow_compat(true)`, `.allow_p2sh_simple(true)`,
  `.allow_bip137_segwit(true)`), and reject future timelocks
  (`.require_unconstrained(true)`).
- `verify(&address, message, signature)` auto-detects `smp`/`ful`/`pof`
  prefixes and unprefixed legacy, full, proof-of-funds, or simple payloads and
  returns `(Variant, Verification)`. Use `verify_detailed` to get a
  `VerifyReport` (with `.is_valid()`, `.is_valid_unconstrained()`,
  `.into_result()`, `.into_unconstrained_result()`, and resolved `claimed_utxos`
  for valid Proof of Funds without re-decoding the PSBT).
- `verify_simple`, `verify_full`, `verify_pof`, `verify_pof_with_utxos`, and
  `verify_legacy` verify a specific signature variant directly from a string.
- `verify_witness`, `verify_transaction`, `verify_psbt`,
  `verify_psbt_with_utxos`, and `verify_legacy_signature` verify already-decoded
  `bitcoin` types directly.
- All verifiers return `Verification` (`Valid { time, age }`, `Inconclusive`, or
  `Invalid(Error)`). Because `Full` and `ProofOfFunds` proofs can carry future
  timelocks, use `.is_valid_unconstrained()` or `.into_unconstrained_result()?`
  (or `Verifier::require_unconstrained(true)`) whenever timelocks are not
  accepted, or inspect `LockParams` from `.into_result()?`.

## PSBT Signing Roles (BIP-174)

- `create_bip322_psbt(&address, message, witness_script)` builds a single-input
  message-signing PSBT with field `0x09` set — pass this to PSBT signers or
  wallets so they can show message-signing UX.
- `create_bip322_psbt_with_options` supports additional proof inputs (proof of
  funds) and timelocks via `SignOptions`.
- `sign_bip322_psbt_input` signs an input in-process; `detect_bip322_psbt`
  extracts `(message, message_challenge)` with UTF-8 `message: String`.
- `finalize_bip322_psbt` returns `Result<Proof>` (`Proof::Full` for one input,
  `Proof::ProofOfFunds` for multiple). It also accepts inputs already finalized
  by an external wallet (e.g. Xverse `signPsbt`, Sparrow, or Bitcoin Core), as
  long as they have no unmerged partial signatures.

## Non-Standard Wallet Compatibility (`compat`)

Strict verifiers stay spec-compliant. The opt-in `bip322::compat` module handles
common non-standard wallet outputs:

- **Xverse P2SH-P2WPKH simple witness:** Xverse `signMessage` with
  `protocol: "BIP322"` on a `3...` (`P2SH-P2WPKH`) address emits a bare 2-item
  witness `[sig, pubkey]` without the redeem script in `scriptSig`.
  `compat::upgrade_p2sh_simple_to_full` verifies the signature and converts it
  into a spec-compliant `Proof::Full`, and `compat::verify_p2sh_simple` verifies
  it directly.
- **BIP-137 SegWit ECDSA:** Xverse's default `signMessage` (and BIP-137
  `35..=42` wallets such as Trezor, Sparrow, or `protocol: "ECDSA"` signers)
  emits BIP-137 signatures with header flags `35..=38` (`P2SH-P2WPKH`) or
  `39..=42` (`P2WPKH`). `compat::verify_bip137` verifies flags `27..=42` on
  their matching address types.
- **`compat::verify` / `compat::verify_detailed`:** deterministic auto-detection
  across all of the above (explicit `smp`/`ful`/`pof` prefixes still verify
  strictly), returning `compat::DetectedVariant` (`Standard(Variant)`,
  `P2shSimple`, `Bip137P2shP2wpkh`, `Bip137P2wpkh`) with `.is_strict()` and
  `.variant()` helpers.

## Proof of Funds

Offline proof-of-funds verification checks cryptographic validity against the
UTXO data embedded in the PSBT. Use `verify_detailed`, `compat::verify_detailed`,
`verify_pof_with_utxos`, `verify_psbt_with_utxos`, or `Proof::claimed_utxos()`
to obtain the resolved `Vec<ClaimedUtxo>` `(outpoint, prevout)` pairs across
both SegWit and legacy inputs without double-decoding, then independently confirm
on-chain that every proven outpoint exists, is unspent, and matches the claimed
`scriptPubKey` and `value`. UIs should label `Variant::ProofOfFunds` results as
"signatures valid — UTXOs not checked on-chain" unless they have checked the
UTXO set.

## Network

A BIP-322 proof binds the `scriptPubKey`, not the network. The same proof can
therefore verify for equivalent mainnet, testnet, or signet `scriptPubKey`s.

Verifiers take `&Address` and do not check its network. Single-network services
must enforce the expected network when parsing, e.g.
`Address::from_str(s)?.require_network(network)?` (or
`address.is_valid_for_network(network)`). Network-agnostic verifiers (websites,
CLIs, block explorers) can intentionally skip the network check with
`Address::from_str(s)?.assume_checked()`.

## Limits

Encoded simple and full proofs are limited to 4 MB decoded, which is
consensus-derived. Encoded proof-of-funds packets are limited to
`MAX_POF_DECODED_SIZE` (16 MiB), `MAX_PROOF_INPUTS` (1024) total inputs, and
bounded PSBT map pair counts, total witness items, and uncached sighash work;
the `miniscript` fallback interpreter is additionally bounded to 10 KB scripts
and 64 total signature operations (preventing large BIP-342 tapscripts from
spending CPU/memory only to return `Inconclusive`). Structurally valid packets
exceeding these local resource budgets are reported as
`Verification::Inconclusive` (while malformed encodings and structural
violations such as `outputs != 1` are always reported as `Verification::Invalid`).

`Proof::from_base64` parses without an address context and returns
`Err(Error::ResourceLimit)` for proof-of-funds payloads that exceed local
resource limits; use `Verifier` or `verify` / `verify_pof` when you need
`Verification::Inconclusive` verdicts or want to reject Proof of Funds before
decoding.

## Test Vectors

- from Bitcoin Core [repo](https://github.com/bitcoin/bitcoin/blob/29b28d07fa958b89e1c7916fda5d8654474cf495/src/test/util_tests.cpp#L2747)
- from [bip322-js](https://github.com/ACken2/bip322-js/blob/main/test/Verifier.test.ts)
- from [BIP-322](https://github.com/bitcoin/bips/blob/master/bip-0322.mediawiki#test-vectors)

## Cargo Features

- **`rand`** (off by default): supplies fresh OS-seeded BIP-340 auxiliary
  randomness in `sign_*` and `sign_bip322_psbt_input` for side-channel defense
  in depth. Without it, Schnorr signing is deterministic (`no_aux_rand`) so
  builds remain dependency-minimal and WASM-friendly. Taproot key-path signing
  emits 64-byte `SIGHASH_DEFAULT` signatures by default (explicit `SIGHASH_ALL`
  PSBT inputs are still honored).
- **`secp-lowmemory`** (off by default): forwards `bitcoin/secp-lowmemory` to
  shrink libsecp256k1's precomputed tables (substantially reducing binary and
  WASM bundle size at a small signing-speed trade-off).

## MSRV

At the moment the Minimum Supported Rust Version (MSRV) is 1.74.
