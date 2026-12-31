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
    [ "$BASH_SUBSHELL" -gt 0 ] || journalctl --unit cave-home --lines 40 --no-pager >&2 || true
    if [ "$BASH_SUBSHELL" -eq 0 ]; then
        sleep 1
        {
            echo "=== addresses"; ip -d address; ip route; ip -n home -d address; ip -n home route; ip neigh; ip -n home neigh
            echo "=== sockets"; ss -tanp | head -30; ip netns exec home ss -tan
            echo "=== filters"; nft list ruleset | head -60
            echo "=== sysctl"; sysctl -a 2>/dev/null | grep -E "conf.(all|default|to-home|en[a-z0-9]*)\.(rp_filter|arp_ignore|arp_announce|forwarding|accept_local|arp_filter)|ip_forward"
            echo "=== services"; systemctl list-jobs --no-pager; journalctl --since "-2min" --no-pager -o short-precise | grep -v "cave-home\[" | tail -80
            echo "=== the same question once more, with the packets"
            tcpdump -i any -n -w /tmp/packets -U "arp or host 198.51.100.2" >/dev/null 2>&1 & sleep 1
            for one in 1 2 3; do ip netns exec home curl --silent --show-error --max-time 5 -o /dev/null -w "%{http_code} connect %{time_connect} total %{time_total}\n" "$(page)/"; done
            curl --silent --show-error --max-time 5 -o /dev/null -w "from the computer itself: %{http_code} total %{time_total}\n" "$(page)/"
            nstat -az 2>/dev/null | grep -E "ListenDrops|ListenOverflows|TcpExtTCPReqQFull|InAddrErrors|InNoRoutes|IPReversePath|TcpInErrs|InCsumErrors|TCPBacklogDrop|RetransSegs"
            tcpdump -n -r /tmp/packets 2>/dev/null | head -80
        } >&2
    fi
    exit 1
}
# A command that fails without it comes here too. Otherwise nobody would learn
# why, because the computer of the trial is gone afterwards.
set -E
trap 'fail "$BASH_COMMAND, in line $LINENO"' ERR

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

# The commands in the `sh` blocks below the heading $1 of the instructions, or
# of the page $2.
commands() {
    awk -v heading="## $1" '
        /^```/ { if (inside) inside = 0; else if (here && $0 == "```sh") inside = 1; next }
        inside { print; next }
        /^## / { here = ($0 == heading) }
    ' "${2:-install.md}"
}

# What anna types in an editor: a line at the top, Ctrl-O and Enter to save,
# and Ctrl-X to leave.
types() { sleep 1; printf '# Anna was here\r'; sleep 0.3; printf '\017\r'; sleep 0.3; printf '\030'; sleep 1; }

