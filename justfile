watch +args='test':
  cargo watch --clear --exec '{{args}}'

clippy:
  cargo clippy --all --all-targets -- --deny warnings
  cargo clippy --manifest-path differential/Cargo.toml --all-targets -- --deny warnings
  cargo clippy --manifest-path fuzz/Cargo.toml --all-targets -- --deny warnings

ci: clippy differential
  cargo fmt -- --check
  cargo fmt --manifest-path differential/Cargo.toml -- --check
  cargo fmt --manifest-path fuzz/Cargo.toml -- --check
  cargo test --all
  cargo run --example simple_sign_verify
  cargo run --example multisig_psbt
  cargo run --example proof_of_funds
  cargo run --example verify_auto

fmt:
  cargo fmt --all
  cargo fmt --manifest-path differential/Cargo.toml --all
  cargo fmt --manifest-path fuzz/Cargo.toml --all

doc:
  cargo doc --all --open

outdated:
  cargo outdated -R --workspace

unused:
  cargo +nightly udeps

coverage:
  cargo llvm-cov

mutants:
  cargo mutants -- --lib --all-features

differential:
  cargo test --manifest-path differential/Cargo.toml

fuzz target seconds='60':
  cargo +nightly fuzz run {{ target }} -- -max_total_time={{ seconds }}

fuzz-all seconds='60':
  {{ just_executable() }} fuzz preflight_parity {{ seconds }}
  {{ just_executable() }} fuzz encoded_api {{ seconds }}
  {{ just_executable() }} fuzz attacker_vs_kernel {{ seconds }}

locks:
  #!/usr/bin/env bash
  set -euo pipefail
  for file in Cargo-minimal.lock Cargo-recent.lock; do
      cp Cargo.lock "$file"
      cargo check
  done

prepare-release revision='master':
  #!/usr/bin/env bash
  set -euxo pipefail
  git checkout {{ revision }}
  git pull origin {{ revision }}
  echo >> CHANGELOG.md
  git log --pretty='format:- %s' >> CHANGELOG.md
  $EDITOR CHANGELOG.md
  $EDITOR Cargo.toml
  version=`sed -En 's/version[[:space:]]*=[[:space:]]*"([^"]+)"/\1/p' Cargo.toml | head -1`
  cargo check
  git checkout -b release-$version
  git add -u
  git commit -m "Release $version"
  gh pr create --web

publish-release revision='master':
  #!/usr/bin/env bash
  set -euxo pipefail
  rm -rf tmp/release
  git clone https://github.com/rust-bitcoin/bip322.git tmp/release
  cd tmp/release
  git checkout {{ revision }}
  cargo publish
  cd ../..
  rm -rf tmp/release
