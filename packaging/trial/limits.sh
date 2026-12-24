#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Proves the limits in the systemd unit, each line of them: a small program
# (reach.pl) runs in the place of cave-home and tries what the line forbids.
# With the unit as it is, it does not get there. With a copy of the unit that
# lacks the line, it does; so the test would notice if the line were gone.
set -euo pipefail
cd /trial

unit=/usr/lib/systemd/system/cave-home.service
probe=cave-home-limits.service

# What each line keeps the program from. The names are those in reach.pl.
declare -A limits=(
    [User]=be-root
    [UMask]=write-files-others-can-read
    [CapabilityBoundingSet]=hold-capabilities
    [NoNewPrivileges]=gain-privileges
    [ProtectSystem]=write-outside-its-folder
    [ProtectHome]=read-home-folders
    [PrivateTmp]=see-files-in-tmp
    [DeviceAllow]=open-devices
    [PrivateUsers]=see-other-users
    [PrivateIPC]=share-memory-with-others
    [ProtectProc]=see-other-programs
    [ProtectHostname]=share-the-host-name
    [ProtectControlGroups]=change-control-groups
    [ProtectKernelTunables]=change-kernel-settings
    [ProtectKernelModules]=read-kernel-modules
    [RestrictAddressFamilies]=ask-for-the-cable
    [RestrictNamespaces]=make-namespaces
    [RestrictRealtime]=take-the-processor
    [RestrictSUIDSGID]=make-suid-files
    [LockPersonality]=change-personality
    [MemoryDenyWriteExecute]=write-code-into-memory
    [SystemCallFilter]=watch-other-programs
)
# Lines that are there for the program, or say how and not what.
others=" Type EnvironmentFile Environment ExecStartPre ExecStart Restart RestartSec TimeoutStopSec StateDirectory StateDirectoryMode ReadWritePaths SystemCallErrorNumber SystemCallArchitectures SupplementaryGroups "

fail() { echo "FAILED: $*" >&2; exit 1; }

# Runs reach.pl in the unit in the file $1 and prints what it reached.
reached() {
    sed -e 's|^ExecStart=.*|ExecStart=/usr/bin/perl /trial/reach.pl|' \
        -e 's/^Type=.*/Type=oneshot/' -e '/^Restart/d' "$1" > "/run/systemd/system/$probe"
    # Without this the kernel refuses it to every normal user anyway.
    sed -i 's/^\[Service\]$/&\nLimitRTPRIO=1\nStandardOutput=truncate:\/trial\/reached/' "/run/systemd/system/$probe"
    systemctl daemon-reload
    systemctl start "$probe" || { journalctl --unit "$probe" --lines 20 --no-pager >&2; return 1; }
    sort /trial/reached
}

chmod 755 /trial
chmod 644 /trial/reach.pl
# Things that only the limits keep the program from, and a folder below the one for
# sticks, where it has to write.
mkdir -p /srv/open /media/open
chmod 1777 /srv/open /media/open
mkdir -p /usr/lib/modules/trial
chmod 755 /home/anna
echo here > /tmp/of-somebody-else
# A device that nobody has (60 is for trials), and a stick that is not plugged in:
# whoever may open them reads that they are not there.
[ -e /dev/trial ] || mknod -m 666 /dev/trial c 60 0
for stick in "ttyUSB9 188" "ttyACM9 166"; do
    read -r name number <<<"$stick"
    [ -e "/dev/$name" ] || mknod -m 660 "/dev/$name" c "$number" 9
    chgrp dialout "/dev/$name"
done
readlink /proc/self/ns/uts > /trial/uts
readlink /proc/self/ns/ipc > /trial/ipc

systemd-analyze verify "$unit" 2>&1 | grep cave-home && fail "systemd does not like the unit"

got=$(reached "$unit")
[ "$got" = "the probe is done" ] || fail "with all limits it got as far as: $got"

# shellcheck disable=SC2013  # a line is a word here
for line in $(sed -n '/^\[Service\]/,/^\[Install\]/s/^\([A-Za-z]*\)=.*/\1/p' "$unit" | sort -u); do
    [[ $others != *" $line "* ]] || continue
    [ -n "${limits[$line]:-}" ] || fail "no test for the line $line"
done
for line in "${!limits[@]}"; do
    grep --quiet "^$line=" "$unit" || fail "the unit has no line $line"
    sed "/^$line=/d" "$unit" > /tmp/without
    got=$(reached /tmp/without)
    if [ "$got" = "the probe is done" ] && [[ $line == NoNewPrivileges || $line == RestrictRealtime ]]; then
        # Two lines do not show everywhere what they do. What would the
        # program reach in a unit without any limits?
        grep -E '^(\[|User=|SupplementaryGroups=|StateDirectory=|Type=|ExecStart=)' "$unit" > /tmp/bare
        if grep --quiet --line-regexp "${limits[$line]}" <<<"$(reached /tmp/bare)"; then
            # Debian 12: its systemd sets NoNewPrivileges for the other lines.
            echo "    $line: cannot ${limits[$line]}, and other lines see to that as well"
        else
            # Kernels with CONFIG_RT_GROUP_SCHED.
            echo "    $line: NOT PROVED, this kernel refuses it to everybody"
        fi
        continue
    fi
    grep --quiet --line-regexp "${limits[$line]}" <<<"$got" \
        || fail "without $line it still cannot ${limits[$line]}: $got"
    echo "    $line: cannot ${limits[$line]}"
done

# Refused calls are answered with an error and do not end the program.
[ "$(systemctl show --property SystemCallErrorNumber --value cave-home)" != 0 ] \
    || fail "a refused call ends the program"
[ "$(systemctl show --property SystemCallArchitectures --value cave-home)" = native ] \
    || fail "calls of other processors are open"
rm "/run/systemd/system/$probe"
systemctl daemon-reload
