# Sources of `cave-home-shelly`

What a device says and understands is from the public documentation of Shelly
and from `aioshelly`; how it looks in a home is from Home Assistant. Both
programs are Apache-2.0 and were read in the releases named here. Nothing was
taken over line by line but the tables that name their source. The messages in
the tests are our own: they share the names of the fields with the
documentation.

No other program that talks to these devices was opened, and no real device was
there to try it with.

## The messages, all pages read on 2026-12-23

| Page | What was taken from it |
|---|---|
| [`gen2/General/RPCProtocol`](https://shelly-api-docs.shelly.cloud/gen2/General/RPCProtocol) and [`RPCChannels`](https://shelly-api-docs.shelly.cloud/gen2/General/RPCChannels) | The frames with `id`, `src`, `dst`, `method`, `params`, `result` and `error`; the address `/rpc` for a WebSocket. |
| [`gen2/General/Authentication`](https://shelly-api-docs.shelly.cloud/gen2/General/Authentication) | The answer to a question for the password, over a WebSocket. |
| [`gen2/General/Notifications`](https://shelly-api-docs.shelly.cloud/gen2/General/Notifications) | `NotifyStatus`, `NotifyFullStatus`, `NotifyEvent`; that a device tells only those who have named themselves as `src`. |
| [`gen2/ComponentsAndServices/Shelly`](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Shelly), [`Sys`](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Sys), [`Ws`](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Ws) | What a device is, its settings, its state and its components in pages; the revision of the settings; how long it sleeps; the address of a hub it calls. |
| `Switch`, `Light`, `CCT`, `RGB`, `RGBW`, `Cover`, `Input`, `EM`, `EMData`, `Temperature`, `DevicePower`, `Smoke` and the one for water in the [same place](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Switch) | The fields of each and its commands. |
| [`gen2/DynamicComponents/Virtual`](https://shelly-api-docs.shelly.cloud/gen2/DynamicComponents/Virtual/Boolean) | `Boolean`, `Number`, `Text`, `Enum`, `Button`, and how each wants to be shown. |
| [`gen2/Devices/Gen3/ShellyBluGwG3`](https://shelly-api-docs.shelly.cloud/gen2/Devices/Gen3/ShellyBluGwG3) | A gateway with the valves of radiators behind it. |
| [`gen1`](https://shelly-api-docs.shelly.cloud/gen1/) | `/shelly`, `/settings`, `/status`, `/relay`, `/light`, `/color`, `/white`, `/roller`, `/thermostats`; `CoIoT` version 2, with its [examples](https://shelly-api-docs.shelly.cloud/docs/coiot/v2/examples). |

The forms below these are standards: RFC 7617 for a password of the first
generation, RFC 7616 for the others, RFC 7252 for the messages of the first
generation, RFC 6455 for the WebSocket.

## `aioshelly` 13.25.0 (Apache-2.0)

- `const.py`: the models, their names and which of them need which firmware
  (`src/models.rs`).
- `block_device/{coap,device}.py`: the question by message, how a description
  becomes blocks, `cfgChanged`, the path of a thermostat (`thermostat/0`, where
  the documentation has another one).
- `rpc_device/{device,wsrpc,models}.py` and `common.py`: the order of the first
  questions, components in pages, what a device tells when it calls.

## Home Assistant 2026.5.2 (Apache-2.0)

- `homeassistant/components/shelly/` — `sensor`, `binary_sensor`, `switch`,
  `light`, `cover`, `climate`, `event`, `number`, `select`, `text`, `update`,
  `entity`, `utils`, `coordinator`, `const`, `strings.json`: which entities a
  device has, their unique ids, names, classes and units; the parts of a device
  with several outputs; 2.2 periods until a sensor that sleeps is gone; the
  event `shelly.click`; that a sensor is told where the hub is.

## Where these differ, and what was done

- The counter in the answer for a password is eight digits in the documentation
  and a number in `aioshelly`. This crate sends the eight digits.
- Home Assistant hides some entities until somebody asks for them. The home has
  no such thing: voltage, current and the energy of each phase are shown, and
  what is only about the device itself is left out.
- Home Assistant gives several sensors of a kind the same name. Here they have
  their own name, or a number.
