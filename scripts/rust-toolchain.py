#!/usr/bin/env python3
"""Keeps the pinned Rust version in one place (decision `rust-toolchain-pin`).

`rust-toolchain.toml` names the Rust release that builds and lints Urðr.
The workflows install it with `dtolnay/rust-toolchain@<version>`, which
cannot read that file, so the version is repeated there. This script
checks that every copy agrees, and moves them all to a new release.

    python3 scripts/rust-toolchain.py check
    python3 scripts/rust-toolchain.py bump 1.101.0

`@nightly` (fuzzing) and the minimum supported version (`rust-version` in
`Cargo.toml`, used by the MSRV job) are left alone.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TOOLCHAIN = ROOT / "rust-toolchain.toml"
PIN = re.compile(r"(dtolnay/rust-toolchain@)([0-9A-Za-z.\-]+)")


def pinned() -> str:
    m = re.search(r'^channel\s*=\s*"([^"]+)"', TOOLCHAIN.read_text(), re.M)
    if not m:
        sys.exit(f"{TOOLCHAIN}: no channel")
    return m.group(1)


def msrv() -> str:
    m = re.search(r'^rust-version\s*=\s*"([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)
    if not m:
        sys.exit("Cargo.toml: no rust-version")
    return m.group(1)


def workflow_files():
    gh = ROOT / ".github"
    return sorted(p for p in gh.rglob("*") if p.suffix in (".yml", ".yaml"))


def left_alone(version: str) -> bool:
    return version == "nightly" or version in (msrv(), msrv() + ".0")


def check() -> int:
    want = pinned()
    if not re.fullmatch(r"1\.\d+\.\d+", want):
        print(f"rust-toolchain.toml: channel {want!r} is not an exact release like 1.100.0")
        return 1
    wrong = []
    for path in workflow_files():
        for n, line in enumerate(path.read_text().splitlines(), 1):
            for m in PIN.finditer(line):
                if m.group(2) != want and not left_alone(m.group(2)):
                    wrong.append(f"{path.relative_to(ROOT)}:{n}: @{m.group(2)}")
    if wrong:
        print(f"These workflows do not install the pinned Rust {want}:")
        print("\n".join(f"  {w}" for w in wrong))
        print(f"Run: python3 scripts/rust-toolchain.py bump {want}")
        return 1
    print(f"every workflow uses Rust {want}")
    return 0


def bump(version: str) -> int:
    if not re.fullmatch(r"1\.\d+\.\d+", version):
        sys.exit(f"{version!r} is not an exact release like 1.100.0")
    text = TOOLCHAIN.read_text()
    TOOLCHAIN.write_text(re.sub(r'^(channel\s*=\s*)"[^"]+"', rf'\1"{version}"', text, flags=re.M))
    for path in workflow_files():
        old = path.read_text()
        new = PIN.sub(lambda m: m.group(0) if left_alone(m.group(2)) else m.group(1) + version, old)
        if new != old:
            path.write_text(new)
    print(f"pinned Rust {version}; now fix any new clippy or rustc warnings")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["check"]:
        sys.exit(check())
    if len(sys.argv) == 3 and sys.argv[1] == "bump":
        sys.exit(bump(sys.argv[2]))
    sys.exit(__doc__)
