#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Proves that every package is an update of the one before it: apt installs a
# file only if its version is a higher one. Needs dpkg.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

fail() { echo "FAILED: $*" >&2; exit 1; }

# What the script gives the commit of now, and a program built by hand now.
of_main=$("$here/../version.sh" --of-commit)
by_hand=$("$here/../version.sh" --by-hand)
[[ $of_main =~ ^[0-9.]+\+[0-9]{14}\.[0-9a-f]{7}$ ]] || fail "'$of_main' is not the version of a commit"
[[ $by_hand =~ ^[0-9.]+\+[0-9]{14}\.local$ ]] || fail "'$by_hand' is not that of a program built by hand"

before=0.0.0~older
for version in \
    0.0.0 \
    0.0.0+20261223133634.a8adfbd \
    0.0.0+20261223133635.0000001 \
    0.0.0+20261223133636.local \
    0.0.0+20270101000000.0000000 \
    0.1.0~rc1 \
    0.1.0~rc1+20270102000000.fffffff \
    0.1.0~rc2 \
    0.1.0 \
    0.1.0+20270103000000.0000000 \
    0.2.0; do
    dpkg --compare-versions "$before" lt "$version" || fail "$version is no update of $before"
    before=$version
done
dpkg --compare-versions 0.0.0+20261223133634.a8adfbd lt "$by_hand" || fail "$by_hand is no update"
# The commit that sets the version 0.2.0 becomes a package of main as well: that
# one is higher than the release (packaging/README.md, "A release").
dpkg --compare-versions 0.2.0+20270101000000.abcdef0 gt 0.2.0 || fail "the steps for a release are not so"
echo "Every version is an update of the one before it."
