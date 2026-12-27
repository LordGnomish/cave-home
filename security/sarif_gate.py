# SPDX-License-Identifier: Apache-2.0
"""Fail closed on absent, failed or non-empty CodeQL SARIF results."""
import json
import math
from pathlib import Path
import sys

MAX_SARIF = 64 * 1024 * 1024


def strict_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def reject_nonfinite(_value):
    raise ValueError("invalid nonfinite JSON number")


def finite_float(value):
    number = float(value)
    if not math.isfinite(number):
        raise ValueError("invalid nonfinite JSON number")
    return number


def count_findings(raw: bytes) -> int:
    if not raw or len(raw) > MAX_SARIF:
        raise ValueError("invalid SARIF size")
    obj = json.loads(raw, object_pairs_hook=strict_pairs,
                     parse_constant=reject_nonfinite, parse_float=finite_float)
    if not isinstance(obj, dict) or obj.get("version") != "2.1.0":
        raise ValueError("invalid SARIF version")
    runs = obj.get("runs")
    if not isinstance(runs, list) or not runs:
        raise ValueError("missing analyzer runs")
    count = 0
    for run in runs:
        if not isinstance(run, dict):
            raise ValueError("invalid analyzer run")
        tool = run.get("tool")
        driver = tool.get("driver") if isinstance(tool, dict) else None
        if not isinstance(driver, dict) or driver.get("name") != "CodeQL":
            raise ValueError("unexpected analyzer")
        results = run.get("results")
        if not isinstance(results, list) or not all(isinstance(r, dict) and isinstance(r.get("ruleId"), str) and r["ruleId"] for r in results):
            raise ValueError("invalid results")
        invocations = run.get("invocations", [])
        if not isinstance(invocations, list):
            raise ValueError("invalid analyzer invocations")
        for invocation in invocations:
            # SARIF 2.1.0 §3.20.14: required Boolean per invocation.
            if not isinstance(invocation, dict) or invocation.get("executionSuccessful") is not True:
                raise ValueError("failed or malformed analyzer invocation")
            # §3.20.21–22: execution AND configuration errors mean failed run.
            for field in ("toolExecutionNotifications", "toolConfigurationNotifications"):
                notes = invocation.get(field, [])
                if not isinstance(notes, list):
                    raise ValueError("invalid analyzer notifications")
                for note in notes:
                    if not isinstance(note, dict) or not isinstance(note.get("message"), dict):
                        raise ValueError("invalid analyzer notification")
                    if "level" in note and note["level"] not in ("error", "warning", "note", "none"):
                        raise ValueError("invalid analyzer notification level")
                    if note.get("level") == "error":
                        raise ValueError("analyzer execution or configuration error")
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
