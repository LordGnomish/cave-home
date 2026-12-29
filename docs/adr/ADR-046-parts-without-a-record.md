# ADR-046 — Parts of a home that no record names

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification, for the
parts under "Decision".

**Proposed** — 2026-12-24, for the parts under "For the founder to decide":
what asks a service on the internet, what leans on a second program, and the
fifth crate for UniFi.

Created: 2026-12-24
Amends: ADR-011, by a second crate for free@home
Superseded by: —

## Context

"Anything not on the §3 (including §3.1 + §3.2) list is out by default. New
pillars require an ADR." (Charter §4). 24 of the 86 crates on main
(`0d40697f6`) are named neither in the Charter nor in a record. Sixteen of them
serve what §3 names in another word or hold the program together: `backup`,
`camera`, `configuration`, `devices`, `energy`, `files`, `finder`, `groups`,
`helpers`, `integrations`, `mqtt-discovery`, `portal-server`, `presence`,
`sign-in`, `tracker`, `zigbee-stick`. `matter` is a pillar of §3 without a
record. What is left is Shelly, three parts for solar power, the weather,
Tesla, and an assistant with a language model. Other parts have a record that
says nothing about the way they were built in the end.

## Decision

1. **These parts belong to the home.** They speak with devices in the house, or
   read what somebody has written down there. None of them needs an account
   with anybody.

