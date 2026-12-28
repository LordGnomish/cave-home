#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Tries the package the way a household uses it: in a clean Debian with
# systemd it installs, updates, restarts, saves, removes and purges it. The
# Linux is that of this computer, and Debian 13 is older than what the package is
# made for: machine.sh is the trial that decides.
#
#   packaging/trial/run.sh <older.deb> <newer.deb> [debian image ...]
#
# Needs docker. The packages have to be for the processor of this computer.
set -euo pipefail

if [ $# -lt 2 ]; then
    sed -n 's/^#   //p' "$0" >&2
    exit 2
fi
older=$(realpath "$1")
newer=$(realpath "$2")
shift 2
[ $# -gt 0 ] || set -- debian:trixie-slim

here=$(cd "$(dirname "$0")" && pwd)
container=cave-home-trial-$$
trap 'docker rm --force --volumes "$container" >/dev/null 2>&1 || true
    docker network rm "$container" >/dev/null 2>&1 || true' EXIT
# It is alone in its network, so it has the same address after its restart.
docker network create "$container" >/dev/null

inside() {
    docker exec "$container" bash /trial/steps.sh "$@"
}

for debian in "$@"; do
    echo "=== $debian"
    image=cave-home-trial:$(echo "$debian" | tr -c 'a-z0-9\n' '-')
    # The network of this computer: where downloads go through a proxy on it,
    # a network of the container's own would not reach that.
    docker build --quiet --network host --build-arg "DEBIAN=$debian" --tag "$image" "$here" >/dev/null

    # systemd wants control groups of version 2. Where the computer still has
    # version 1, the container brings its own.
    # shellcheck disable=SC2016  # expanded in the container
    docker run --detach --name "$container" --network "$container" --privileged --cgroupns private \
        --tmpfs /run --tmpfs /tmp "$image" sh -c '
            if [ "$(stat -f -c %T /sys/fs/cgroup)" != cgroup2fs ]; then
                umount -R /sys/fs/cgroup
                mount -t cgroup2 cgroup2 /sys/fs/cgroup
            fi
            exec /sbin/init' >/dev/null

    docker exec "$container" mkdir /trial
    docker cp --quiet "$here/." "$container:/trial/"
    docker cp --quiet "$here/../../docs/install.md" "$container:/trial/install.md"
    docker cp --quiet "$here/../../docs/backup.md" "$container:/trial/backup.md"
    docker cp --quiet "$older" "$container:/trial/older.deb"
    docker cp --quiet "$newer" "$container:/trial/newer.deb"

    inside before_the_restart
    docker restart "$container" >/dev/null
    inside after_the_restart

    docker rm --force --volumes "$container" >/dev/null
done
echo "=== The package does what it should."
