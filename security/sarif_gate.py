# SPDX-License-Identifier: Apache-2.0
"""Fail closed on absent, failed or non-empty CodeQL SARIF results."""
import json
from pathlib import Path
import sys

MAX_SARIF = 64 * 1024 * 1024


def count_findings(raw: bytes) -> int:
    if not raw or len(raw) > MAX_SARIF:
        raise ValueError("invalid SARIF size")
    obj = json.loads(raw)
    if not isinstance(obj, dict) or obj.get("version") != "2.1.0":
        raise ValueError("invalid SARIF version")
    runs = obj.get("runs")
    if not isinstance(runs, list) or not runs:
        raise ValueError("missing analyzer runs")
    count = 0
    for run in runs:
        if not isinstance(run, dict) or run.get("tool", {}).get("driver", {}).get("name") != "CodeQL":
            raise ValueError("unexpected analyzer")
        results = run.get("results")
        if not isinstance(results, list) or not all(isinstance(r, dict) and isinstance(r.get("ruleId"), str) and r["ruleId"] for r in results):
            raise ValueError("invalid results")
        for invocation in run.get("invocations", []):
            if invocation.get("executionSuccessful") is False:
                raise ValueError("failed analyzer")
            if any(note.get("level") == "error" for note in invocation.get("toolExecutionNotifications", [])):
                raise ValueError("analyzer execution error")
        count += len(results)
    return count


def main(folder: Path) -> int:
    files = sorted(folder.rglob("*.sarif"))
    if not files:
        raise ValueError("no SARIF output")
    count = 0
    for path in files:
        if not path.is_file() or path.is_symlink() or path.stat().st_size > MAX_SARIF:
            raise ValueError("invalid SARIF file")
        count += count_findings(path.read_bytes())
    print(f"CodeQL findings: {count}; SARIF files: {len(files)}")
    return int(count != 0)


if __name__ == "__main__":
    try:
        if len(sys.argv) != 2:
            raise ValueError("one output folder required")
        raise SystemExit(main(Path(sys.argv[1])))
    except (OSError, ValueError, TypeError, AttributeError, KeyError) as exc:
        print(f"SARIF gate failed: {type(exc).__name__}", file=sys.stderr)
        raise SystemExit(1)
