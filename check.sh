#!/bin/sh
# All checks. `./check.sh --measure` also measures the release build, in an
# invisible window: you can continue to work.
set -eu
cd "$(dirname "$0")"
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --quiet
if [ "${1:-}" = "--measure" ]; then
    cargo build --release
    for _ in 1 2 3; do target/release/ashlar --measure; done
fi
