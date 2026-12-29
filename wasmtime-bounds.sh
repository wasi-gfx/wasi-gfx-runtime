#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

# Checks that the workspace compiles against the oldest and the newest wasmtime release the requirement in Cargo.toml allows.
# The CTS host is left out: it only needs to build against the wasmtime in Cargo.lock, which the CI test jobs use.
# Cargo.toml and Cargo.lock are restored afterwards, even if a check fails.

cp Cargo.toml Cargo.toml.backup
cp Cargo.lock Cargo.lock.backup
trap 'mv Cargo.toml.backup Cargo.toml; mv Cargo.lock.backup Cargo.lock' EXIT

check() {
    cargo check --workspace --exclude cts
}

# wasmtime-wasi requires the exactly matching wasmtime, and `cargo update --precise` can only pin one package.
# So pin both requirements to the low end and let cargo resolve.
low=$(sed -nE 's/^wasmtime = (\{ version = )?"[>=^]*([0-9]+).*/\2/p' Cargo.toml)
: "${low:?could not read the wasmtime lower bound from Cargo.toml}"
sed -i.sedbak -E "s/^(wasmtime(-wasi)? = (\\{ version = )?)\"[^\"]*\"/\\1\"=$low.0.0\"/" Cargo.toml
rm Cargo.toml.sedbak
check

cp Cargo.toml.backup Cargo.toml
cp Cargo.lock.backup Cargo.lock
cargo update wasmtime wasmtime-wasi
check
