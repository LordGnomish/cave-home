#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Prints the version of the package, which is that of the workspace in the way
# Debian writes it: 1.2.0-rc.1 comes before 1.2.0, so it is 1.2.0~rc.1.
#
# With a tag as its argument (v1.2.0) it fails unless the tag names that
# version: the program and its package would disagree.
set -euo pipefail

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$(dirname "$0")/../Cargo.toml")
[ -n "$version" ] || { echo "version.sh: no version in Cargo.toml" >&2; exit 1; }
if [ $# -gt 0 ] && [ "$1" != "v$version" ]; then
    echo "version.sh: the tag is $1, and Cargo.toml says $version: change the version there first" >&2
    exit 1
fi
echo "${version/-/\~}"
