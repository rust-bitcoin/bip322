Changelog
=========

[0.0.13](https://github.com/rust-bitcoin/bip322/releases/tag/0.0.13) - 2026-12-30
---------------------------------------------------------------------------------

### Added
- Further hardening and ergonomics improvements (#104)
- Refine compat ergonomics (#103)
- Simplify API, unified verification, and wallet compat module (#102)
- Add fuzz harness (#101)
- Add bitcoinkernel differential tests and fix interpreter edge cases (#100)
- Harden verification with cargo-mutants (#99)
- Align verification with BIP-322 v2.2.0 and vendor official test vectors (#97)
- Add optional rand feature for Taproot Schnorr aux_rand (#96)
- Derive PartialEq and Eq for LockParams (#95)
- Harden public api (#93)
- Harden PSBT role bounds and finalizer interoperability (#94)
- Harden encoded limits (#92)
- Return inconclusive from the interpreter fallback (#91)
- Document network policy (#90)
- Add multisig PSBT and proof-of-funds examples (#87)
- Harden, modularize, and make spec compliant (#89)
- Add all official test vectors, document edges (#85)
- Add Verification enum (#84)
- Verify arbitrary witness scripts and script-path spends (#77)
- Add PSBT creator, signer and finalizer roles for BIP-322 (#75)

### Changed
- **Breaking:** `verify_*` return `Verification` instead of `Result`
- **Breaking:** `verify_*` take encoded strings; use `verify_witness`, `verify_transaction`, `verify_psbt` or `verify_legacy_signature` for decoded types
- **Breaking:** `sign_*` return `Proof`; call `.to_string()` for the encoded signature
- **Breaking:** `sign_full` and `sign_pof` no longer take `locks`; use `sign_full_with_options` or `sign_pof_with_options`
- **Breaking:** Remove the `*_encoded` and `create_message_signature_*` functions
- **Breaking:** `create_to_spend` returns `Transaction` instead of `Result`
- **Breaking:** The simple format rejects P2SH addresses; see `compat`

### Misc
- Remove sha2 dependency (#98)
- Update CI tooling (#88)

[0.0.12](https://github.com/rust-bitcoin/bip322/releases/tag/0.0.12) - 2026-08-31
---------------------------------------------------------------------------------

### Added
- Implement verification states, time locks and required consensus rules (#73)
- Add key mismatch tests and hardening (#81)
- Add BIP-322 signature variant prefixes (#71)

[0.0.11](https://github.com/rust-bitcoin/bip322/releases/tag/0.0.11) - 2026-08-02
---------------------------------------------------------------------------------

### Added
- Implement full proof of funds support (#67)
- Implement `P2PKH` support and legacy signing method (#66)
- Accept ECDSA signatures shorter than 71 bytes (#69)
- Add multisig support (#65)

### Changed
- Update MSRV to 1.74 (#79)

[0.0.10](https://github.com/rust-bitcoin/bip322/releases/tag/0.0.10) - 2025-09-05
---------------------------------------------------------------------------------

### Changed 
- Make Error enum public (#63)
- Check bounds in verify_full function to prevent panics (#62)
- Update deps (#57)
- Clean up tagged hash function (#55)

### Misc
- Remove website code (#53)
- Fixing responsive layout (#52)
- Remove theme picker (#50)
- Remove some wallets from website (#49)
- Fix static deploy (#48)
- New landing page (#47)
- Update Bitcoin crate (#46)
- Fix publish recipe (#45)

[0.0.9](https://github.com/rust-bitcoin/bip322/releases/tag/0.0.9) - 2024-10-18
-------------------------------------------------------------------------------

### Added
- Add option for auxillary randomness (#42)

[0.0.8](https://github.com/rust-bitcoin/bip322/releases/tag/0.0.8) - 2024-10-18
-------------------------------------------------------------------------------

### Added 
- Update rust-bitcoin (#38)
- Add rust-bitcoin CI (#37)
- Add MSRV for 1.63 (#34)

[0.0.7](https://github.com/raphjaph/bip322/releases/tag/0.0.7) - 2024-08-26
---------------------------------------------------------------------------

### Added 
- Sign and verify P2SH-P2WPKH (#32)
- Add util module (#30)

[0.0.6](https://github.com/raphjaph/bip322/releases/tag/0.0.6) - 2024-08-22
---------------------------------------------------------------------------

### Added
- Sign and verify P2WPKH (#26)
- Tweak README (#23)

[0.0.5](https://github.com/raphjaph/bip322/releases/tag/0.0.5) - 2024-08-10
---------------------------------------------------------------------------

### Added
- Add Snafu error types and proper Rust typed functions (#21)
- Add error types (#17)

[0.0.4](https://github.com/raphjaph/bip322/releases/tag/0.0.4) - 2024-08-09
---------------------------------------------------------------------------

### Added
- Update README (#18)
- Fix version (#16)

[0.0.3](https://github.com/raphjaph/bip322/releases/tag/0.0.3) - 2024-08-09
---------------------------------------------------------------------------

### Added
- Once again Github Actions (#14)
- Exclude some files from static site (#13)
- Fix deployment (#12)
- Refine deployment (#11)
- Compiling to wasm for website (#9)
- Add landing page (#8)

[0.0.2](https://github.com/raphjaph/bip322/releases/tag/0.0.2) - 2024-08-02
---------------------------------------------------------------------------

### Added
- Full Bip322 signatures (#5)
- Add Rust formatting config and README (#6)
- Add justfile (#2)
- Add Github Workflows (#1)
- Compiles and tests pass
- Initial commit
