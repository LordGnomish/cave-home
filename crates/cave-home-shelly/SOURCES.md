# Sources of `cave-home-shelly`

What a device says and understands is from the public documentation of Shelly
and from `aioshelly`; how it looks in a home is from Home Assistant. Both
programs are Apache-2.0 and were read in the releases named here. Nothing was
taken over line by line but the tables that name their source. The messages in
the tests are our own: they share the names of the fields with the
documentation. Ten real devices are in `tests/recordings`, from the tests of Home
Assistant.

No other program that talks to these devices was opened, and no real device was
there to try it with.

## The messages, all pages read on 2026-12-23 and 24

| Page | What was taken from it |
|---|---|
| [`gen2/General/RPCProtocol`](https://shelly-api-docs.shelly.cloud/gen2/General/RPCProtocol) and [`RPCChannels`](https://shelly-api-docs.shelly.cloud/gen2/General/RPCChannels) | The frames with `id`, `src`, `dst`, `method`, `params`, `result` and `error`; the address `/rpc` for a WebSocket. |
| [`gen2/General/Authentication`](https://shelly-api-docs.shelly.cloud/gen2/General/Authentication) | The answer to a question for the password, over a WebSocket. With software 2.0: that it is good for an hour (`stale`), and that a device lets nobody in for a while (429). |
| [`gen2/General/Notifications`](https://shelly-api-docs.shelly.cloud/gen2/General/Notifications) | `NotifyStatus`, `NotifyFullStatus`, `NotifyEvent`; that a device tells only those who have named themselves as `src`. |
| [`gen2/ComponentsAndServices/Shelly`](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Shelly), [`Sys`](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Sys), [`Ws`](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Ws) | What a device is, its settings, its state and its components in pages; the revision of the settings; how long it sleeps; the address of a hub it calls. |
| `Switch`, `CB`, `Light`, `CCT`, `RGB`, `RGBW`, `RGBCCT`, `LedStrip`, `Camera`, `Cover`, `Input`, `EM`, `EMData`, `Temperature`, `DevicePower`, `Smoke` and the one for water in the [same place](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Switch) | The fields of each and its commands. |
| [`gen2/DynamicComponents`](https://shelly-api-docs.shelly.cloud/gen2/DynamicComponents/) and [`Virtual`](https://shelly-api-docs.shelly.cloud/gen2/DynamicComponents/Virtual/Boolean) | `Boolean`, `Number`, `Text`, `Enum`, `Button`, and how each wants to be shown; that they have the numbers from 200 on, and that the first free one is given again. |
| [`gen2/DynamicComponents/IR/IRCode`](https://shelly-api-docs.shelly.cloud/gen2/DynamicComponents/IR/IRCode) | The buttons of a remote control, and how one is pressed. |
| [`gen2/Addons/ShellySensorAddon`](https://shelly-api-docs.shelly.cloud/gen2/Addons/ShellySensorAddon) | The probes at an add-on have the numbers from 100 to 199. |
| [`gen2/Devices/Gen3/ShellyBluGwG3`](https://shelly-api-docs.shelly.cloud/gen2/Devices/Gen3/ShellyBluGwG3) | A gateway with the valves of radiators behind it. |
| [`gen1`](https://shelly-api-docs.shelly.cloud/gen1/) | `/shelly`, `/settings`, `/status`, `/relay`, `/light`, `/color`, `/white`, `/roller`, `/thermostats`; `CoIoT` version 2, with its [examples](https://shelly-api-docs.shelly.cloud/docs/coiot/v2/examples). |

The forms below these are standards: RFC 7617 for a password of the first
generation, RFC 7616 for the others, RFC 7252 for the messages of the first
generation, RFC 6455 for the WebSocket.

## `aioshelly` 14.9.0, 24 December 2026 (Apache-2.0)

- `const.py`: the models and their names (`src/models.rs`), and how long an
  answer may take.
- `block_device/{coap,device}.py`: the question by message, how a description
  becomes blocks, `cfgChanged`, the path of a thermostat (`thermostat/0`, where
  the documentation has another one).
- `rpc_device/{device,wsrpc,models}.py` and `common.py`: the order of the first
  questions, components in up to 128 pages, what a device tells when it calls,
  the effects of a light, and what a device with software 2.0 says when an answer
  for the password is out of date or one too many.

What has changed since 13.25.0, which this crate followed before, was read file by
file. Fans and sensors for somebody who is there (`fan`, `occupancy`) are only in
these two programs, and have no page by the maker yet.

## Home Assistant 2026.12.3, 19 December 2026 (Apache-2.0)

- `homeassistant/components/shelly/` — `sensor`, `binary_sensor`, `switch`,
  `light`, `cover`, `climate`, `fan`, `event`, `button`, `number`, `select`,
  `text`, `update`, `entity`, `utils`, `coordinator`, `const`, `strings.json`:
  which entities a device has, their unique ids, names, classes and units; the
  parts of a device with several outputs; 2.2 periods until a sensor that sleeps
  is gone; the event `shelly.click`; that a sensor is told where the hub is; that a
  valve goes when it is taken away from its gateway.

## How the two are compared

- **Asked.** `tests/tools/ask.py` runs Home Assistant with aioshelly, both in the
  releases above, and lets it talk to 53 devices of ours: 31 of the second
  generation and later, 22 of the first. `tests/home/asked.rs` compares every
  entity of this home with the answers, its state and all of its attributes, and
  what a device is told for 59 wishes. What Home Assistant shows and this home does
  not is listed by name in `tests/home/recorded.rs`, and is in
  `parity.manifest.toml`. Home Assistant 2026.12.3 itself asks for aioshelly 14.8.1;
  with that one the answers are the same.
- **Recorded.** `tests/home/recorded.rs` does the same for ten devices that
  somebody has, with what the tests of Home Assistant 2026.12.3 show of them.
- **Read.** Every description of an entity in 2026.5.2 and in 2026.12.3 was laid
  side by side by a program, 255 and 311 of them. What a household notices of the
  difference is here now or in the manifest.

## Where these differ, and what was done

- The counter in the answer for a password is eight digits in the documentation
  and a number in `aioshelly`. This crate sends the eight digits.
- Home Assistant hides some entities until somebody asks for them. The home has
  no such thing: voltage, current and the energy of each phase are shown, and
  what is only about the device itself is left out.
- Home Assistant gives several sensors of a kind the same name. Here they have
  their own name, or a number. A part of a device without a name of its own is
  `Output 1` there and `Hall Output 1` here.
- Two circuit breakers in one box are two parts of it here, as two relays are.
- A number that the app draws as a bar is a sensor here. There it is left out.
- The version of a device of the first generation is `1.14.0` here and
  `20230913-112003/v1.14.0-gcb84623` there.
- A blind of the first generation without a position is closed here as soon as it
  has stopped after closing. There it is so after the next question, up to a
  minute later.
- A sensor that has found the hub by itself leaves this home when its time is over,
  unless a person has named it. There it stays until somebody removes it.