| Part | What it is for in a home | What leaves the home | Upstream and licence | How it was built | In `cave-home run` |
|---|---|---|---|---|---|
| Shelly (#86, #101, #116, #137) | relays behind the switch at the wall, dimmers, plugs, blinds, meters, sensors | nothing | Home Assistant 2026.12.3 and `aioshelly` 14.9.0, Apache-2.0; the documentation of the maker | behaviour, compared with the answers of its own code | not yet |
| Devices that introduce themselves over MQTT (#63) | what signs in at the broker is there, with name and room | nothing | Home Assistant 2026.5.2, Apache-2.0 | behaviour, compared with the answers of its own code | yes (#110) |
| Matter (#78, #99, #136) | a device of any maker with the code from its box | nothing | `connectedhomeip` 1.6, `matter.js` 0.18.2, Home Assistant, all Apache-2.0 | behaviour, a structure of our own; the vectors that the first one has published | yes (#119) |
| Robot vacuums (ADR-017; #98, #115, #134) | clean the kitchen when nobody is there | nothing | Valetudo 2026.12.0, Home Assistant, Apache-2.0 | behaviour | yes |
| The garden (ADR-013; #124) | OpenSprinkler waters unless it rains | nothing | the documentation of its interface; the firmware was not opened | from the documentation | yes |
| The air in the rooms (ADR-019) | says when it is time to open a window | nothing | the integration `airgradient` of Home Assistant 2026.12.3, Apache-2.0; `airgradient` 0.11.0, MIT | behaviour, compared with their answers | yes |
| Awnings, blinds, gates and the garage door (ADR-015; #125) | bring the awning in when the wind rises | nothing: the home speaks with the box of Somfy and with OpenGarage in the house | the integrations `overkiz` and `opengarage` of Home Assistant 2026.5.2, Apache-2.0; `pyoverkiz` 1.20.3, MIT; the documentation of OpenGarage, whose firmware was not opened | behaviour | yes |
| Calendars (#105, #144) | the days of the bins, the birthdays, in rules | it asks the addresses that the household has written down | RFC 5545; Home Assistant and `ical` 13.2.2, Apache-2.0 | from the standard; behaviour | yes |
| What the roofs will make (#79) | run the washing machine at noon | nothing: it is worked out from the place, the roofs and the sun | published formulas | from the formulas | yes |
| Inverters and meters: SunSpec, OpenDTU (#79) | what the roof gives now | nothing | the models of the SunSpec Alliance; the documentation of OpenDTU, whose source was not opened | from specification and documentation | yes |
| The energy of the house (#79) | what the house takes, and what is left for the car | nothing | the rule of Home Assistant for counters, Apache-2.0 | ours | yes |

2. **Shelly is the one part of this table that no word of §3 covers.** It is
   taken in because it is local, needs no account, and Home Assistant has it.
   If the founder says no, 9,783 lines go that no program uses yet.
3. **An address that the household writes down itself is its own choice**: a
   calendar, a mail server, another ntfy server. The home asks nobody else.
4. **A forecast of what the roofs make asks nobody.** ROADMAP.md planned a
   client for two services on the internet. A clear sky and the position of the
   sun are enough to say when the best hours are.
5. **free@home has two crates**: `cave-home-free-home` knows what the functions
   and datapoints mean, `cave-home-freeathome` is the way to the access point
   and the entities. ADR-011 names one. Both stay, because the first one works
   without a network, and the second one uses it.
6. **Energy is a crate of its own** and no module of `cave-home-automation`
   (Charter §3): it is built on the running home, as every adapter is.

## For the founder to decide

Nothing here is started by `cave-home run` today, except the way to evcc.

| Part | What goes where | Upstream and licence | What there is | Recommendation |
|---|---|---|---|---|
| **Weather**: a forecast of MET Norway (#118, #143) | the place, rounded to about a kilometre, the height, rounded to 50 m, and the name of the program go to `api.met.no`. No account. The data are free with a credit (CC BY 4.0) | Home Assistant 2026.5.2 (Apache-2.0), PyMetno 0.14 (MIT) | 2,093 lines, compared with PyMetno for two places | yes, for a household that writes it into its file, and off otherwise. MET Norway recommends that each request names somebody to write to, and none does so far: that address is the founder's to give |
| **Viessmann's own service** for a heat pump (#87, #103) | what the heat pump does, what somebody sets and when go to the maker, with the household's account | Home Assistant 2026.5.2, PyViCare 2.70.0, Apache-2.0 | one of two ways in `cave-home-hvac`; the other one is local, through Open3E | yes, as the second way, for whoever cannot put a box at the heat pump and has agreed |
| **Tesla**: battery and roof (`cave-home-tesla`) | the same to Tesla, with an account and a registration as a developer; a local way to the gateway is in it too | the maker's public documentation | 4,217 lines; the connection itself is not written, and no part of the home uses the crate | not now. It leaves until somebody has such a battery, and then begins with the local way |
| **An assistant with a language model** (`cave-home-jarvis`), which also tells people apart by their voice | nothing, if the model runs at home; it is run by Ollama, a second program | the documentation of Ollama; written by ourselves | 4,282 lines; microphone, speech and model are not connected | first ADR-024 as it was decided: wake word, commands and speech in `cave-home-voice`, with what is good of this crate moved there. A language model and voices of people get a record of their own |
| **Second programs that a household may have**: evcc for wallboxes, Open3E for a heat pump, Ollama | nothing | evcc MIT, Open3E Apache-2.0 | the way to evcc is in the program (#79); ROADMAP.md plans a port of evcc | yes: the home speaks with such a program if it is there, and never needs, brings or starts one (Charter §5, no sidecars). A port of evcc is then no longer urgent |
| **UniFi**: `cave-home-unifi` next to the four crates of ADR-009, which had rejected a single one | nothing | the interface of the maker; for the four Home Assistant, Apache-2.0 | 5,312 lines that use three of the four; #75 is built on it | keep it as the way to the console and the four for what they know, as with free@home; ADR-009 gets a note when #75 goes in |

## What was considered

- **A record for each part**, as ADR-012 to 031 have it. Most of these parts
  need one line. What needs more gets a record of its own when it is decided.
- **Taking out what no record names.** It would take the calendars, the garden
  and what the roofs will make out of a program that has them.
- **Reading the "Integrations layer" of §3 as a yes to everything that Home
  Assistant has.** Then every service on the internet would be in the scope of
  a home that Charter §9 keeps away from it.

## Consequences

- A part that is not in this table, not in §3 and in no record is not begun
  before somebody has written its line here or a record of its own.
- ROADMAP.md (evcc, the forecast) and docs/upstream/REFERENCES.md (weather in
  `cave-home-garden`, Open3E as a client of the maker's service) say something
  else than this table. They follow when the founder has decided.
- After a no, a crate leaves the workspace in a pull request of its own.
