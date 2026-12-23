#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The trial itself, inside the Debian that run.sh has started. The first
# argument names the function to run.
#
# What a person types comes from docs/install.md, word for word: `follow`
# runs the commands below a heading as the person `anna`.
set -euo pipefail
cd /trial

data=/var/lib/cave-home
settings=/etc/default/cave-home

# --- Small helpers -----------------------------------------------------------

step() { echo "--- $*"; }

fail() {
    echo "FAILED: $*" >&2
    journalctl --unit cave-home --lines 40 --no-pager >&2 || true
    exit 1
}

same() { [ "$1" = "$2" ] || fail "$3: '$1' is not '$2'"; }

# Repeats a command until it succeeds, for up to 30 seconds.
soon() {
    local _
    for _ in $(seq 150); do
        "$@" >/dev/null 2>&1 && return 0
        sleep 0.2
    done
    fail "not within 30 seconds: $*"
}

# The commands in the `sh` blocks below the heading $1 of the instructions.
commands() {
    awk -v heading="## $1" '
        /^```/ { if (inside) inside = 0; else if (here && $0 == "```sh") inside = 1; next }
        inside { print; next }
        /^## / { here = ($0 == heading) }
    ' install.md
}

# Runs them as anna, who answers every question with yes.
follow() {
    step "docs/install.md: $1"
    commands "$1" > /tmp/commands
    [ -s /tmp/commands ] || fail "no commands below '$1'"
    echo "$1" >> /trial/followed
    chmod 644 /tmp/commands
    # shellcheck disable=SC2024  # what they say is for this script, not for anna
    # `yes` ends with an error when nobody listens any more.
    { yes 2>/dev/null || true; } | sudo --login --user anna bash -e /tmp/commands > /tmp/said 2>&1 \
        || { cat /tmp/said >&2; fail "the commands below '$1'"; }
}

said() { grep --quiet --fixed-strings -- "$1" /tmp/said || { cat /tmp/said >&2; fail "nothing said '$1'"; }; }

answers() { [ "$(curl --silent --max-time 2 http://127.0.0.1:6443/healthz)" = ok ]; }

password() { sed -n 's/^password: *//p' "$data/device-sign-in.txt"; }

# A device signs in with the password $1. Succeeds if the home lets it in.
device_signs_in() { perl device.pl "$1"; }

main_process() { systemctl show --property MainPID --value cave-home; }

# What the home has said since the start of the trial.
log() { journalctl --unit cave-home --output cat --no-pager; }

count() { log | grep --count --fixed-strings -- "$1" || true; }

package_version() { dpkg-query --show --showformat '${Version}' cave-home; }

the_home_works() {
    soon answers
    soon device_signs_in "$(password)"
    if device_signs_in wrong-password; then fail "a device came in with a wrong password"; fi
}

# --- Up to the restart of the computer ---------------------------------------

before_the_restart() {
    soon systemctl is-system-running --wait
    local downloads=/home/anna/Downloads
    sudo --user anna mkdir "$downloads"
    # The newest file is not always the first or the last by its name.
    install -o anna -m 644 older.deb "$downloads/cave-home_0.10_$(dpkg --print-architecture).deb"

    follow "Install it"
    follow "See that it runs"
    said active
    the_home_works
    same "$(package_version)" "$(dpkg-deb --field older.deb Version)" "the installed version"

    step "The home belongs to a user of its own, and nobody else reads it"
    same "$(stat -c '%U:%G %a' "$data")" "cave-home:cave-home 700" "the data folder"
    same "$(stat -c '%U %a' "$data/device-sign-in.txt")" "cave-home 600" "the sign-in"
    same "$(stat -c %U "/proc/$(main_process)")" cave-home "the user of the program"

    follow "The password for your devices"
    said "$(password)"
    password > /trial/password

    step "The limits"
    bash limits.sh

    step "The program comes back when it is killed"
    local first
    first=$(main_process)
    kill -KILL "$first"
    soon answers
    [ "$(main_process)" != "$first" ] || fail "the program was not killed"
    same "$(password)" "$(cat /trial/password)" "the password after that"

    step "It starts however often it was started before"
    local _
    for _ in 1 2 3 4 5 6 7; do systemctl restart cave-home || fail "no start any more"; done
    soon answers

    step "A setting"
    sed -i 's/^CAVE_HOME_OPTIONS=.*/CAVE_HOME_OPTIONS="--port 7443 --bind localhost"/' "$settings"
    systemctl restart cave-home
    # By the name: localhost is 127.0.0.1 on one computer and ::1 on another.
    soon curl --silent --fail --max-time 2 http://localhost:7443/healthz
    sed -i 's/^CAVE_HOME_OPTIONS=.*/CAVE_HOME_OPTIONS="--log-level info"/' "$settings"
    follow "Your rules and settings"
    soon answers

    step "A stop is a stop in order"
    local stops
    stops=$(count "home stopped cleanly")
    systemctl stop cave-home
    same "$(count "home stopped cleanly")" $((stops + 1)) "the stops in order"
    same "$(systemctl show --property Result --value cave-home)" success "the end of the program"
    systemctl start cave-home
    soon answers

    step "A rule of the household"
    cat > "$data/automations.yaml" <<'RULE'
- alias: "The switch at the door turns the porch light on and off"
  triggers:
    - trigger: state
      entity_id: switch.door
      from: "off"
      to: "on"
  actions:
    - action: light.toggle
      target:
        entity_id: light.porch
RULE
    systemctl restart cave-home
    soon grep_log "follows 1 rule from"

    step "An update, with the file of the first version still in the folder"
    install -o anna -m 644 newer.deb "$downloads/cave-home_0.9_$(dpkg --print-architecture).deb"
    # The older version came with another unit.
    sed -i 's/^\[Service\]$/&\nEnvironment=OLDER_UNIT=yes/' /usr/lib/systemd/system/cave-home.service
    systemctl daemon-reload
    systemctl restart cave-home
    older_unit || fail "the trial did not change the unit"
    stops=$(count "home stopped cleanly")
    follow "Update it"
    if older_unit; then fail "the home runs with the unit of the older version"; fi
    same "$(package_version)" "$(dpkg-deb --field newer.deb Version)" "the version after the update"
    the_home_works
    same "$(count "home stopped cleanly")" $((stops + 1)) "the stops in order during the update"
    nothing_is_lost

    systemctl is-enabled --quiet cave-home || fail "the home does not start with the computer"
}

