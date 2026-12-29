#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Runs the tests of the workspace on the Linux that cave-home is made for: that
# of Debian 14, in a virtual machine (ADR-043).
#
#   packaging/trial/tests.sh <archive> [image]
#
# The archive is what `cargo nextest archive --workspace --all-targets` has built
# in this folder. The tests know the folder by its path, so it has the same one in
# the machine.
set -euo pipefail

if [ $# -lt 1 ]; then
    sed -n 's/^#   //p' "$0" >&2
    exit 2
fi
archive=$(realpath "$1")
image=${2:-}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
nextest=$(command -v cargo-nextest)
arch=$(dpkg --print-architecture)
memory=8192
# shellcheck source=packaging/trial/debian14.sh
. "$here/debian14.sh"
# One of the tests clones a repository.
gets git

inside mkdir -p "$root" /trial
(cd "$root" && git ls-files -z | tar -c --null --files-from -) | inside tar -x -C "$root"
inside "cat > /trial/archive.tar.zst" < "$archive"
inside "cat > /usr/bin/cargo-nextest && chmod 755 /usr/bin/cargo-nextest" < "$nextest"
inside chown -R anna:anna "$root"
# As somebody who is not root: some tests are about what a user may not do. On
# Debian 14 the group of a person may change the files that they make, and the
# home says so of its settings. The tests expect files as `sudo nano` makes them.
inside sudo --login --user anna sh -c "'umask 022 && cd $root && cargo-nextest nextest run \
    --archive-file /trial/archive.tar.zst --extract-to $root --extract-overwrite --workspace-remap $root'"
echo "=== The tests pass on Linux $linux."
