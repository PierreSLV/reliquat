#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check that flatpak/cargo-sources.json matches Cargo.lock.

With --complete, first bring the crates.io packages in line with Cargo.lock and
add the entries flatpak-cargo-generator leaves out when one repository is locked
both by revision and by default branch. A changed git dependency still needs the
generator itself.
"""

import argparse
import json
from pathlib import Path
import sys
import tomllib
from urllib.parse import parse_qs, urlparse

ROOT = Path(__file__).resolve().parent.parent
SOURCES = ROOT / "flatpak/cargo-sources.json"


def git_reference(source):
    url = urlparse(source.removeprefix("git+"))
    repository = f"https://{url.netloc}{url.path.removesuffix('.git')}"
    query = parse_qs(url.query)
    reference = tuple((key, query[key][0]) for key in ("rev", "tag", "branch") if key in query)
    return (repository, *reference), url.fragment


def crate_sources(package):
    """Same pair of entries as flatpak-cargo-generator."""
    name, checksum = f"{package['name']}-{package['version']}", package["checksum"]
    dest = f"cargo/vendor/{name}"
    return [
        {
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{package['name']}/{name}.crate",
            "sha256": checksum,
            "dest": dest,
        },
        {
            "type": "inline",
            "contents": json.dumps({"package": checksum, "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        },
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--complete", action="store_true")
    args = parser.parse_args()
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    sources = json.loads(SOURCES.read_text())
    config = sources[-1]
    checksums = {p["checksum"] for p in packages if "checksum" in p}
    git = [git_reference(p["source"]) for p in packages if p.get("source", "").startswith("git+")]

    def replaced():
        return {
            (s["git"], *((k, s[k]) for k in ("rev", "tag", "branch") if k in s))
            for s in tomllib.loads(config["contents"])["source"].values() if "git" in s
        }

    missing = sorted({ref for ref, _ in git} - replaced())
    if args.complete:
        crates = [p for p in packages if "checksum" in p]
        dests = {s["dest"] for s in sources if s["type"] == "archive"}
        kept = [s for s in sources[:-1] if s.get("dest") not in dests]
        # Crates first: they create cargo/vendor, where git packages are copied.
        sources = [*(entry for p in crates for entry in crate_sources(p)), *kept, config]
        for index, (repository, *reference) in enumerate(missing):
            lines = [f"\n[source.reliquat-extra-{index}]", f'git = "{repository}"']
            lines += [f'{key} = "{value}"' for key, value in reference]
            config["contents"] += "\n".join([*lines, 'replace-with = "vendored-sources"', ""])
        config["dest-filename"] = "config.toml"
        SOURCES.write_text(json.dumps(sources, indent=4) + "\n")
        missing = sorted({ref for ref, _ in git} - replaced())
    commits = {(s["url"], s["commit"]) for s in sources if s["type"] == "git"}
    kinds = [s["type"] for s in sources]
    if (
        missing
        or kinds.index("archive") > kinds.index("shell")
        or {s["sha256"] for s in sources if s["type"] == "archive"} != checksums
        or commits != {(ref[0], commit) for ref, commit in git}
    ):
        sys.exit("flatpak/cargo-sources.json does not match Cargo.lock. See docs/flatpak.md.")
    print("Flatpak sources match Cargo.lock.")


if __name__ == "__main__":
    main()