# Runs them as anna, who answers every question with $answer. An editor gets a
# terminal, and somebody who types; the first copy gets one too, because it shows
# the key only to a person. The stick is where a desktop puts one.
answer=y
follow() {
    step "docs/install.md: $1"
    { echo "export TERM=xterm"; declare -f types
      commands "$1" | sed 's|^sudo nano .*|types \| script -qec "&" /dev/null|
          s|/media/stick|/media/anna/stick|
          s|^sudo cave-home backup .*|script -qec "&" /dev/null < /dev/null|'; } > /tmp/commands
    [ -n "$(commands "$1")" ] || fail "no commands below '$1'"
    echo "$1" >> /trial/followed
    chmod 644 /tmp/commands
    # shellcheck disable=SC2024  # what they say is for this script, not for anna
    # `yes` ends with an error when nobody listens any more.
    { yes "$answer" 2>/dev/null || true; } | sudo --login --user anna bash -e /tmp/commands > /tmp/said 2>&1 \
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

the_page_is() { [ "$(page)" = "$1" ]; }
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
    phone "$(page)/" | tr -d '\n' | sed 's/<div class="tile/\n&/g' | grep --fixed-strings ">$1</a></h3>" \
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
porch_is_not() { [ "$(cat /trial/porch.is)" != "$1" ]; }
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

# --- A short one, where everything takes ten times as long -------------------

a_short_one() {
    soon systemctl is-system-running --wait
    sudo --user anna mkdir /home/anna/Downloads
    install -o anna -m 644 newer.deb "/home/anna/Downloads/cave-home_1_$(dpkg --print-architecture).deb"
    follow "Install it"
    follow "See that it runs"
    said active
    the_home_works
    follow "Open its page"
    local family
    family=$(sed -n 's/^password: *//p' "$data/portal-sign-in.txt")
    said "$family"
    the_network
    soon the_page_has_an_address
    sign_in "$(page)" "$family" > /tmp/page
    grep --quiet data-events= /tmp/page || fail "the page of the home does not open"
    step "A stop is a stop in order"
    systemctl stop cave-home
    same "$(count "home stopped cleanly")" 1 "the stops in order"
    same "$(systemctl show --property Result --value cave-home)" success "the end of the program"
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

    step "An older Linux is one line of the log, and a newer one is none"
    local old=1
    if printf '7.1\n%s\n' "$(uname -r)" | sort --version-sort --check=quiet; then old=0; fi
    same "$(count "this computer has Linux")" "$old" "the lines about Linux $(uname -r)"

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

    follow "Protect the page"
    said "$where/certificate"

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

    step "A command of root reaches the home that runs"
    # There is no stick here, and only the home itself can say so.
    # shellcheck disable=SC2329  # `soon` runs it
    asked() { grep --quiet "runs without this part" <<<"$(cave-home zigbee devices 2>&1 || true)"; }
    soon asked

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
    for file in "$data"/{automations,configuration,secrets}.yaml "$settings"; do
        grep --quiet '^# Anna was here' "$file" || fail "nobody could write into $file"
    done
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
    local way cable own
    way=$(ip route show default | sed 's/ src [^ ]*//')
    cable=${way#* dev }
    cable=${cable%% *}
    own=$(ip -4 -oneline address show dev "$cable" | awk '{ print $4; exit }')
    # The way to the router goes with it.
    ip address del "$own" dev "$cable"
    systemctl restart cave-home
    soon answers
    # It says so after it answers.
    soon the_page_is "http://$(hostname):8123"
    [ "$(ip netns exec home curl --silent --output /dev/null --write-out '%{http_code}' http://198.51.100.1:8123/sign-in)" = 200 ] \
        || fail "the page does not open"
    # The router comes later, and nobody starts the home again.
    local before
    before=$(main_process)
    ip address add "$own" brd + dev "$cable"
    # shellcheck disable=SC2086  # these are several words
    ip route add $way
    soon the_page_has_an_address
    same "$(main_process)" "$before" "the program"
    the_family_is_at_home

    step "Another address, with the old one still there and without it"
    local old new=203.0.113.77 gone
    old=$(page | sed 's|http://||; s|:8123||')
    gone=$(count "this computer has another address")
    ip address add "$new/24" dev "$cable"
    # shellcheck disable=SC2086  # these are several words
    ip route replace $way src "$new"
    soon grep_log "your devices can connect to $new:1883"
    soon grep_log "the page of your home is at http://$new:8123"
    same "$(count "this computer has another address")" "$gone" "the lines about an address that is gone"
    the_home_works
    ip address del "$new/24" dev "$cable"
    # shellcheck disable=SC2086
    ip route replace $way
    soon grep_log "$old instead of $new"
    soon grep_log "it is no longer at http://$new:8123"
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

# Writes $1 into the settings and starts the home with them.
options() {
    sed -i "s/^CAVE_HOME_OPTIONS=.*/CAVE_HOME_OPTIONS=\"$1\"/" "$settings"
    systemctl restart cave-home || true
}

purge() {
    apt-get purge --yes cave-home </dev/null >/tmp/said 2>&1 || { cat /tmp/said; fail "the purge"; }
    same "$(dpkg-query --show --showformat '${Status}' cave-home 2>/dev/null || true)" "" "the package"
    same "$(find /etc -name '*cave-home*')" "" "what is left in /etc"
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

    mkdir -p /media/anna/stick
    mount -t tmpfs -o size=64m tmpfs /media/anna/stick
    chown -R anna:anna /media/anna
    follow "Save your home"
    said /media/anna/stick
    local key
    key=$(tr -d '\r' < /tmp/said | sed -n '/^Write this key down/,/^No copy/s/^    //p')
    [ -n "$key" ] || { cat /tmp/said; fail "nobody was shown a key"; }
    the_home_works
    cave-home backup > /tmp/said || fail "the next copy"
    said "There is a new copy of your home, and it is whole"

    step "The home changes after that, and is damaged"
    rm "$data/automations.yaml"
    echo "name: somebody" > "$data/device-sign-in.txt"
    touch "$data/came-later"
    answer=$key
    follow "Bring it back"
    answer=y
    the_home_works
    nothing_is_lost
    [ ! -e "$data/came-later" ] || fail "the folder is not the saved one"
    the_family_is_at_home
    local before
    before=$(tr -d '\r' < /tmp/said | sed -n 's/^The home that was there before is in \([^ ]*\)\. .*/\1/p')
    said "    sudo rm -r $before"
    [ -e "$before/came-later" ] || { cat /tmp/said; fail "the home from before is not in '$before'"; }

    step "docs/backup.md: A copy from before these"
    systemctl stop cave-home
    (umask 077; tar -cz -C /var/lib -f /home/anna/cave-home-backup.tar.gz cave-home)
    chown anna:anna /home/anna/cave-home-backup.tar.gz
    rm "$data/automations.yaml"
    touch "$data/came-later"
    [ -n "$(commands "A copy from before these" backup.md)" ] || fail "no commands for it"
    commands "A copy from before these" backup.md > /tmp/commands
    sudo --login --user anna bash -e /tmp/commands || fail "the commands for an archive"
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
    # Such a stick keeps no permissions.
    chmod -R 755 /media/usb/cave-home
    cp -R -p /media/usb/cave-home /var/lib/
    systemctl start cave-home
    the_home_works
    nothing_is_lost
    the_family_is_at_home

    step "A disk of the family in the folder, and a file that nobody can change"
    mkdir "$data/disk"
    mount -t tmpfs tmpfs "$data/disk"
    install -o anna -m 640 /dev/null "$data/disk/holiday.jpg"
    echo "from somewhere else" > /root/stuck
    touch "$data/stuck"
    mount --bind /root/stuck "$data/stuck"
    mount -o remount,bind,ro "$data/stuck"
    systemctl restart cave-home
    the_home_works
    same "$(stat -c '%U %a' "$data/disk/holiday.jpg")" "anna 640" "a picture on the other disk"
    umount "$data/stuck" "$data/disk"

    step "Settings with a slip"
    cp "$settings" /root/settings
    # In a container of docker every port is for everybody.
    echo 1024 > /proc/sys/net/ipv4/ip_unprivileged_port_start
    options '--portal-port 80'
    soon grep_log "from 1024 to 65535"
    if cave-home check-config > /tmp/said 2>&1; then fail "the settings look good"; fi
    said "from 1024 to 65535"
    options '--name Zuhause-Müller'
    soon grep_log "the letters a to z"
    options '--portal-prot 8124'
    if cave-home check-config > /tmp/said 2>&1; then fail "the settings look good"; fi
    said "$settings"
    said --portal-prot
    options '--portal-port 8124'
    cave-home check-config > /tmp/said 2>&1 || { cat /tmp/said; fail "the settings do not look good"; }
    cave-home config show > /tmp/said
    said "0.0.0.0:8124"
    cp /root/settings "$settings"
    systemctl restart cave-home
    the_home_works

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

    step "Installed again, by somebody whose folder has another name, the home is the same"
    grep --quiet "has another name" install.md || fail "nobody says what to do then"
    mv /home/anna/Downloads /home/anna/İndirilenler
    commands "Install it" | sed 's/Downloads/İndirilenler/' > /tmp/commands
    { yes 2>/dev/null || true; } | sudo --login --user anna bash -e /tmp/commands >/dev/null 2>&1 \
        || fail "the second installation"
    the_home_works
    nothing_is_lost
    systemctl is-enabled --quiet cave-home || fail "the home does not start with the computer"

    step "Without the internet it is installed, follows its rules, and comes back from a copy"
    # The way out leads to a router that nobody has.
    local router cable own
    router=$(ip route show default)
    cable=${router#* dev }
    cable=${cable%% *}
    own=$(ip -4 -oneline address show dev "$cable" | awk '{ print $4; exit }')
    systemctl stop cave-home
    apt-get remove --yes cave-home >/dev/null 2>&1
    # shellcheck disable=SC2086  # these are several words
    ip route del $router
    ip route add default via "${own%.*}.254" dev "$cable"
    if curl --silent --max-time 5 --output /dev/null https://www.debian.org/; then fail "there is a way out"; fi
    local file
    file=cave-home_0.9_$(dpkg --print-architecture).deb
    install -o anna -m 644 newer.deb "/media/anna/stick/$file"
    (cd /media/anna/stick && sha256sum "$file" > SHA256SUMS)
    follow "Without the internet"
    said "$file: OK"
    the_home_works
    nothing_is_lost
    the_family_is_at_home
    local porch
    porch=$(cat porch.is)
    if is door ON; then kill -USR1 "$(cat door.pid)"; soon is door OFF; soon tile_says Door Off; fi
    kill -USR1 "$(cat door.pid)"
    soon is door ON
    soon porch_is_not "$porch"
    cave-home backup > /tmp/said || fail "a copy without the internet"
    rm "$data/automations.yaml"
    answer=$key
    follow "Bring it back"
    answer=y
    the_home_works
    nothing_is_lost
    the_family_is_at_home
    ip route del default
    # shellcheck disable=SC2086  # these are several words
    ip route add $router

    # A second home from the same day, what is left when the power fails while a
    # copy is brought back, and two folders that somebody has named themselves.
    mkdir "$before-7" /var/lib/.cave-home.restoring /var/lib/cave-home.before-the-holidays "$before-7-old-lamps"
    touch "$before-7/device-sign-in.txt"
    follow "Remove everything"
    [ -n "$(ls /media/anna/stick)" ] || fail "the copies are gone"
    rmdir /var/lib/cave-home.before-the-holidays "$before-7-old-lamps" || fail "a folder of the household is gone"
    local left
    left=$(find / -xdev \( -path /trial -o -path /proc -o -path /home -o -path /media -o -path /root -o -path '/var/log' \) -prune \
        -o -name '*cave-home*' -print)
    # The user stays, as with other packages: a file somewhere may be its own.
    same "$left" "" "what is left"

    step "Another disk in the folder outlives everything, and the package goes"
    apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1 || fail "the installation"
    soon answers
    mkdir "$data/disk"
    mount -t tmpfs tmpfs "$data/disk"
    echo kept > "$data/disk/copy"
    purge
    same "$(cat "$data/disk/copy")" kept "the file on the other disk"
    same "$(ls -A "$data")" disk "what is left of the home"
    said "Something is still in $data"
    said "$data/disk"
    umount "$data/disk"
    rmdir "$data/disk"
    # The home itself is on another disk.
    mount -t tmpfs tmpfs "$data"
    apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1 || fail "the installation"
    soon answers
    purge
    same "$(ls -A "$data")" "" "the home on a disk of its own"
    umount "$data"
    rmdir "$data"

    step "The folder is a link: what it leads to stays, and is named"
    apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1 || fail "the installation"
    soon answers
    systemctl stop cave-home
    mv "$data" /var/lib/elsewhere
    ln -s elsewhere "$data"
    purge
    said "Your home is still in /var/lib/elsewhere"
    [ -e /var/lib/elsewhere/device-sign-in.txt ] || fail "the folder that it led to is gone"
    [ ! -L "$data" ] || fail "the link is still there"
    rm -r /var/lib/elsewhere

    step "No room for the settings at the first installation"
    mkdir /root/etc-default
    cp -a /etc/default/. /root/etc-default/
    mount -t tmpfs -o size=64k tmpfs /etc/default
    dd if=/dev/zero of=/etc/default/full bs=1k count=64 status=none 2>/dev/null || true
    if apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1; then fail "it did not notice"; fi
    rm /etc/default/full
    dpkg --configure --pending >/dev/null 2>&1 || fail "it does not go on when there is room"
    cmp --quiet "$settings" /usr/share/cave-home/settings || fail "the settings are not there"
    same "$(stat -c %a "$settings")" 644 "the settings"
    soon answers
    purge
    umount /etc/default

    step "Masked before the installation"
    systemctl mask --quiet cave-home
    apt-get install --yes ./newer.deb </dev/null >/tmp/said 2>&1 || { cat /tmp/said; fail "the installation"; }
    said "sudo systemctl unmask cave-home"
    if systemctl is-active --quiet cave-home; then fail "a masked home runs"; fi
    tr -d '\r' < /tmp/said | sed -n 's/^ *sudo //p' > /tmp/advice
    bash -e /tmp/advice >/dev/null 2>&1 || fail "the advice of the package"
    soon answers
    purge

    step "With a unit that starts the program of the package a purge deletes the home"
    apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1 || fail "the installation"
    soon answers
    cp /usr/lib/systemd/system/cave-home.service /etc/systemd/system/
    systemctl daemon-reload
    apt-get purge --yes cave-home </dev/null >/tmp/said 2>&1 || { cat /tmp/said; fail "the purge"; }
    if answers; then fail "the home still runs"; fi
    [ ! -e "$data" ] || fail "the home is still there"
    rm /etc/systemd/system/cave-home.service
    systemctl daemon-reload

    step "The start with the computer cannot be set up"
    mount --bind /etc/systemd/system /etc/systemd/system
    mount -o remount,bind,ro /etc/systemd/system
    if apt-get install --yes ./newer.deb </dev/null >/dev/null 2>&1; then fail "nobody hears of it"; fi
    umount /etc/systemd/system
    dpkg --configure --pending >/dev/null 2>&1 || fail "it does not go on when that is possible"
    soon answers
    systemctl is-enabled --quiet cave-home || fail "the home does not start with the computer"
    purge

    follow "On a small PC"
    same "$(systemctl is-enabled suspend.target 2>&1 || true)" masked "going to sleep"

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
    step "A purge while that unit still runs the home deletes nothing"
    apt-get purge --yes cave-home </dev/null >/tmp/said 2>&1 || { cat /tmp/said; fail "the purge"; }
    said "Nothing of your home was deleted"
    the_home_works
    same "$(password)" "$(cat /trial/password)" "the password"
    systemctl is-enabled --quiet cave-home || fail "the home does not start with the computer"
    systemctl restart cave-home
    the_home_works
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
