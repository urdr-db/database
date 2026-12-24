#!/usr/bin/env python3
"""Moves the pinned Rust version (decision `rust-toolchain-pin`).

`rust-toolchain.toml` names the Rust release that builds and lints Urðr.
The workflows install what it names through `.github/actions/rust`, so the
version stands nowhere else.

    python3 scripts/rust-toolchain.py check
    python3 scripts/rust-toolchain.py bump 1.101.0

`check` fails if the file names no exact release. The nightly toolchain
(fuzzing) and the minimum supported version (`rust-version` in
`Cargo.toml`, used by the MSRV job) are separate.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TOOLCHAIN = ROOT / "rust-toolchain.toml"


def pinned() -> str:
    m = re.search(r'^channel\s*=\s*"([^"]+)"', TOOLCHAIN.read_text(), re.M)
    if not m:
        sys.exit(f"{TOOLCHAIN}: no channel")
    return m.group(1)


def check() -> int:
    have = pinned()
    if not re.fullmatch(r"1\.\d+\.\d+", have):
        print(f"rust-toolchain.toml: channel {have!r} is not an exact release like 1.100.0")
        return 1
    print(f"Rust is pinned to {have}")
    return 0


def bump(version: str) -> int:
    if not re.fullmatch(r"1\.\d+\.\d+", version):
        sys.exit(f"{version!r} is not an exact release like 1.100.0")
    text = TOOLCHAIN.read_text()
    TOOLCHAIN.write_text(re.sub(r'^(channel\s*=\s*)"[^"]+"', rf'\1"{version}"', text, flags=re.M))
    print(f"pinned Rust {version}; now fix any new clippy or rustc warnings")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["check"]:
        sys.exit(check())
    if len(sys.argv) == 3 and sys.argv[1] == "bump":
        sys.exit(bump(sys.argv[2]))
    sys.exit(__doc__)
