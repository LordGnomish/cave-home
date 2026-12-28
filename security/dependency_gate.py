# SPDX-License-Identifier: Apache-2.0
"""Assert that OSV audited every pinned Python build-tool declaration."""
import json
from pathlib import Path
import re
import sys


def expected_requirements(text: str) -> set[tuple[str, str]]:
    found = set()
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or line.startswith("--hash=sha256:"):
            continue
        m = re.fullmatch(r"([a-zA-Z0-9._-]+)==([a-zA-Z0-9._+-]+)\s*\\?", line)
        if not m:
            raise ValueError("unsupported requirement declaration")
        found.add((m[1].lower().replace("_", "-"), m[2]))
    if not found:
        raise ValueError("no pinned requirements")
    return found


def osv_coverage(raw: bytes, expected: set[tuple[str, str]]) -> None:
    obj = json.loads(raw)
    results = obj.get("results")
    if not isinstance(results, list) or not results:
        raise ValueError("missing OSV scan data")
    found = set()
    for result in results:
        for entry in result["packages"]:
            package = entry["package"]
            if package["ecosystem"] != "PyPI":
                raise ValueError("wrong OSV ecosystem")
            found.add((package["name"].lower().replace("_", "-"), package["version"]))
            if entry.get("vulnerabilities"):
                raise ValueError("vulnerable package")
    if found != expected:
        raise ValueError("incomplete or unexpected Python package coverage")


if __name__ == "__main__":
    try:
        if len(sys.argv) != 3:
            raise ValueError("requirements and report paths required")
        expected = expected_requirements(Path(sys.argv[1]).read_text())
        osv_coverage(Path(sys.argv[2]).read_bytes(), expected)
        print(f"OSV coverage verified for {len(expected)} pinned Python build tools.")
    except (OSError, ValueError, TypeError, KeyError, AttributeError) as err:
        print(f"Python dependency gate failed: {type(err).__name__}", file=sys.stderr)
        raise SystemExit(1)
