# SPDX-License-Identifier: Apache-2.0
"""Public CI emits only bounded aggregate rule counts; no finding locators."""
from collections import Counter
import json
from pathlib import Path, PurePosixPath
import re
import sys

MAX_REPORT = 16 * 1024 * 1024
MAX_FINDINGS = 10_000


def summarize(raw: bytes, mode: str, exit_status: int) -> list[dict]:
    if mode not in {"history", "worktree"} or exit_status not in {0, 1}:
        raise ValueError("scanner execution failed")
    if not raw or len(raw) > MAX_REPORT:
        raise ValueError("report size")
    data = json.loads(raw)
    if not isinstance(data, list) or len(data) > MAX_FINDINGS:
        raise ValueError("report shape")
    if bool(data) != bool(exit_status):
        raise ValueError("scanner status/report mismatch")
    output = []
    for item in data:
        if not isinstance(item, dict):
            raise ValueError("finding shape")
        rule = item.get("RuleID")
        path = item.get("File")
        line = item.get("StartLine")
        commit = item.get("Commit", "")
        if not isinstance(rule, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,128}", rule):
            raise ValueError("rule metadata")
        if not isinstance(path, str):
            raise ValueError("path metadata")
        path = path.removeprefix("/src/")
        if not re.fullmatch(r"[a-zA-Z0-9_./-]{1,512}", path) or PurePosixPath(path).is_absolute() or ".." in PurePosixPath(path).parts:
            raise ValueError("unsafe path metadata")
        if type(line) is not int or line < 1:
            raise ValueError("line metadata")
        if mode == "history":
            if not isinstance(commit, str) or not re.fullmatch(r"[0-9a-f]{40}", commit):
                raise ValueError("commit metadata")
        elif commit not in {"", None}:
            raise ValueError("unexpected worktree commit")
        output.append({"rule": rule, "path": path, "line": line, "commit": commit or ""})
    return output


def public_summary(records: list[dict], mode: str, status: int) -> str:
    # Public output deliberately excludes paths, lines, commit IDs, secrets,
    # match text, fingerprints and all other per-finding information.
    counts = Counter(record["rule"] for record in records)
    lines = [f"Gitleaks {mode}: {len(records)} finding(s), exit={status}"]
    lines.extend(f"Rule class {rule}: {count}" for rule, count in sorted(counts.items()))
    return "\n".join(lines)


def main(path: Path, mode: str, status: int) -> int:
    if path.is_symlink() or not path.is_file() or path.stat().st_size > MAX_REPORT:
        raise ValueError("invalid report path")
    records = summarize(path.read_bytes(), mode, status)
    print(public_summary(records, mode, status))
    return status


if __name__ == "__main__":
    try:
        if len(sys.argv) != 4:
            raise ValueError("path, scan mode and status required")
        raise SystemExit(main(Path(sys.argv[1]), sys.argv[2], int(sys.argv[3])))
    except (OSError, ValueError, TypeError, AttributeError, KeyError) as err:
        print(f"Gitleaks evidence rejected: {type(err).__name__}", file=sys.stderr)
        raise SystemExit(1)
