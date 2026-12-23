# cave-home

> A single-binary, sovereign, privacy-first OSS smart-home hub written in Rust.

**cave-home** unifies the OSS smart-home stack — Home Assistant,
Zigbee2MQTT, Mosquitto, Matter, Z-Wave JS, Frigate, Scrypted, ESPHome,
whisper.cpp, piper — into **one Rust binary** that you install once
and upgrade as one thing. Smart-home only: no NAS, no Plex, no Immich.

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
MQTT broker for the devices of a household, a home core that follows the
household's rules, and a small K3s-class control plane, which runs its
workloads in a simulated container runtime. Most of the other crates in this
workspace are libraries with tests of their own that the program does not
use yet.

Start with:

- [`docs/CHARTER.md`](docs/CHARTER.md) — what cave-home is and isn't.
- [`docs/adr/ADR-001-cave-home-scope.md`](docs/adr/ADR-001-cave-home-scope.md) — why, and what we considered.
- [`docs/adr/ADR-002-license-decision.md`](docs/adr/ADR-002-license-decision.md) — Apache-2.0 + clean-room mandate for GPL upstreams.
- [`docs/upstream/REFERENCES.md`](docs/upstream/REFERENCES.md) — the upstream stack and per-upstream port method.

### On a Raspberry Pi or a small PC

Download one file, install it with one command, and your home runs, now and
after every restart: [`docs/install.md`](docs/install.md) shows how, step by
step, for somebody who has never used Linux.

### Try it from a checkout

On Linux, with the stable Rust toolchain:

```sh
cargo run --bin cave-home -- run --data-dir "$HOME/cave-home-data"
```

This starts the home and keeps it running until you press Ctrl-C. It
opens two ports:

- **127.0.0.1:6443**, the home's own port, for programs on this computer
  such as `cargo run --bin cavehomectl -- get nodes`. It does not ask for
  a sign-in yet: whoever reaches it can change the home. Think of that
  before you open it to other computers with `--bind`.
- **0.0.0.0:1883**, the port for the devices, on every address of this
  computer: MQTT 3.1.1 and 5.0, not encrypted. Devices sign in with the
  name and the password in the file `device-sign-in.txt`, which the first
  start creates in the data folder. `--device-bind 127.0.0.1` keeps this
  port to this computer as well.

What it cannot do yet: there is no dashboard, and devices are not paired:
they only reach one another through the home. It follows the rules you write
for it, but no device takes part in them yet. Some commands are not ready
either, `status` and `backup` among them:
`cargo run --bin cave-home -- help` marks them.

### Write the first rule

What your home does by itself stands in the file `automations.yaml` in the
data folder. It is written as in Home Assistant:

```yaml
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
```

Whenever `switch.door` goes from off to on, the home toggles `light.porch`.
With `from: "off"` nothing happens when the switch only comes back after a
power cut. The names with a dot are how the home calls its devices. Once it
knows a device, you find its name as `entity_id` in `names-and-rooms.json`, in
the data folder as well.

The home reads the file when it starts. Look for mistakes first; the home can
keep running meanwhile:

```sh
cargo run --bin cave-home -- check-automations --data-dir "$HOME/cave-home-data"
```

- A mistake never stops the home. Its log says what to change, with the line
  and the rule, and until then the home follows the rules from when the file
  was last all right. It keeps them in `automations.last-good.yaml`.
- A rule can name a device that is still to come. The log says at every start
  what your home does not know yet, which is also where a slip in a name
  shows.
- When a rule cannot do its work later on, the log says that too.

Rules by the clock go by the time zone of the computer the home runs on.

Not everything Home Assistant can do is possible yet. There are no rules by
the sun, and an action is aimed at devices and not at a room, for example. The
home says what it cannot do instead of leaving it out. The parity manifest of
the reader has
[the whole list](crates/cave-home-automation/parity.manifest.toml), under
`[[unmapped]]`, with what each part needs.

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
   Z-Wave, automation engine, camera, voice, portal, CLI — compiles
   into one process. No supervisor, no sidecars.
2. **Privacy-first.** Zero cloud dependency in the critical path.
   No telemetry default-on. STT, TTS, object detection all local.
3. **Sovereign.** Setup, login, recovery work on a network with no
   internet access.
4. **Cave-family discipline.** Line-by-line upstream parity + TDD
   for permissive upstreams; **clean-room reimplementation** from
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
