# SPDX-License-Identifier: Apache-2.0
"""Check which workspace crates cave-home-binary never reaches.

This is a list that describes. It is no permission to take a crate out.

Reads every crates/*/Cargo.toml with tomllib and follows dependencies and
build-dependencies, including optional, renamed and target-specific ones.
dev-dependencies are ignored. Without an option it checks
scripts/crate-reach.txt. With --table it prints one line per unreached crate:
its name, the number of lines of Rust under src, its workspace users, and its
reason, separated by " | ".
"""

import argparse
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

START = "cave-home-binary"
SCRIPT_ROOT = Path(__file__).resolve().parents[1]


@dataclass
class Crate:
    name: str
    manifest: Path
    data: dict
    dependencies: set[str] = field(default_factory=set)


@dataclass
class Scan:
    root: Path
    crates: dict[str, Crate]
    errors: list[str]
    reached: set[str]
    users: dict[str, set[str]]

    @property
    def unreached(self) -> set[str]:
        return set(self.crates) - self.reached


def _shown(path: Path, root: Path) -> str:
    try:
        return str(path.relative_to(root))
    except ValueError:
        return str(path)


def _read_manifest(manifest: Path, root: Path) -> tuple[dict | None, str | None]:
    try:
        with manifest.open("rb") as file:
            data = tomllib.load(file)
    except (OSError, UnicodeError, tomllib.TOMLDecodeError) as error:
        return None, f"cannot read {_shown(manifest, root)}: {error}"

    package = data.get("package")
    name = package.get("name") if isinstance(package, dict) else None
    if not isinstance(name, str) or not name.strip():
        return None, f"cannot read {_shown(manifest, root)}: no package name"
    return data, None


def _dependency_names(data: dict) -> set[str]:
    """The packages that this crate names, whatever it calls them itself."""
    names: set[str] = set()
    for part in [data, *data.get("target", {}).values()]:
        for kind in ("dependencies", "build-dependencies"):
            for alias, how in part.get(kind, {}).items():
                details = how if isinstance(how, dict) else {}
                if details.get("workspace"):
                    raise ValueError(f"{alias} takes its form from the workspace")
                names.add(details.get("package", alias))
    return names


def _member_errors(root: Path) -> list[str]:
    """The workspace of Cargo and the folders in crates have to be the same."""
    try:
        text = (root / "Cargo.toml").read_text(encoding="utf-8")
        members = set(tomllib.loads(text)["workspace"]["members"])
    except (OSError, KeyError, ValueError) as error:
        return [f"cannot read the members in Cargo.toml: {error}"]
    folders = {f"crates/{one.parent.name}" for one in root.glob("crates/*/Cargo.toml")}
    return [f"only in Cargo.toml or only in crates: {one}" for one in sorted(members ^ folders)]


def _load_crates(root: Path) -> tuple[dict[str, Crate], list[str]]:
    crates: dict[str, Crate] = {}
    errors: list[str] = []
    crates_dir = root / "crates"

    try:
        children = sorted(crates_dir.iterdir())
    except OSError as error:
        return crates, [f"cannot read {_shown(crates_dir, root)}: {error}"]

    for child in children:
        manifest = child / "Cargo.toml"
        if not child.is_dir() or not manifest.is_file():
            continue

        data, error = _read_manifest(manifest, root)
        if error is not None:
            errors.append(error)
            continue

        name = data["package"]["name"]
        if name in crates:
            errors.append(
                f"cannot read {_shown(manifest, root)}: "
                f"duplicate package name {name}"
            )
            continue

        try:
            crates[name] = Crate(name, manifest, data, _dependency_names(data))
        except (AttributeError, ValueError) as error:
            errors.append(f"cannot read {_shown(manifest, root)}: {error}")

    return crates, errors


def scan_workspace(root: Path, start: str = START) -> Scan:
    root = Path(root)
    crates, errors = _load_crates(root)

    users = {name: set() for name in crates}
    for crate in crates.values():
        for dependency in crate.dependencies:
            if dependency in crates:
                users[dependency].add(crate.name)

    reached: set[str] = set()
    if start not in crates:
        errors.append(f"cannot find the start crate {start}")
    else:
        reached.add(start)
        pending = [start]
        while pending:
            current = pending.pop()
            for dependency in crates[current].dependencies:
                if dependency in crates and dependency not in reached:
                    reached.add(dependency)
                    pending.append(dependency)

    return Scan(root, crates, errors, reached, users)


def read_table(path: Path) -> tuple[dict[str, str], list[str]]:
    reasons: dict[str, str] = {}
    errors: list[str] = []

    try:
        lines = Path(path).read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeError) as error:
        return reasons, [f"cannot read {path}: {error}"]

    for number, line in enumerate(lines, 1):
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if ":" not in stripped:
            errors.append(f"{path}:{number}: line has no reason: {stripped}")
            continue

        name, reason = stripped.split(":", 1)
        name, reason = name.strip(), reason.strip()
        if not reason:
            errors.append(f"{path}:{number}: line has no reason: {name}")
        if name in reasons:
            errors.append(f"{path}:{number}: duplicate line for {name}")
            continue
        reasons[name] = reason

    return reasons, errors


def table_errors(scan: Scan, path: Path) -> list[str]:
    reasons, errors = read_table(path)
    known = set(scan.crates)

    for name in reasons:
        if name not in known:
            errors.append(f"{path}: unknown crate: {name}")
        elif name in scan.reached:
            errors.append(f"{path}: crate is reached: {name}")

    for name in sorted(scan.unreached):
        if name not in reasons:
            errors.append(f"{path}: missing crate: {name}")

    return errors


def check(
    root: Path = SCRIPT_ROOT,
    table_path: Path | None = None,
    start: str = START,
) -> list[str]:
    root = Path(root)
    if table_path is None:
        table_path = root / "scripts" / "crate-reach.txt"
    scan = scan_workspace(root, start)
    return [*_member_errors(root), *scan.errors, *table_errors(scan, Path(table_path))]


def _rust_line_count(crate: Crate) -> int:
    """How many lines of Rust the crate has under its src folder."""
    src = crate.manifest.parent / "src"
    if not src.is_dir():
        return 0
    try:
        files = sorted(src.rglob("*.rs"))
    except OSError:
        return 0

    total = 0
    for file in files:
        if not file.is_file():
            continue
        try:
            text = file.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        total += len(text.splitlines())
    return total


def format_table(scan: Scan, table_path: Path) -> str:
    reasons, errors = read_table(Path(table_path))
    if errors:
        raise ValueError("\n".join(errors))

    lines = []
    for name in sorted(scan.unreached):
        users = ", ".join(sorted(scan.users[name])) or "(none)"
        count = _rust_line_count(scan.crates[name])
        lines.append(f"{name} | {count} | {users} | {reasons[name]}")
    return "\n".join(lines) + "\n"


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--table", action="store_true", help="print the table")
    parser.add_argument("--root", type=Path, default=SCRIPT_ROOT)
    args = parser.parse_args(arguments)

    root = Path(args.root)
    errors = check(root)
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1

    if args.table:
        table_path = root / "scripts" / "crate-reach.txt"
        print(format_table(scan_workspace(root), table_path), end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
