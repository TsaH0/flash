#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"
cargo build --target wasm32-unknown-unknown --release
mkdir -p prebuilt
cp target/wasm32-unknown-unknown/release/*.wasm prebuilt/
ls -lh prebuilt/*.wasm
