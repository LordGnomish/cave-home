#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Tries the package on the system it is made for: Debian 14 with its own Linux,
# in a virtual machine (ADR-043). The steps are those of steps.sh.
#
#   packaging/trial/machine.sh [--short] <older.deb> <newer.deb> [image]
#
# The short one installs the newer package, opens the page and stops the home:
# for a processor that this computer can only imitate.
#
# The image is that of Debian for virtual machines, for the processor of the
# packages. Without one the newest is downloaded; as long as Debian 14 is not
# released, there is a new one every day.
#
# Needs qemu, cloud-localds, ssh and curl; /dev/kvm makes it fast.
set -euo pipefail

is_short=''
if [ "${1:-}" = --short ]; then
    is_short=yes
    shift
fi
if [ $# -lt 2 ]; then
    sed -n 's/^#   //p' "$0" >&2
    exit 2
fi
older=$(realpath "$1")
newer=$(realpath "$2")
image=${3:-}
here=$(cd "$(dirname "$0")" && pwd)
arch=$(dpkg-deb --field "$newer" Architecture)
# shellcheck source=packaging/trial/debian14.sh
. "$here/debian14.sh"
gets curl iproute2 nano tcpdump nftables

mkdir "$folder/trial"
cp "$here"/* "$here/../../docs/install.md" "$here/../../docs/backup.md" "$folder/trial/"
cp "$older" "$folder/trial/older.deb"
cp "$newer" "$folder/trial/newer.deb"
tar -c -C "$folder" trial | inside tar -x --no-same-owner -C /

if [ -n "$is_short" ]; then
    inside bash /trial/steps.sh a_short_one
    echo "=== The package starts a home and stops it."
    exit
fi
inside bash /trial/steps.sh before_the_restart; exit
before=$(boot)
inside systemctl reboot || true
until_it_is_up "$before"
inside bash /trial/steps.sh after_the_restart
echo "=== The package does what it should."
