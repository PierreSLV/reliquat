#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Pre-publication checks. Verifies all tools first, then runs each step and
# stops at the first failure. Installs nothing.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

missing=0
need() { # tool, install hint
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "Missing tool: $1" >&2
        echo "  Install with: $2" >&2
        missing=1
    fi
}
need cargo-audit "cargo install --locked cargo-audit"
need cargo-deny "cargo install --locked cargo-deny"
need gitleaks "sudo dnf install gitleaks  (Fedora), or see https://github.com/gitleaks/gitleaks#installing"
if [ "$missing" -ne 0 ]; then
    echo "publish-check: install the missing tools above and run again." >&2
    exit 1
fi

step() { echo; echo "==> $*"; }

step "cargo fmt --check"
cargo fmt --check
step "cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings
step "cargo test"
cargo test --workspace
step "scripts/test-statusline.sh"
scripts/test-statusline.sh
step "installer tests"
python3 scripts/test-install.py
step "export tests"
python3 scripts/test-export.py
step "Flatpak sources"
python3 scripts/flatpak-sources.py

step "cargo audit"
cargo audit
step "cargo deny check"
cargo deny check
step "gitleaks dir"
gitleaks dir . --redact --config .gitleaks.toml

echo
echo "publish-check: all checks passed."
