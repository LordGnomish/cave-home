# cave-home-freeathome

A Busch-Jaeger **free@home** system in the home. The hub is told the address of
the System Access Point, and the name and the password of its local API. Then
everything in the free@home app is in the home with its name and its room,
follows a press at the wall at once, and is switched by the services of the
home and by its automations (ADR-011, ADR-035).

```rust
let credentials = Credentials::new(name, password);
let config = FreeAtHomeConfig::new("192.0.2.10", credentials, data_dir);
let free_at_home = FreeAtHome::start(&config, &home)?;
// … a lamp is in `home.states()` a moment later
free_at_home.stop().await;
```

`cave-home run` starts it from the section `freeathome:` of `configuration.yaml`:
[what to write there](../../docs/devices/free-at-home.md).

[`cave-home-free-home`](../cave-home-free-home) knows what free@home means:
functions, datapoints, values, the plan of the house. This crate is the way to
it, and what becomes of it in [`cave-home-hub`](../cave-home-hub).

## Before the first start

- A System Access Point 2.0 with at least version 2.6.0.
- The local API switched on in the free@home app: *More → free@home Settings →
  Local API*. The same page shows the name to sign in with, which is not the
  one of the person. The password is that of the person.

## What becomes what

| In free@home | In the home |
|---|---|
| Switch actuator | `switch` |
| Dimmer, dimmer with warm and cold white | `light` with a brightness, and with its white in kelvin if the app knows how warm and cold it can be |
| Blind with slats, roller shutter, attic window, awning | `cover` with a position, and the first one with slats |
| Room temperature controller, thermostat on a radiator | `climate` |
| Movement detector | `binary_sensor` (motion), `sensor` (illuminance) if it measures one |
| Window and door contact | `binary_sensor` (window), `sensor` (closed, tilted, open) if it knows |
| Weather station | `sensor` for brightness, temperature, wind speed and force; `binary_sensor` for rain, frost, strong wind, bright light |
| Smoke and carbon monoxide detector | `binary_sensor` |
| Air quality sensor | `sensor` for carbon dioxide, humidity and an index for the air; `binary_sensor` when there is too much of something |
| Valve of a heating or a cooling | `valve` with a position; one that belongs to a thermostat is set by that again |
| Door opener | `lock`: unlocked for as long as it opens |
| Trigger | `button` |
| Wall switch, door bell | `event` with the type of the press |
| Scene | nothing, see below |

- **Rooms.** A room of the app is a room of the home. A name that is on two
  floors has its floor behind it: *Hall (Upstairs)*. What is only on a floor is
  in a room with the name of the floor. A thing that nobody has put anywhere is
  left out, as in Home Assistant; the log says how many there are.
- **Names and rooms follow the app** while the hub runs. The id of an entity
  stays, and so does what a person has chosen in the home until it changes in
  the app.
- **A device that is removed** in the app is removed from the home. One that is
  only missing in the answers is unavailable first and removed after an hour.
- **A device that does not answer** is unavailable.
- **A thing that a person removes** from the home stays away until the hub starts
  again. To keep it out for good, take it out of its room in the app.

## Services

They are those of the home: `light`, `switch`, `cover`, `climate`, `lock`,
`valve` and `button.press`. A thermostat goes on, off and to a temperature, and saves energy
with the preset `eco`. A door opener takes no code and has no latch to pull. The
state of a button is when it was pressed last from here.

A command changes the state when the access point says so, and not before. A
command that fails is the error of the call. For each thing one command is on
its way at a time, and only the newest one waits behind it. One that has no
answer after ten seconds has failed. Several stops of a blind within three
seconds are one, because to a blind that stands still a stop is one step of the
slats.

## The connection

- HTTPS and a WebSocket to the access point, and nowhere else.
- **Its certificate** is one the access point has made itself. It is remembered
  in `free-at-home.json` in the data folder when the name and the password have
  been taken for the first time. From then on anybody with another certificate
  gets neither, and the status is `OtherAccessPoint`. After the access point was
  replaced or reset, the new one is given in `FreeAtHomeConfig::certificate`, or
  the file is deleted.
- A connection that is lost is made again after 1, 2, 4 … 60 seconds, and
  everything is asked for again.
- `FreeAtHome::status()` says how things are, and `message(language)` what to
  do about it, in English, German and Turkish. `FreeAtHome::metrics()` has
  numbers in the text format of Prometheus; the program does not show them yet.

## What it does not do

- **Start a scene.** The documentation of the vendor says that the local API
  cannot: a scene is linked with a switch in the app, and the switch starts it.
- Colours, fans, media players, energy, forced positions, the LEDs of wall
  switches. The public documentation does not say what their values mean.
- Find the access point by itself; more than one access point in a home.
- Tell a press in the first minute after a start from what the access point only
  repeats, if it says the same as the last one.
- Hear a press while there is no connection.

It has not been tried with a real access point yet.

## Sources

- The documentation of the local API:
  <https://developer.eu.mybuildings.abb.com/fah_local>
- `local-abbfreeathome` and `local-abbfreeathome-hass` (both MIT,
  <https://github.com/kingsleyadam>), read for the numbers of functions and
  datapoints and for how a device looks in Home Assistant
- `freeathome-local-api-client` (MIT, <https://github.com/lion-and-bear>), read
  for the shape of the answers
- Home Assistant (Apache-2.0): `components/cover`, `climate`, `light`, `lock`,
  `event`, `button`, `valve`

Which releases these are is in [`parity.manifest.toml`](parity.manifest.toml).
Nothing is transcribed from them.
