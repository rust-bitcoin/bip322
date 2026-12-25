# Verification Hardening Follow-up Plan (PR 2 & PR 3)

This document captures the remaining two PRs of the verification hardening plan following PR 1 (mutation-testing baseline on `src/verify/` and `BoundXOnlyKey` type-level Taproot key binding).

**Repo constraint for both PRs:** Do **not** add `bitcoinkernel`, `proptest`, `arbitrary`, or fuzzing crates to root `Cargo.toml` (`[dependencies]` or `[dev-dependencies]`). Root CI (`rbmt`) enforces MSRV 1.74, minimal/recent lockfiles (`Cargo-minimal.lock`, `Cargo-recent.lock`), duplicate-dependency lints, and 32-bit `i686` builds. Both `differential/` and `fuzz/` must be standalone packages with their own `[workspace]` table.

---

## PR 2: `bitcoinkernel` Differential & Adversarial Property Testing (`differential/`)

### Goal
Use Bitcoin Core’s real C++ consensus engine (`libbitcoinkernel`) as an independent oracle against structure-aware attacker/forgery generators so consensus divergence and authentication bypasses cannot go undetected.

### 1. Package layout
Create a standalone crate at `differential/`:

```text
differential/
  Cargo.toml          # includes `[workspace]` so Cargo keeps it isolated from root
  src/
    lib.rs
    oracle.rs         # `bitcoinkernel::verify(..., VERIFY_ALL)` bridge & parity assertions
    generators.rs     # victim + attacker proptest strategies across all spend types
  tests/
    forgery.rs        # active-attacker key/script/prevout substitution tests
    mutations.rs      # valid-proof mutation tests checked against bitcoinkernel
```

Dependencies in `differential/Cargo.toml`:
* `bip322 = { path = ".." }`
* `bitcoinkernel` (Rust bindings to Bitcoin Core’s `libbitcoinkernel`)
* `bitcoin = "0.32"`
* `proptest`
* `rand`

### 2. Core oracle (`differential/src/oracle.rs`)
Wrap `bitcoinkernel::verify(..., Some(VERIFY_ALL), &tx_data)` over `(to_sign, prevouts)` and enforce two invariants:

1. **Soundness (unconditional):**
   Whenever `bip322` returns `Verification::Valid { .. }`, `bitcoinkernel::verify` **must** return `Ok(())` for every input of `to_sign`.
   *(A single failure here is a consensus-soundness or forgery bug.)*
2. **No false rejection (conditional on BIP-322 stricter rules):**
   Whenever `bitcoinkernel::verify` returns `Ok(())` for every input **and** the proof satisfies BIP-322’s extra required rules (valid `to_sign` shape/weight, `version` 0 or 2, `SIGHASH_ALL`/`DEFAULT`, low-S ECDSA, no `OP_CODESEPARATOR`, no upgradeable rules like unknown witness version, Taproot annex, unknown leaf version, `OP_SUCCESSx`, or unknown BIP-342 key type), `bip322` must **not** return `Verification::Invalid(_)`.

### 3. Adversarial property suites (`differential/tests/`)
Unlike raw-byte fuzzing, every generator holds real private keys and produces real ECDSA/Schnorr signatures so tests cross the cryptographic verification gate.

* **`forgery.rs` (key/script/message/prevout substitution):**
  Cover every spend type: `P2PKH`, `P2WPKH`, `P2SH-P2WPKH`, bare `P2SH` `m`-of-`n`, `P2WSH` `m`-of-`n`, `P2SH-P2WSH` `m`-of-`n`, `P2TR` key-path, `P2TR` script-path, and multi-input Proof of Funds (PoF).
  * Victim address + message; attacker signs `to_sign` using:
    * an unrelated private key (exact shape of `GHSA-5chw-87w3-j9cv`),
    * a below-threshold subset of multisig keys or duplicate key reuse,
    * an uncommitted redeem script, witness script, or tapleaf / tampered control block,
    * a valid signature over a different message, different address, different prevout value, or swapped PoF `witness_utxo` / `non_witness_utxo`.
  * **Assert:** `!verdict.is_valid()` **and** run the `bitcoinkernel` oracle on every case.