older_unit() { grep --quiet --null-data OLDER_UNIT=yes "/proc/$(main_process)/environ"; }

grep_log() { [ "$(count "$1")" -gt 0 ]; }

nothing_is_lost() {
    same "$(password)" "$(cat /trial/password)" "the password"
    grep --quiet light.porch "$data/automations.yaml" || fail "the rule is gone"
    grep --quiet '^CAVE_HOME_OPTIONS="--log-level info"' "$settings" || fail "the setting is gone"
}

# --- After the restart of the computer ---------------------------------------

after_the_restart() {
    step "The home is there again after a restart of the computer"
    the_home_works
    nothing_is_lost

    follow "Save your home"
    local copy=/home/anna/cave-home-backup.tar.gz
    same "$(stat -c '%U %a' "$copy")" "anna 600" "the saved copy"
    the_home_works

    step "The home changes after that, and is damaged"
    rm "$data/automations.yaml"
    echo "name: somebody" > "$data/device-sign-in.txt"
    touch "$data/came-later"
    follow "Bring it back"
    the_home_works
    nothing_is_lost
    [ ! -e "$data/came-later" ] || fail "the folder is not the saved one"

    step "On another computer the user of the home has another number"
    systemctl stop cave-home
    chown -R 4711:4711 "$data"
    systemctl start cave-home
    the_home_works
    same "$(stat -c %U "$data/device-sign-in.txt")" cave-home "the owner of the sign-in"

    step "A home that was switched off stays off during an update"
    systemctl disable --quiet --now cave-home
    dpkg --install newer.deb >/dev/null 2>&1 || fail "the update"
    if systemctl is-enabled --quiet cave-home; then fail "the update switched the start on"; fi
    if systemctl is-active --quiet cave-home; then fail "the update started the home"; fi
    systemctl enable --quiet --now cave-home
    soon answers

    follow "Remove it"
    if systemctl is-active --quiet cave-home; then fail "the home still runs"; fi
    [ ! -e /usr/bin/cave-home ] || fail "the program is still there"
    nothing_is_lost

    step "Installed again, the home is the same"
    apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1 || fail "the second installation"
    the_home_works
    nothing_is_lost
    systemctl is-enabled --quiet cave-home || fail "the home does not start with the computer"

    follow "Remove everything"
    local left
    left=$(find / -xdev \( -path /trial -o -path /proc -o -path /home -o -path '/var/log' \) -prune \
        -o -name '*cave-home*' -print)
    # The user stays, as with other packages: a file somewhere may be its own.
    same "$left" "" "what is left"

    step "Every command of the instructions was followed"
    local heading
    grep '^## ' install.md | sed 's/^## //' | while read -r heading; do
        [ -z "$(commands "$heading")" ] || grep --quiet --line-regexp --fixed-strings -- "$heading" followed \
            || fail "nobody followed '$heading'"
    done
}

"$@"
