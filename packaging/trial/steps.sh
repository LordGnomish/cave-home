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

# --- A phone in the network of the home, and devices with Tasmota -------------

# The phone and the devices are in a network of their own, with one way out:
# the computer of the home. So they reach what others in a home reach.
the_network() {
    ip netns add home
    ip link add to-home type veth peer name eth0 netns home
    ip address add 198.51.100.1/24 dev to-home
    ip link set to-home up
    ip -n home address add 198.51.100.2/24 dev eth0
    ip -n home link set lo up
    ip -n home link set eth0 up
    ip -n home route add default via 198.51.100.1
}

phone() {
    ip netns exec home curl --silent --show-error --max-time 10 \
        --cookie /trial/cookies --cookie-jar /trial/cookies "$@"
}

# Where the log says that the page is.
page() { log | sed -n 's/.*the page of your home is at \(http:[^ ]*\).*/\1/p' | tail -n 1; }

the_page_has_an_address() { [[ $(page) =~ ^http://[0-9.]+:8123$ ]]; }

# What stands in a hidden field of a form: from the page in the standard input.
token() { grep -o 'name="token" value="[^"]*"' | head -n 1 | cut -d '"' -f 4; }

# Signs in on the page at $1 with the password $2, and prints the page after it.
sign_in() {
    local form
    form=$(phone --location "$1/" | token)
    [ -n "$form" ] || return 1
    phone --location --header "Origin: $1" --data-urlencode "token=$form" \
        --data-urlencode name=family --data-urlencode "password=$2" "$1/sign-in"
}

# What the page says about the device $1, which is on it once.
tile() {
    phone "$(page)/" | tr -d '\n' | sed 's/<div class="tile/\n&/g' | grep --fixed-strings ">$1</h3>" \
        | sed 's/.*<p class="status" dir="auto">\([^<]*\)<.*/\1/'
}
tile_says() { [ "$(tile "$1" | sort -u)" = "$2" ]; }

# Presses the button $2 of the device $1 on the page.
press() {
    local form
    form=$(phone "$(page)/" | token)
    phone --header "Origin: $(page)" --data "entity=$1&action=$2" --data-urlencode "token=$form" "$(page)/action"
}

plug_in() {
    local host=$1 topic=$2
    shift 2
    ip netns exec home setsid perl tasmota.pl "$host" "$(password)" "$topic" "$@" >/dev/null 2>&1 &
    echo $! > "/trial/$topic.pid"
}
is() { [ "$(cat "/trial/$1.is")" = "$2" ]; }

# The devices of the trial, with what the log says that they need.
the_devices() {
    local host
    host=$(log | sed -n 's/.* Tasmota: Host \([^,]*\), Port 1883, User home,.*/\1/p' | tail -n 1)
    [ -n "$host" ] || fail "the log does not say what a device needs"
    plug_in "$host" door Door 01
    plug_in "$host" porch Porch 02 dimmer
}

the_home_works() {
    soon answers
    soon device_signs_in "$(password)"
    if device_signs_in wrong-password; then fail "a device came in with a wrong password"; fi
}

# The phone is still signed in, and the devices come back by themselves.
the_family_is_at_home() {
    soon tile_fits Porch porch
    soon tile_fits Door door
}
# The page says about the device $1 what the device itself, $2, says.
tile_fits() {
    case $(cat "$2.is") in
        ON) tile_says "$1" On ;;
        OFF) tile_says "$1" Off ;;
        *) return 1 ;;
    esac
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

    follow "Open its page"
    local family where
    family=$(sed -n 's/^password: *//p' "$data/portal-sign-in.txt")
    said "$family"
    the_network
    where=$(page)
    the_page_has_an_address || fail "the page is at '$where'"
    said "$where"
    # Only the page of the home says where its news come from.
    sign_in "$where" wrong-password > /tmp/page
    if grep --quiet data-events= /tmp/page; then fail "a wrong password opens the page"; fi
    sign_in "$where" "$family" > /tmp/page
    grep --quiet data-events= /tmp/page || fail "the page of the home does not open"
    if phone --max-time 2 "http://198.51.100.1:6443/healthz" 2>/dev/null; then fail "the home's own port is open to others"; fi

    follow "Add the first lamp"
    said "$(password)"
    password > /trial/password
    the_devices
    the_family_is_at_home
    press light.porch turn_on
    soon is porch ON
    soon tile_says Porch On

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
    systemctl restart cave-home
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
    follow "Your rules and settings"
    said light.porch
    said switch.door
    soon grep_log "follows 1 rule from"
    the_family_is_at_home
    kill -USR1 "$(cat door.pid)"
    soon is door ON
    soon is porch OFF
    soon tile_says Porch Off

    step "A port that somebody else has"
    local port other
    for port in 1883 6443 8123; do
        systemctl stop cave-home
        perl -MIO::Socket::INET -e 'my $theirs = IO::Socket::INET->new(LocalPort => shift, Listen => 1, ReuseAddr => 1) or die; sleep' "$port" &
        other=$!
        sleep 0.5
        systemctl start cave-home
        soon grep_log "network port $port on"
        grep_log "network port $port on" && kill "$other"
        soon answers
    done
    the_family_is_at_home

    step "A data folder that cannot be written"
    systemctl stop cave-home
    mount --bind "$data" "$data"
    mount -o remount,bind,ro "$data"
    systemctl start cave-home || true
    sleep 5
    if answers; then fail "the home runs without its folder"; fi
    umount "$data"
    soon answers
    nothing_is_lost

    step "No network at the start"
    # It waits for one, but not for ever.
    [[ " $(systemctl show --property After --value cave-home) " == *" network-online.target "* ]] \
        || fail "the home does not wait for the network"
    local way
    way=$(ip route show default)
    ip route del default
    systemctl restart cave-home
    soon answers
    same "$(page)" "http://$(hostname):8123" "the page of a computer without an address"
    [ "$(ip netns exec home curl --silent --output /dev/null --write-out '%{http_code}' http://198.51.100.1:8123/sign-in)" = 200 ] \
        || fail "the page does not open"
    # The router comes later, and nobody starts the home again.
    local before
    before=$(main_process)
    # shellcheck disable=SC2086  # these are several words
    ip route add $way
    soon the_page_has_an_address
    same "$(main_process)" "$before" "the program"
    the_family_is_at_home

    step "Installed twice in a row"
    dpkg --install older.deb >/dev/null 2>&1 || fail "the second installation"
    the_home_works
    nothing_is_lost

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
    the_family_is_at_home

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
    the_network
    the_home_works
    nothing_is_lost
    the_devices
    the_family_is_at_home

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
    the_family_is_at_home

    step "On another computer the user of the home has another number"
    systemctl stop cave-home
    chown -R 4711:4711 "$data"
    systemctl start cave-home
    the_home_works
    same "$(stat -c %U "$data/device-sign-in.txt")" cave-home "the owner of the sign-in"

    step "Somebody has started it by hand, and its files belong to root"
    systemctl stop cave-home
    timeout --signal TERM 3 cave-home run >/dev/null || true
    chown root:root "$data"/*
    systemctl start cave-home
    the_home_works
    nothing_is_lost
    the_family_is_at_home

    step "Copied to a USB stick with cp, and back"
    systemctl stop cave-home
    mkdir /media/usb
    cp -R "$data" /media/usb/
    mv "$data" /root/before
    cp -R /media/usb/cave-home /var/lib/
    systemctl start cave-home
    the_home_works
    nothing_is_lost
    the_family_is_at_home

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
    left=$(find / -xdev \( -path /trial -o -path /proc -o -path /home -o -path /media -o -path /root -o -path '/var/log' \) -prune \
        -o -name '*cave-home*' -print)
    # The user stays, as with other packages: a file somewhere may be its own.
    same "$left" "" "what is left"

    step "Every command of the instructions was followed"
    local heading
    grep '^## ' install.md | sed 's/^## //' | while read -r heading; do
        [ -z "$(commands "$heading")" ] || grep --quiet --line-regexp --fixed-strings -- "$heading" followed \
            || fail "nobody followed '$heading'"
    done

    step "From a unit that was copied by hand, with a user of systemd's own"
    # On that computer there was no package before, and no user of it.
    userdel cave-home
    dpkg-deb --extract newer.deb by-hand
    install -m 755 by-hand/usr/bin/cave-home /usr/local/bin/
    install -m 644 by-hand.service /etc/systemd/system/cave-home.service
    systemctl daemon-reload
    systemctl enable --quiet --now cave-home
    soon answers
    [ -L "$data" ] || fail "the trial did not get the folder of such a unit"
    grep --quiet '^cave-home:' /etc/passwd && fail "the user is not one of systemd's own"
    password > /trial/password
    apt-get install --yes ./newer.deb </dev/null >/tmp/said 2>&1 || { cat /tmp/said; fail "the installation"; }
    # The old unit comes before that of the package, and the package says so.
    said "sudo mv /etc/systemd/system/cave-home.service"
    # apt ends its lines for a terminal.
    tr -d '\r' < /tmp/said | sed -n 's/^ *sudo //p' > /tmp/advice
    bash -e /tmp/advice || fail "the advice of the package"
    the_home_works
    same "$(password)" "$(cat /trial/password)" "the password"
    [ ! -L "$data" ] || fail "the folder is still a link"
    same "$(stat -c '%U %a' "$data")" "cave-home 700" "the data folder"
    same "$(stat -c %U "/proc/$(main_process)")" cave-home "the user of the program"
    [ "$(id --user cave-home)" -lt 1000 ] || fail "the user is not one of the system"
    systemctl restart cave-home
    the_home_works
}

"$@"
