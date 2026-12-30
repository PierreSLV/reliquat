# SPDX-License-Identifier: GPL-3.0-or-later
# Build, run and per-user install helpers for the reliquat applet. Nothing here uses sudo.

name := 'reliquat'
prefix := env('HOME') / '.local'
statusline := 'reliquat-statusline'
statusline-dst := prefix / 'bin' / statusline

# List the available recipes
default:
    @just --list

# Build the release binary of the applet
build:
    cargo build --locked --release -p reliquat

# Run the applet outside the panel as a standalone window (installs nothing)
run: build
    target/release/{{name}}

# Run formatting check, clippy and the test suite
check:
    cargo fmt --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    scripts/test-statusline.sh
    python3 scripts/test-install.py
    python3 scripts/test-export.py
    python3 scripts/flatpak-sources.py

# Measure ten minutes of headless idle activity for each profile, with and without history
idle:
    python3 scripts/idle.py

# Pre-publication checks: fmt, clippy, tests, statusline, cargo-audit, cargo-deny, gitleaks
publish-check:
    scripts/publish-check.sh

# Build the clean publication tree in cleaned/ (whitelist only, no internal files)
publish-tree:
    scripts/make-publish-tree.sh

# Print a snapshot of the current usage with the aictl CLI
snapshot:
    cargo run -q -p aictl

# Install the applet from this checkout for the current user
install:
    python3 scripts/manage-install.py --prefix "{{prefix}}" install --checkout .

# Build this checkout and restart the running panel instances
update:
    python3 scripts/manage-install.py --prefix "{{prefix}}" update --checkout .

# Restore the previous installation
rollback:
    python3 scripts/manage-install.py --prefix "{{prefix}}" rollback

# Show the installed version and rollback availability
install-status:
    python3 scripts/manage-install.py --prefix "{{prefix}}" status

# Create a local prebuilt bundle
package output:
    python3 scripts/manage-install.py package --checkout . --output "{{output}}"

# Show how to enable the status line script in Claude Code (never edits ~/.claude/settings.json)
statusline-setup:
    {{statusline-dst}} --setup

# Remove installed applet files after detaching it from the panel
uninstall:
    python3 scripts/manage-install.py --prefix "{{prefix}}" uninstall

# Build the Flatpak from this checkout and install it for the current user
flatpak:
    flatpak remote-add --if-not-exists --user flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak-builder --user --install --force-clean --install-deps-from=flathub \
        --state-dir=target/flatpak-state target/flatpak-build flatpak/io.github.PierreSLV.Reliquat.json

# Open the installed Flatpak in a window, next to the applet of the panel
flatpak-run:
    flatpak run io.github.PierreSLV.Reliquat

# Render the real widgets and compare the gallery with reviewed references
visual:
    python3 scripts/visual.py

# Approve the last reviewed gallery after verifying a reproducible second run
visual-accept:
    python3 scripts/visual.py --accept
