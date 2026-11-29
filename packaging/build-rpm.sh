#!/usr/bin/env bash
set -Eeuo pipefail

PROJECT_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$PROJECT_ROOT"

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: Rust/Cargo is not installed." >&2
    exit 1
fi

if ! command -v cargo-generate-rpm >/dev/null 2>&1; then
    echo "Installing cargo-generate-rpm..."
    cargo install --locked cargo-generate-rpm
fi

VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
if [[ -z "$VERSION" ]]; then
    echo "ERROR: Could not read package version from Cargo.toml." >&2
    exit 1
fi

echo "Building Boxes Image Optimizer $VERSION..."
cargo fmt -- --check
cargo test
cargo build --release

echo "Generating Fedora RPM..."
cargo generate-rpm

RPM_FILE="$(find target/generate-rpm -maxdepth 1 -type f -name '*.rpm' -print -quit)"
if [[ -z "$RPM_FILE" ]]; then
    echo "ERROR: cargo generate-rpm did not produce an RPM." >&2
    exit 1
fi

echo
echo "RPM successfully generated:"
ls -lh "$RPM_FILE"

if command -v rpm >/dev/null 2>&1; then
    echo
    echo "Package information:"
    rpm -qpi "$RPM_FILE"
    echo
    echo "Package contents:"
    rpm -qpl "$RPM_FILE"
fi

echo
echo "Output: $PROJECT_ROOT/$RPM_FILE"
