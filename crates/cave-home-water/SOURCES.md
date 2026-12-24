# Sources of `cave-home-water`

The part for `OpenSprinkler` is **implemented from the documentation of its API;
the source was not read** (ADR-002). The firmware and the app are GPL-3.0. Not
opened: their repositories, their issues and tests, any copy of them, and any
other program that talks to such a controller, integrations for Home Assistant
among them. No real controller was there to try it with.

## What a controller says, read on 2026-12-23

The support page
[API documents](https://openthings.freshdesk.com/support/solutions/articles/5000716363-os-api-documents)
says that the documentation has moved to the site below. That site is made from
files in the repository of the firmware. Only its pages about the API were read,
as pages, and no link from them into the source was followed.

| Page | What was taken from it |
|---|---|
| [Firmware 2.2.1(7)](https://opensprinkler.github.io/OpenSprinkler-Firmware/2.2.1/221_7_api/) | The commands and answers that are used: `/jc`, `/jo`, `/jn`, `/jp`, `/jl`, `/cm`, `/cv`, `/cp`, `/mp`, `/pq`; four masters and sensors; the turns of the meter in the log |
| [Firmware 2.2.1(6)](https://opensprinkler.github.io/OpenSprinkler-Firmware/2.2.1/221_6_api/) and [2.2.1(5)](https://opensprinkler.github.io/OpenSprinkler-Firmware/2.2.1/221_5_api/), read on 2026-12-24 | Stations that open others with them (`stn_bnd`, `bap`, `/je`); that a stop for a station that neither runs nor waits is answered with 17; programmes that go by a sensor (`usa`) |
| [Firmware 2.2.1(4)](https://opensprinkler.github.io/OpenSprinkler-Firmware/2.2.1/221_4_api/) | The same for an older one |
| [Firmware 2.2.0(1)](https://raysfiles.com/os_compiled_firmware/docs/2.2.0/OSAPI2.2.0(1).pdf) | What is new since 2.1.9: groups, the pause; that a time in the controller is the time on the wall there |
| [Firmware 2.2.1(1)](https://raysfiles.com/os_compiled_firmware/docs/2.2.1/OSAPI2.2.1_1.pdf) and [2.2.1(0)](https://raysfiles.com/os_compiled_firmware/docs/2.2.1/OSAPI2.2.1(0).pdf), read on 2026-12-24 | That a pause can be set to a time from 2.2.1(1) on |
| [Firmware 2.1.1](https://opensprinkler.com/wp-content/uploads/2014/12/os_fw211_api.pdf) | What was there before 2.1.9: no groups in `ps`, no sensors 1 and 2 |
| [User manual 2.2.1(3)](https://raysfiles.com/os_compiled_firmware/docs/2.2.1/OSUserManual221_3.pdf) | That the pulse rate has a unit for display only, and that litres are recommended |

## What the documentation leaves open

- There is no document for 2.1.9 itself. It is read as the one before and the one
  after agree; what only one of them has may be missing.
- What an answer with an error looks like in HTTP. Any answer with
  `"result":2`, and the status 401, is taken for a wrong password.
- Where the number of turns stands in a record of the meter in `/jl`. The page
  for 2.2.1(7) calls it the first of the numbers, and so the record is read as
  `[turns, "fl", seconds, time]`. If that is wrong for a version, the water used
  today is wrong there.
- That the times in `/jl`, `lrun` and `rdst` go by the same clock as `devt`.
- A mark for a programme that stays the same. There is none, so it is known by
  its name.

## How it looks in a home

Domains, classes, units and names of attributes are those of Home Assistant
(Apache-2.0) in the release that `parity.manifest.toml` names, as `cave-home-hub` has them: `valve`, `number`, `switch`,
`button`, `sensor`, `binary_sensor`. Home Assistant itself has no integration for
`OpenSprinkler`.

On 2026-12-24 the files of these six in 2026.12.3 were compared with those in
2026.5.2. They are cut up in another way, with constants, entities and services
in files of their own. The states, features, attributes and services of a valve
are the same, and so are the classes and units that a garden has. In both, a valve
says `is_closed`, which the ones of a garden did not until then. The state of a
button is when it was pressed last there, and `unknown` here. 2026.12.3 has
triggers and conditions of its own for valves; those are for the rules of the
home and nothing that an adapter brings.