* **`mutations.rs` (valid-proof structural mutations):**
  Start from genuinely signed valid proofs and apply randomized mutations:
  * extra/missing witness or `scriptSig` items, non-minimal pushes,
  * high-S ECDSA signatures, non-`SIGHASH_ALL` sighash bytes, explicit 65-byte `0x00` Taproot default sighash,
  * Taproot annex, `OP_CODESEPARATOR` (opcode vs pushed data), unknown leaf versions, `OP_SUCCESSx`,
  * `nLockTime`, `nSequence`, `version` (0, 1, 2, 3), trailing bytes, conflicting PoF UTXO fields.
  * **Assert:** Run the `bitcoinkernel` oracle on every mutated case, and assert encoded vs typed parity (`verify_*_encoded` == `verify_*`).

### 4. Tooling & CI
* Add `just differential` recipe in `justfile`:
  ```just
  differential:
    cargo test --manifest-path differential/Cargo.toml
  ```
* Add a standalone Linux `stable` job in `.github/workflows/ci.yaml` (installing `cmake` / `bitcoinkernel` build prereqs) running `cargo test --manifest-path differential/Cargo.toml`.

---

## PR 3: Targeted `cargo-fuzz` Harnesses (`fuzz/`)

### Goal
Continuous coverage-guided fuzzing of both untrusted binary/text parsers (`preflight`, encoded entrypoints) and structure-aware active-attacker scenarios against `bitcoinkernel`.

### 1. Package layout
Create a standard standalone `fuzz/` package (`[workspace]` table, completely ignored by `rbmt`):

```text
fuzz/
  Cargo.toml
  fuzz_targets/
    preflight_parity.rs
    encoded_api.rs
    attacker_vs_kernel.rs
```

### 2. Fuzz targets

1. **`preflight_parity` (raw `&[u8]`):**
   * Feeds arbitrary bytes to `preflight::{witness, transaction, psbt}` and `rust-bitcoin`’s `Witness`, `Transaction`, and `Psbt` consensus decoders.
   * **Invariants:**
     * Never panics or allocates unboundedly.
     * Unbounded `preflight` accepts every byte slice `rust-bitcoin` decodes, and `PsbtShape` matches `(decoded.inputs.len(), decoded.outputs.len())`.
     * Bounded `preflight` flags/rejects over-limit witness item counts before `rust-bitcoin` decodes.
   * *Note on visibility:* `src/verify/preflight.rs` is currently `pub(crate)`. To fuzz it directly from `fuzz/` without widening the public API, expose a tiny `#[doc(hidden)]` module gated behind a non-default feature (e.g. `#[cfg(feature = "fuzzing")]` — ensure `contrib/test_vars.sh` excludes it or tests it cleanly without adding any dependencies).

2. **`encoded_api` (raw `&[u8]`):**
   * Splits fuzz input into `(address, message, payload)` strings and calls `verify_simple_encoded`, `verify_full_encoded`, `verify_pof_encoded`, and `verify_legacy_encoded`.
   * **Invariants:**
     * Never panics and stays within bounded memory/time.
     * Whenever the typed artifact decodes cleanly, the encoded entrypoint and typed entrypoint (`verify_simple` / `verify_full` / `verify_pof`) return the same verdict class (`Valid` / `Inconclusive` / `Invalid`).

3. **`attacker_vs_kernel` (`arbitrary::Arbitrary` + `bitcoinkernel`):**
   * Structure-aware fuzzer that uses `Arbitrary` to pick victim spend type, attacker signing strategy, and transaction/witness mutations (reusing generator helpers from `differential/`).
   * **Invariants:**
     * Forgeries never return `Verification::Valid`.
     * `bip322` returning `Verification::Valid` always implies `bitcoinkernel::verify(..., VERIFY_ALL)` returns `Ok(())` on every input.

### 3. Tooling & CI
* Add `just fuzz <target>` recipe in `justfile`:
  ```just
  fuzz target:
    cargo +nightly fuzz run {{ target }} -- -max_total_time=60
  ```
* Add a lightweight CI workflow (scheduled nightly and/or short 30s-per-target PR smoke run on Linux `nightly`) so fuzz harnesses stay compiling and continuously exercised.
