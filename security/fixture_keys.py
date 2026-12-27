# SPDX-License-Identifier: Apache-2.0
"""Pin the three committed TLS test fixture private keys; never print key data."""
from hashlib import sha256
from pathlib import Path
import subprocess
import sys

PREFIX = "crates/cave-home-apiserver-rs/tests/fixtures/"
CURRENT = {
    "ca.key": "e82ad1e1adc6109b9674208855a6f5bedc59015cc893f4aade5f7706f0c60637",
    "client.key": "4c89ac28a066c6627182b641bc4e26d06be8a93e3ffa6638bc775167c4be7691",
    "server.key": "9249b9614737b81540ae334e84160c9eee2e395395fa1944ef2f6e279aac4980",
}
HISTORY = {
    "61def6b796b05fe405753d1856eae2f90ca4a6cf": {
        "ca.key": CURRENT["ca.key"],
        "client.key": "d9402edac615666f63c5f5fe18f8398c54e69cb0084193f6c4e31fdbefbf3f47",
        "server.key": "31cf0def48fc2336a7c1cc9c0c906177b9462ad8a62891c91f906242c9f7f6b5",
    },
    "e7ab63faeac7cd6b6accb53e088fe640a1b8caa3": CURRENT,
}


def digest_matches(raw: bytes, expected: str) -> bool:
    return len(raw) <= 65536 and sha256(raw).hexdigest() == expected


def git(root: Path, *args: str) -> bytes:
    return subprocess.run(["git", "-C", str(root), *args], check=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          timeout=30).stdout


def check(root: Path) -> None:
    tracked = git(root, "ls-files", "-z").decode("utf-8").split("\0")
    allowed = {PREFIX + name for name in CURRENT}
    # No newly committed private-key container unless explicitly reviewed.
    candidates = {name for name in tracked if Path(name).suffix.lower() in {".key", ".pem", ".p12", ".pfx"}}
    if candidates != allowed:
        raise ValueError("tracked key-container path set changed")
    for name, expected in CURRENT.items():
        p = root / PREFIX / name
        if p.is_symlink() or p.resolve() != p or not p.is_file() or p.stat().st_size > 65536:
            raise ValueError("fixture path or size changed")
        if not digest_matches(p.read_bytes(), expected):
            raise ValueError("fixture digest changed")
    for commit, values in HISTORY.items():
        for name, expected in values.items():
            if not digest_matches(git(root, "show", f"{commit}:{PREFIX}{name}"), expected):
                raise ValueError("historical fixture digest changed")
    print("Three public test-only fixture keys and their two reviewed historical versions match exact hashes.")


if __name__ == "__main__":
    try:
        check(Path(__file__).resolve().parents[1])
    except (OSError, ValueError, UnicodeError, subprocess.SubprocessError) as exc:
        print(f"Fixture guard failed: {type(exc).__name__}", file=sys.stderr)
        raise SystemExit(1)
