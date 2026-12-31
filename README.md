# cave-home

> A single-binary, sovereign, privacy-first OSS smart-home hub written in Rust.

**cave-home** is to bring what the OSS smart-home stack does — Home Assistant,
Zigbee2MQTT, Mosquitto, Matter, Z-Wave JS, Frigate, Scrypted, ESPHome,
whisper.cpp, piper — into **one Rust binary** that you install once
and upgrade as one thing. It is not there yet:
[what works today](#what-works-today). Smart-home only: no NAS, no Plex, no
Immich.

It's the part of the "cave-" family that targets **homes that are
already automated** — Zigbee bulbs, Matter locks, IP cameras, ESP
devices — and wants them on a sovereign, OSS, cloud-free box.

> **Independence note.** cave-home is **not** related to or built on
> [Cave Runtime](https://github.com/cave-runtime). The two projects
> share only the `cave-` brand prefix; there is no shared code, no
> shared crates, no path/git dependency, and no shared release cadence.
> See Charter §5.1.

---

## Status

**Pre-alpha.** Charter is draft, ADR-001 is draft, ADR-002 (Apache-2.0)
is accepted. There is a first program, `cave-home`: one process with an
MQTT broker, a home core that knows the devices of a household and follows
its rules, support for [many kinds of devices](docs/devices/README.md), a page
for the phones of the family, and a small K3s-class control plane, which runs
its workloads in a simulated container runtime. It is tested with simulated
devices, some of them with what real ones have said; no real one has been
connected to it yet. Half of the crates in this
workspace are libraries with tests of their own that the program does not use
yet. The next part says which.

Start with:

- [`docs/CHARTER.md`](docs/CHARTER.md) — what cave-home is and isn't.
- [`docs/adr/ADR-001-cave-home-scope.md`](docs/adr/ADR-001-cave-home-scope.md) — why, and what we considered.
- [`docs/adr/ADR-002-license-decision.md`](docs/adr/ADR-002-license-decision.md) — Apache-2.0 + clean-room mandate for GPL upstreams.
- [`docs/upstream/REFERENCES.md`](docs/upstream/REFERENCES.md) — the upstream stack and per-upstream port method.

## What works today

As of 28 December 2026. **Nobody has connected a real device yet.** "Simulated"
is a device that our own tests imitate, made from public documentation or from
what a project under a permissive licence does. Where both were misread, a real
one behaves in another way. "What a real one has said" are recordings that others
have published; they stand in the tests with their source.

### In the program

`cave-home run` starts these. [What to write for each](docs/devices/README.md) is
on a page of its own.

| In your home | How it gets there | Tried with |
| ------------ | ----------------- | ---------- |
| Lamps, plugs, switches and blinds with Tasmota | they sign in at your home | simulated devices |
| Devices that introduce themselves over MQTT | they sign in at your home | simulated devices |
| Matter | `cave-home matter add`, and the code on the box | a lamp and a bridge made with matter.js; simulated locks with what two real ones have said |
| A Philips Hue bridge | `cave-home hue pair` | a simulated bridge, also with what a real one has said |
| Zigbee devices, with a stick | `zigbee:` | a simulated stick and devices, also with what five real locks have said |
| Devices with ESPHome | `esphome:` | simulated devices |
| KNX | `knx:` | a simulated interface, and ten messages of a real house |
| Busch-Jaeger free@home | `freeathome:` | a simulated system |
| Robot vacuums with Valetudo | `valetudo:`, or they sign in at your home | simulated robots |
| Door locks and Openers of Nuki | they sign in at your home, or `nuki:` | simulated ones, some with messages that owners of real ones have published |
| Light strips with WLED | `wled:` | simulated strips, also with what two real ones have said |
| UniFi: phones, guests, cameras, the doorbell, doors | `unifi:` | a simulated console |
| Awnings, blinds, gates and garage doors of Somfy | `somfy:` | a simulated box |
| A garage door with OpenGarage | `opengarage:` | a simulated controller |
| Heat pumps of Viessmann | `vicare:` | a simulated service and bus, also with what two real ones have said |
| Garden with OpenSprinkler | `opensprinkler:` | a simulated controller |
| The weather in the garden, from a station of Ecowitt | `ecowitt:` | simulated messages, three of them from the tests of `aioecowitt` |
| The air in the rooms, from monitors of AirGradient | `airgradient:` | simulated monitors; Home Assistant has read the same answers |
| Inverters, batteries and meters with SunSpec | `sunspec:` | simulated devices |
| Wallboxes, by way of a running evcc | `evcc:` | a simulated evcc |
| Microinverters, by way of an OpenDTU | `opendtu:` | a simulated OpenDTU |
| What the roofs will make, what the house takes | `solar_forecast:`, `energy:` | simulated answers and sensors |
| Calendars: one of your own, files, and those on the internet | `calendar:` | files and simulated servers |
| Lists: what to buy, what to do. Stocks and chores are not there yet | `todo:` | the running home |
| The sun, zones and people | `sun:`, `zone:`, `person:` | reports of our own; no phone |
| Rules, as in Home Assistant | `automations.yaml` | rules and simulated devices |
| Switches, timers, scenes and scripts of your own | `input_boolean:`, `timer:`, `scene:`, `script:` | the running home |
| The alarm of the house; rules connect its sensors and the siren | `alarm_control_panel:` | alarms that were played in Home Assistant too; no sensor and no siren |
| Several things as one | `group:` | simulated devices |
| What has happened | `recorder:` | the running home |
| Messages to phones | `notifications.yaml` | simulated servers; no phone |
| New devices at home | `cave-home found` | simulated announcements |
| Encrypted connections | nothing, or `http:` and `mqtt:` | programs on one computer; no phone and no device |
| The page for the family | port 8123 | no phone or tablet of a person |
| A copy of the home, and back from it | `cave-home backup` ([how](docs/backup.md)) | the running home |
| Programs in containers | the home's own port, with `kubectl` | `kubectl` itself; the containers are simulated, so **nothing in them runs** |

### Not in the program yet

These are libraries with tests of their own. `cave-home run` does not start them,
whatever you write into the settings.

| What for | Crate | Can it reach a device? |
| -------- | ----- | ---------------------- |
| Shelly | `cave-home-shelly` | yes; tried with simulated ones |
| Weather from MET Norway | `cave-home-weather` | yes; tried with a simulated server |
| UniFi: calls | `cave-home-unifi-talk` | no |
| Tesla Powerwall | `cave-home-tesla` | no |
| Z-Wave | `cave-home-zwave` | it speaks to a stick; tried with a simulated one |
| Doorbells | `cave-home-doorbell` | no |
| Cameras: zones and clips | `cave-home-camera` | no |
| Voice: what a sentence means | `cave-home-voice` | no |
| Voice assistant | `cave-home-jarvis` | no; it neither hears nor speaks |
| Music in several rooms | `cave-home-audio-mass` | no |
| … Mopidy | `cave-home-audio-mopidy` | no |
| … Snapcast | `cave-home-audio-snapcast` | no |
| Televisions | `cave-home-display` | no |
| Health | `cave-home-wellness` | no |
| Blocking advertisements | `cave-home-dns-adguard` | no |
| Names in the network | `cave-home-dns-unbound` | no |
| Being a Hue bridge for others | `cave-home-hue-bridge-emu` | no |
| Adding devices, in general | `cave-home-integrations` | nothing to reach |
| Several computers as one home | `cave-home-cluster` | no |
| … finding each other | `cave-home-node-discovery` | no |
| Containers | `cave-home-containerd-rs` | no |
| … their network | `cave-home-cni-flannel` | no program starts it |
| … their names | `cave-home-coredns-rs` | no program starts it |
| … ways to them | `cave-home-kube-proxy-rs` | no program starts it |
| … ways to them from outside | `cave-home-traefik-rs` | no program starts it |
| … an address for them | `cave-home-klipper-lb-rs` | nothing to reach |
| … where each one runs | `cave-home-scheduler-rs` | nothing to reach |
| … packages of them | `cave-home-helm-controller-rs` | no |
| An app | `cave-home-mobile` | no: [a mock-up](crates/cave-home-mobile/flutter_app/README.md) on invented data |
| Pools | `cave-home-pool` | empty |
| Beds | `cave-home-wearable` | empty |
| Comparing cave-home with other projects | `cave-home-tracker` | a tool for whoever works on it |
| The simulated Zigbee stick | `cave-home-zigbee-stick` | only for tests |
| The simulated Z-Wave stick | `cave-home-zwave-stick` | only for tests |

`crates/cave-home-binary/tests/what_works.rs` compares these two tables with the
program.

### From a fresh box to the first lamp

You need a computer with Linux that stays on, a phone, and a lamp, a plug or
a switch with [Tasmota](https://tasmota.github.io/docs/), all in the network
of your home. As soon as there is a release, it is one file and one command:
[`docs/install.md`](docs/install.md) shows them, for somebody who has never
used Linux. Until then you build the program once, on that computer.

cave-home is made for Linux 7.1 or newer with 64 bits, on Debian 14 or another
system that is as new, from the class of a Raspberry Pi 5 on
([ADR-043](docs/adr/ADR-043-package-systems-and-updates.md)). Debian 14 is not
released yet. On an older system it may work all the same, and nobody promises
it.

**1. Build it.** On a system with `apt`, such as Debian (the second and the
third line are for a computer without Rust). It is built and tested with the
newest stable Rust, and an older one is not tried:

```sh
sudo apt install build-essential curl git python3
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
git clone https://github.com/LordGnomish/cave-home.git
cd cave-home
cargo build --release --bin cave-home
```

**2. Install it.** This makes the package of cave-home and installs it. Your
home starts, now and whenever the computer starts:

```sh
sudo apt install "./$(packaging/build.sh --program target/release/cave-home)"
```

**3. Open its page.** The first line of these two shows where it is,
`http://192.0.2.7:8123` for example, and what a device needs. The second one
shows the name and the password for your family. Open the page on the phone
and sign in; the phone stays signed in.

```sh
sudo journalctl -u cave-home -o cat --no-pager
sudo cat /var/lib/cave-home/portal-sign-in.txt
```

If another program has one of the ports, the log says so: put the option for
another one into the file `/etc/default/cave-home`, which explains itself.

**4. Add the lamp.** It has a web page of its own. Enter this under
*Configuration*, *Configure MQTT*, and save. A few seconds later the lamp is on
the page of your home, with a button.

| Field | What to enter |
| ----- | ------------- |
| Host | the address of your computer, `192.0.2.7` for example |
| Port | `1883` |
| User | `home` |
| Password | the one that `sudo cat /var/lib/cave-home/device-sign-in.txt` shows |
| Topic | a word that no other device has, `porch` for example |

**If the lamp does not appear** within a minute, look at the last lines of the
log, with the first command of step 3:

- *A device … could not sign in*: the user or the password in the lamp is
  wrong. The dashes belong to the password, and it is not the one for your
  family. The log says this once an hour for each lamp, so the line can be from
  before you have corrected it: with `-o short` in the place of `-o cat` it has
  the time in front.
- No such line: the lamp has not found your home. Look at Host and Port, and
  at the *Console* on the page of the lamp, which says what it tries.
- It signs in and does not appear all the same: *Full Topic*, below *Topic*,
  has to be `%prefix%/%topic%/`, as it is in a new lamp.

**5. Give it a name and a room.** A tap on the lamp opens a page of its own.
Under *Name and room* it gets both, and a new room is made there as well. If the
lamp can be dimmed or has colours, that is on this page too. The name of a room
leads to everything in it, with one button for all lights. *Sign out*, for this
phone or for all of them, is at the end of the page of your home.

The page and the port for the devices are there **with and without
encryption**. Without it, which is how they start, anybody in your network can
read along, so keep the ports 8123 and 1883 inside the network of your home.
[A few steps on each phone](docs/devices/https.md) protect the page.
Everything your home knows is in `/var/lib/cave-home`: the two sign-ins (each
file says how you can choose a password yourself), the names of your devices
(`names-and-rooms.json`), your rules, and the key that your phones trust
(`certificates`).
[Save a copy of it](docs/backup.md) on a USB stick now and then, and before every
update: that is one command.

Names and rooms are changed on the page. The hub reads the file with them only when
it starts, so stop it first if you want to change something in there.

### Write the first rule

What your home does by itself stands in `automations.yaml` in the data folder,
`/var/lib/cave-home/automations.yaml`. It is written as in Home Assistant. In a
rule every device has a name that never changes, and this shows yours:

```sh
sudo cave-home devices
```

This opens the file. Ctrl-O and Enter save it, and Ctrl-X leaves it:

```sh
sudo nano /var/lib/cave-home/automations.yaml
```

```yaml
- alias: "The switch at the door turns the porch light on and off"
  triggers:
    - trigger: state
      entity_id: switch.door
      from: "off"
      to: "on"
  actions:
    - action: homeassistant.toggle
      target:
        entity_id: light.porch
```

Whenever `switch.door` goes from off to on, the home toggles `light.porch`.
With `from: "off"` nothing happens when the switch only comes back after a
power cut. A lamp that cannot be dimmed is a `switch` for your home, and
`homeassistant.toggle` is for both. Other actions are for one kind alone:
`light.turn_on` with a brightness for a `light`, `switch.turn_on` for a
`switch`.

A rule can be for a whole room: with `light.toggle` and `area_id: kitchen` in
the place of `entity_id: light.porch` it is for every light in the kitchen. The
address of the page of a room ends in its id: `/room/kitchen`.

The home reads the file when it starts. Look for mistakes first, the home can
keep running meanwhile:

```sh
sudo cave-home check-automations
sudo systemctl restart cave-home
```

- A mistake never stops the home. Its log says what to change, with the line
  and the rule, and until then the home follows the rules from when the file
  was last all right. It keeps them in `automations.last-good.yaml`.
- A rule can name a device that is still to come. The log says at every start
  what your home does not know yet, which is also where a slip in a name
  shows.
- When a rule cannot do its work later on, the log says that too.

Rules by the clock go by the time zone of the computer the home runs on, from
the moment on at which you change it there, and rules by the sun need to know
where the home is: the next part says how to write down both.

Not possible yet, for example: an action for a floor or a label. The home says
so instead of leaving something out.
[The whole list](crates/cave-home-automation/parity.manifest.toml) is under
`[[unmapped]]`, with what each part needs.

### Say what is in your home

Lamps with Tasmota, devices that introduce themselves, a Hue bridge, Matter
devices and the rules need nothing there. Everything else stands in
`configuration.yaml` in the data folder, as in Home Assistant, and all of it
can be left out:

```yaml
homeassistant:
  name: Our little house
  latitude: 48.21
  longitude: 16.37
  time_zone: Europe/Vienna

automation: !include automations.yaml

zone:
  - name: School
    latitude: 48.2203
    longitude: 16.3561
    radius: 120

person:
  - name: Ada
    followed: true
    device_trackers: device_tracker.ada_phone

knx:
  tunneling:
    host: 192.0.2.20
  cover:
    - name: Kitchen
      move_long_address: 2/0/1
      device_class: shutter

recorder:
  purge_keep_days: 10
```

The `name` is above every page of your home, also above the one for signing in,
so whoever opens that can read it. Nobody is followed who has not agreed to it,
so `followed` is for Ada to say. Ada's phone is seen by
[a UniFi console](docs/devices/unifi.md), or by a device that
[introduces itself](docs/devices/mqtt.md) and says who is there; without one of
them nobody is seen. `device_class` says what the kitchen has:
`shutter` and `blind` go down with *All blinds down*. Before anything else
closes, a `garage` or something that does not say what it is, the page asks. A
`garage`, a `gate`, a `door` and every lock ask before they open.
[Where to say it](docs/devices/README.md#what-opens-a-garage-a-gate-a-door)
for devices that are not on KNX is on the page about devices.
`recorder` has the home remember what happens, and never where somebody was.
`!include`, its four relatives for a whole folder and `!secret` work as in Home
Assistant.

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```

The first command says what to change, with the file and the line, and what
your home does not know yet. A mistake never stops the home: until it is
corrected, that part of the file is as it was before.

- **What else is at home**: `sudo cave-home found` says which new devices your home
  has noticed, and what to do with each ([more](docs/finding-devices.md)).
- **[A Hue bridge](docs/devices/hue.md)** needs no line there: `sudo cave-home
  hue pair`, and a press on its button when the command asks for it.
- **A Zigbee stick** is a line there, and `sudo cave-home zigbee join` lets a lamp
  join: [the page about it](docs/devices/zigbee.md) says how. Nobody has tried a
  real stick yet.
- **A heat pump of Viessmann** is two lines there, and once
  `sudo cave-home vicare sign-in`: [the page about it](docs/devices/heat-pump.md)
  says how. It goes over the internet, by way of the maker. Nobody has tried a
  real one yet.
- **Messages to the phones** of the family have a file of their own,
  [`notifications.yaml`](crates/cave-home-notify/src/lib.rs).
- **Everything else** that can be in your home has
  [a page](docs/devices/README.md) which says what to write.

### Try it from a checkout

This starts a home in a terminal, until you press Ctrl-C:

```sh
cargo run --bin cave-home -- run --data-dir "$HOME/cave-home-data"
```

It opens four ports, and `--portal-bind`, `--device-bind` and `--bind` say on
which address of the computer:

- **0.0.0.0:8123**, the page of the home, for whoever has the sign-in, with
  `http://` and with `https://`.
- **0.0.0.0:1883**, the port for the devices: MQTT 3.1.1 and 5.0, with a
  sign-in. [Which devices](docs/devices/README.md) the home knows there, and
  what to write for the others, is on a page of its own. Any other device can
  use it to reach its own kind.
- **0.0.0.0:8883**, the same port for devices that encrypt their connection.
- **127.0.0.1:6443**, the home's own port, for programs on this computer such
  as `kubectl --server=http://127.0.0.1:6443 get nodes`, a program of Kubernetes that
  you [install yourself](https://kubernetes.io/docs/tasks/tools/). `get pods -A`
  shows the pods of all namespaces, `get pods` only those in `default`. A web page
  gets no answer there. It does not ask for a sign-in yet: whoever reaches it can change the
  home. Think of that before you open it to other computers with `--bind`. It
  then answers a page that only asks to read something, too, because a browser
  does not say there that a page asks; but it does not let the page see the
  answer. It takes these names, each with the number of the port, and answers
  `403` to any other: the address that was reached, `127.0.0.1`, `localhost`,
  what stands after `--bind`, and the name of the computer, also with `.local`.
  So whoever forwards the port, or publishes it from a container, has to keep
  its number (`-p 6443:6443`), or say another one with `--port`, and ask for
  `localhost` or for one of the other names.

There are no pictures of cameras and no voice control yet, and some commands are not
ready, `status` and `node list` among them: `cargo run --bin cave-home -- help`
marks them.

---

## Why one more smart-home project?

The OSS smart-home stack today is a constellation: Home Assistant
(Python), Zigbee2MQTT (Node.js), node-zwave-js (TypeScript),
project-chip (C++), Mosquitto (C), Frigate (Python + ffmpeg), Scrypted
(TypeScript), ESPHome (Python + C++), Rhasspy / Assist (Python +
whisper.cpp + piper).

That stack works — until it doesn't. Six runtimes. Three package
managers. Two container supervisors. N add-on update paths. Backups
that cover one piece but not the others. A single "is everything
healthy?" answer that doesn't exist.

cave-home is the bet that **one process, one config, one upgrade,
one backup** is worth a full rewrite. Specifically:

1. **Single Rust binary.** Every stack — broker, Zigbee, Matter,
   Z-Wave, automation engine, camera, voice, portal, CLI — is to be
   one process. No supervisor, no sidecars. Broker, Zigbee, Matter,
   automation engine, portal and CLI are.
2. **Privacy-first.** Zero cloud dependency in the critical path.
   No telemetry default-on. STT, TTS, object detection all local.
3. **Sovereign.** Setup, login, recovery work on a network with no
   internet access.
4. **Cave-family discipline.** Line-by-line upstream parity + TDD
   for permissive upstreams is the rule, and each crate says in its
   `parity.manifest.toml` how far it is; **clean-room reimplementation** from
   public spec for GPL / EPL upstreams (Zigbee2MQTT, Tasmota,
   Mosquitto). No stubs.

---

## Target user

cave-home is built for three overlapping personas:

- **The technical smart-home owner** with Zigbee, Matter, Z-Wave,
  and ESPHome devices, tired of running six containers to make them
  cooperate.
- **The privacy-sensitive family** that wants cameras, voice, and
  presence data to stay on hardware they own.
- **The homelabber / maker** building ESPHome devices and custom
  integrations who wants a fast, scriptable substrate.

Out of scope: enterprises, datacenters, building-management systems.

---

## Pillars (planned)

| Pillar               | Replaces                                              |
| -------------------- | ----------------------------------------------------- |
| Automation engine    | Home Assistant core                                   |
| Zigbee               | Zigbee2MQTT / ZHA                                     |
| Matter               | project-chip / Matter Server                          |
| Z-Wave               | node-zwave-js                                         |
| MQTT broker          | Mosquitto / EMQX (embedded)                           |
| Camera / NVR         | Frigate                                               |
| HomeKit / Google / Alexa | Scrypted                                          |
| Voice                | Rhasspy / Assist (whisper.cpp + piper)                |
| ESPHome adapter      | ESPHome native API                                    |
| Tasmota adapter      | Tasmota MQTT command schema                           |
| Dashboards           | Lovelace (built-in Portal)                            |
| Location             | Owntracks                                             |
| Mobile companion     | Home Assistant Companion                              |

See [`ROADMAP.md`](ROADMAP.md) for the 12-month milestone plan.

---

## Licence

**Apache-2.0** — see [`LICENSE`](LICENSE) and
[`ADR-002`](docs/adr/ADR-002-license-decision.md).

GPL / EPL upstreams (Zigbee2MQTT, Tasmota, Mosquitto, parts of
ESPHome) are reimplemented under a **clean-room** rule from public
spec only, so copyleft does not bleed into the cave-home tree. See
[`CONTRIBUTING.md`](CONTRIBUTING.md) for the contributor protocol
and [`docs/upstream/REFERENCES.md`](docs/upstream/REFERENCES.md) for
the per-upstream port-method matrix.

---

## Contributing

cave-home is being scaffolded in the open. See
[`CONTRIBUTING.md`](CONTRIBUTING.md). The fastest way to help today
is to read the charter draft and open an issue with feedback.
