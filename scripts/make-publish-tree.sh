#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds <repo root>/cleaned/ from a whitelist of tracked or non-ignored files.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root"
dest="$root/cleaned"

if [ "$dest" != "$(pwd -P)/cleaned" ] || [ "$(basename "$dest")" != "cleaned" ] || [ ! -d "$root/.git" ]; then
    echo "Refusing to run: unexpected target $dest" >&2
    exit 1
fi

whitelist=(
    Cargo.toml Cargo.lock rustfmt.toml .gitignore deny.toml .gitleaks.toml
    justfile LICENSE NOTICE README.md ARCHITECTURE.md CONTRIBUTING.md
    SECURITY.md assets/ crates/ scripts/ docs/ flatpak/
)

rm -rf -- "$dest"
mkdir -p "$dest"

missing=()
count=0
for entry in "${whitelist[@]}"; do
    files=()
    while IFS= read -r -d '' f; do
        files+=("$f")
    done < <(git ls-files -z --cached --others --exclude-standard -- "$entry")
    if [ "${#files[@]}" -eq 0 ]; then
        echo "warning: missing from whitelist: $entry" >&2
        missing+=("$entry")
        continue
    fi
    for f in "${files[@]}"; do
        [ -e "$f" ] || continue
        case "$f" in
            HANDOFF.md|CLAUDE.md|docs/audit-*|.claude/*|PROMPT_ETAPE0.md|setup-cosmic-ai-usage.sh|target/*|cleaned/*|.git/*) continue ;;
        esac
        mkdir -p "$dest/$(dirname "$f")"
        cp -p -- "$f" "$dest/$f"
        count=$((count + 1))
    done
done

# Final verification: no internal file may end up in cleaned/.
bad=0
for name in HANDOFF.md CLAUDE.md .claude PROMPT_ETAPE0.md setup-cosmic-ai-usage.sh target cleaned .git; do
    if [ -e "$dest/$name" ]; then
        echo "error: forbidden entry in cleaned/: $name" >&2
        bad=1
    fi
done
if find "$dest" \( -name 'HANDOFF*' -o -name 'PROMPT_ETAPE0*' \) | grep -q .; then
    echo "error: HANDOFF/PROMPT_ETAPE0 file found in cleaned/" >&2
    bad=1
fi
[ "$bad" -eq 0 ] || exit 1

echo "cleaned/: $count files copied"
if [ "${#missing[@]}" -gt 0 ]; then
    echo "Missing whitelist entries: ${missing[*]}"
fi
