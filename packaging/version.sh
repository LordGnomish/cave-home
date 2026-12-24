#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Prints the version of the package, which is that of the workspace in the way
# Debian writes it: 1.2.0-rc.1 comes before 1.2.0, so it is 1.2.0~rc.1.
#
#   version.sh v1.2.0        fails unless the tag names that version: the
#                            program and its package would disagree
#   version.sh --of-commit   1.2.0+<when>.<hash>, for a package of a commit
#   version.sh --by-hand     1.2.0+<now>.local, for a program built by hand
#
# apt takes a file for an update only if its version is a higher one. The time,
# in UTC and to the second, makes it one, and a release with a higher number is
# higher still. The release with the same number is not: see README.md.
# trial/versions.sh proves the order.
set -euo pipefail

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$(dirname "$0")/../Cargo.toml")
[ -n "$version" ] || { echo "version.sh: no version in Cargo.toml" >&2; exit 1; }
of_package=${version/-/\~}
case ${1:-} in
    '' | "v$version") echo "$of_package" ;;
    --of-commit)
        echo "$of_package+$(TZ=UTC git log -1 --date=format-local:%Y%m%d%H%M%S --format=%cd).$(git rev-parse HEAD | cut -c 1-7)"
        ;;
    --by-hand) echo "$of_package+$(date -u +%Y%m%d%H%M%S).local" ;;
    *)
        echo "version.sh: the tag is $1, and Cargo.toml says $version: change the version there first" >&2
        exit 1
        ;;
esac
