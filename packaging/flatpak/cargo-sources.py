#!/usr/bin/env python3
"""Writes cargo-sources.json for the Flatpak build from Cargo.lock.

Flatpak builds run without network, so every crate is listed here as a download that
flatpak-builder fetches and checks (sha256 from Cargo.lock) before the build, unpacked into a
vendor folder that Cargo is pointed at. Run it again whenever Cargo.lock changes:

    python3 packaging/flatpak/cargo-sources.py

Only crates.io dependencies are supported; it stops on any other source.
"""

import json
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
VENDOR = "cargo/vendor"


def main() -> int:
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    sources = []
    for package in lock["package"]:
        source = package.get("source")
        if source is None:
            continue  # a workspace crate, built from the checkout
        if source != CRATES_IO:
            print(f"unsupported source for {package['name']}: {source}", file=sys.stderr)
            return 1
        name, version, checksum = package["name"], package["version"], package["checksum"]
        folder = f"{VENDOR}/{name}-{version}"
        sources.append(
            {
                "type": "archive",
                "archive-type": "tar-gzip",
                "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
                "sha256": checksum,
                "dest": folder,
            }
        )
        # Cargo checks vendored crates against this file; an empty file list skips per-file checks.
        sources.append(
            {
                "type": "inline",
                "contents": json.dumps({"package": checksum, "files": {}}),
                "dest": folder,
                "dest-filename": ".cargo-checksum.json",
            }
        )
    sources.append(
        {
            "type": "inline",
            "contents": f'[source.vendored-sources]\ndirectory = "{VENDOR}"\n\n'
            '[source.crates-io]\nreplace-with = "vendored-sources"\n',
            "dest": "cargo",
            "dest-filename": "config.toml",
        }
    )
    out = Path(__file__).with_name("cargo-sources.json")
    out.write_text(json.dumps(sources, indent=2) + "\n")
    print(f"{out.relative_to(ROOT)}: {len(sources) // 2} crates")
    return 0


if __name__ == "__main__":
    sys.exit(main())
