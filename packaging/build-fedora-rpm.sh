#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${repo_root}"

if ! command -v desktop-file-validate >/dev/null 2>&1; then
    printf '%s\n' 'Missing desktop-file-utils. Install it with: sudo dnf install desktop-file-utils' >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
    printf '%s\n' 'Rust/Cargo is required to build the RPM.' >&2
    exit 1
fi

printf '%s\n' 'Validating GNOME desktop launcher...'
desktop-file-validate data/desktop/io.github.sprioletta.BoxesImageOptimizer.desktop

printf '%s\n' 'Building optimized application...'
cargo build --release

if ! cargo generate-rpm --help >/dev/null 2>&1; then
    printf '%s\n' 'Installing cargo-generate-rpm...'
    cargo install --locked cargo-generate-rpm
fi

printf '%s\n' 'Generating Fedora RPM...'
cargo generate-rpm

printf '\nRPM package(s):\n'
find target/generate-rpm -maxdepth 1 -type f -name '*.rpm' -print
