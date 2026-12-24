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
folder=$(mktemp -d)
machine=''
trap 'end' EXIT

end() {
    [ -z "$machine" ] || kill "$machine" 2>/dev/null || true
    rm -rf -- "$folder"
}

fail() {
    echo "FAILED: $*" >&2
    tail -n 30 "$folder/console" >&2 || true
    exit 1
}

download() {
    local from=https://cloud.debian.org/images/cloud/forky/daily/latest
    local name=debian-14-genericcloud-$arch-daily.qcow2 sum
    # Both are of the same day, unless the day changes in between.
    sum=$(curl --fail --silent --show-error --location --retry 5 "$from/SHA512SUMS" | grep " $name\$" | cut -d ' ' -f 1)
    curl --fail --silent --show-error --location --retry 5 --output "$folder/image" "$from/$name"
    echo "$sum  $folder/image" | sha512sum --check --quiet || fail "the image is not the one of that sum"
    image=$folder/image
}

# On the machine, as root.
port=$((20000 + $$ % 10000))
inside() { ssh "${ssh[@]}" -p "$port" root@127.0.0.1 "$@"; }
ssh=(-i "$folder/key" -o StrictHostKeyChecking=no -o "UserKnownHostsFile=$folder/hosts" -o LogLevel=ERROR
    -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=8)

boot() { inside cat /proc/sys/kernel/random/boot_id 2>/dev/null || true; }

# Waits for up to ten minutes for a start that is not $1.
until_it_is_up() {
    local _ now
    for _ in $(seq 200); do
        kill -0 "$machine" 2>/dev/null || fail "the machine has gone"
        now=$(boot)
        [ -z "$now" ] || [ "$now" = "$1" ] || return 0
        sleep 3
    done
    fail "the machine does not answer"
}

[ -n "$image" ] || download
ssh-keygen -q -t ed25519 -N '' -f "$folder/key"
cat > "$folder/user-data" <<USER
#cloud-config
hostname: hub
disable_root: false
users:
  - name: root
    ssh_authorized_keys: ["$(cat "$folder/key.pub")"]
  - name: anna
    shell: /bin/bash
    sudo: "ALL=(ALL) NOPASSWD: ALL"
USER
cloud-localds "$folder/seed" "$folder/user-data"
qemu-img create -q -f qcow2 -F qcow2 -b "$(realpath "$image")" "$folder/disk" 12G

case $arch in
    amd64) qemu=(qemu-system-x86_64 -machine q35) ;;
    arm64) qemu=(qemu-system-aarch64 -machine virt -bios /usr/share/qemu-efi-aarch64/QEMU_EFI.fd) ;;
esac
if [ -w /dev/kvm ] && [ "$arch" = "$(dpkg --print-architecture)" ]; then
    qemu+=(-accel kvm -cpu host)
else
    echo "There is no /dev/kvm for this: it takes about ten times as long."
    qemu+=(-accel "tcg,thread=multi" -cpu max)
fi
"${qemu[@]}" -smp 4 -m 4096 -display none -serial "file:$folder/console" \
    -drive "file=$folder/disk,if=virtio" -drive "file=$folder/seed,if=virtio,format=raw" \
    -netdev "user,id=net,ipv6=off,hostfwd=tcp:127.0.0.1:$port-:22" \
    -device virtio-net-pci,netdev=net,romfile= &
machine=$!

until_it_is_up none
inside cloud-init status --wait >/dev/null || true
linux=$(inside uname -r)
echo "=== Debian $(inside cat /etc/debian_version), Linux $linux"
printf '7.1\n%s\n' "$linux" | sort --version-sort --check=quiet || fail "this Linux is older than 7.1"
inside "apt-get update -q && apt-get install -yq --no-install-recommends curl iproute2 nano" >"$folder/apt" 2>&1 \
    || { cat "$folder/apt" >&2; fail "what the trial needs"; }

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
inside bash /trial/steps.sh before_the_restart
before=$(boot)
inside systemctl reboot || true
until_it_is_up "$before"
inside bash /trial/steps.sh after_the_restart
echo "=== The package does what it should."
