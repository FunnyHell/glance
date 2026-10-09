#!/bin/bash
# Linux check used during development: build, lint and test inside a container.
set -e
export DEBIAN_FRONTEND=noninteractive


rm -rf /work && mkdir /work && cd /src && tar --exclude=./target -cf - . | (cd /work && tar xf -)
cd /work
rustc --version
cargo fmt --all -- --check && echo FMT_OK
cargo clippy --workspace --all-targets -- -D warnings 2>&1 | tail -30
cargo test --workspace 2>&1 | grep -E 'test result|FAILED|panicked|error'
cargo build --release -p glance-app 2>&1 | tail -2
ls -la /target/release/glance
