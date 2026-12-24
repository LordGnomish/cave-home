# Sources of `cave-home-tasmota`

This crate is a clean-room implementation (Charter §6.1, ADR-002, ADR-036).
Everything in it is from the public documentation of Tasmota for the people
who use it, <https://tasmota.github.io/docs/>, and from the standards below.
The firmware, its repository, its issues, its tests and other implementations
of its messages were not opened. What the pages say is said in our own words
here, and the messages in the tests are our own: they share with the pages the
names of topics, commands and fields, and the form.

The tests of `cave-home-devices` compare a home here with Home Assistant.
HATasmota (MIT) was read for the program that asks it, and for what its releases
have changed. Nothing of it is in this crate.

If you want to change this crate: work from these pages, add what you take to
the table, and do not look anything up in the firmware. If you have read the
firmware, choose another crate (CONTRIBUTING.md, "The clean-room rule").

## Pages, all read on 2026-12-23

Addresses are relative to `https://tasmota.github.io/docs/`. `upstream_release`
in `parity.manifest.toml` says which release the pages were about on that day,
and when they had been changed last.

| Page | What was taken from it |
|---|---|
| `MQTT/` | A device speaks MQTT 3.1.1 unless somebody has built its firmware for 5.0; topics, commands and answers are the same with both. A topic is made of `FullTopic` and the name of the message; the tokens `%prefix%` and `%topic%`, the default and the examples of other layouts, at most 100 characters. The three prefixes and what each is for. An empty payload asks for the current value. A power command is answered twice, in JSON on `RESULT` and as a word on `POWER`; the numbered form for devices with several relays; `SetOption4` moves the JSON to a topic named after the command. `LWT` says `Online` and `Offline`, `Online` is retained. The default topic and the fallback topic are made of the last six characters of the MAC address, the group topic is `tasmotas`, and every device should have a topic of its own. A retained power message is the usual reason for lamps that switch by themselves. `POWER_LOW` is a warning, not an output. The largest message named there is a part of a file, up to 4 kB. |
| `Commands/` | What `Power<x>`, `Dimmer`, `CT`, `HSBColor`, `White`, `Color`, `Status`, `DeviceName`, `FriendlyName<x>`, `StateText<x>`, `Template` and `Module` do, and the ranges of their values. Numbers mean the same as the words `on`, `off` and `toggle`. `Power` and `Power1` are the same output. What each number of `Status` shows; `Status 11` shows what the regular report shows. Relays are numbered before the channels of a light. Up to 32 relays. The options `SetOption10`, `17`, `20`, `26`, `37`, `68` and `104`. A household can have the broker keep reports, states and answers to `Status` (`StateRetain`, `PowerRetain`, `InfoRetain`, `StatusRetain`). All text settings together have at most 698 characters. The regular report comes every 300 seconds unless that is changed. |
| `JSON-Status-Responses/` | The names of the objects in the answers to `Status` and what is in them: `Status` with the number of the module and the friendly name, `StatusFWR` with the version, `StatusNET` with the MAC address, `StatusSTS` with the outputs. All of them can come in one message. The words for on and off can be the household's own. |
| `Lights/` | The five types of light by number of channels, and which commands each has. The ranges of brightness, hue, saturation and white temperature. A light goes on when a value is set and off at brightness 0. |
| `Home-Assistant/` | Which values a light reports, `POWER`, `Dimmer`, `CT`, `White`, `Color`, and the two ways `Color` is written. `DeviceName` names the device, `FriendlyName<x>` its outputs. The other order of topics, prefix after the device, is that of devices set up for discovery before version 8.2. Relays come before lights when the outputs are numbered. Versions in other languages can have other words for on, off, online and offline. After an outage a home should ask for the state. The topic `tasmota/discovery/#` exists. |
| `Tasmota-Device-Manager/` | Both orders, prefix first and device first, are in use. |
| `Rules/` | The answer to a command is an object with the name of the command and its value. A value can be an array when there are several. `INFO1` comes once after a start. A household can have its devices publish anything on any topic. |
| `openHAB/` | The regular report, `RESULT` and `POWER` of a plug in a row. `Info1` as an object around the content of `INFO1`. |
| `AWS-IoT/` | What `INFO1` contains. A device that connects announces itself, and asks itself for its power state. |
| `DeepSleep/` | The same with `SetOption4`: JSON and the word on one topic. A device says `Offline` itself before it goes to sleep, and until when it sleeps. The page has a section for authors of drivers that quotes a few lines of the firmware; nothing was taken from it. |
| `FAQ/` | Two devices with one topic are a common mistake. A device can be out of reach for 30 seconds at a time while it looks for the time of day. |
| `Buttons-and-Switches/` | What a device says when somebody presses a button at the wall. The contents of `SENSOR` for a switch, and that the household can choose the name of a switch there. |
| `Templates/` | The answer to `Template`, with the name of the template in `NAME`. |
| `Modules/` | Module 0 is the template, and is named after it. |
| `TuyaMCU/` | A report with five outputs and one `Dimmer`, on `stat` instead of `tele`. |
| `ADC/`, `Dynamic-Sleep/` | Regular reports of devices with one relay. |
| `devices/Sonoff-Pow-R2/` | The energy values of a plug, in `SENSOR` and in the answer to `Status 8`. |
| `Matter/`, `MCP230xx/`, `Domoticz/`, and the Zigbee part of `Commands/` | Messages and topics that are not about the device's own outputs, some with `Power`, `Dimmer` or `STATE` in them. |
| `Alexa/` | There are four friendly names. |
| `NeoPool/` | The answer to `StateText1` has the key `StateText1`: a script for users reads it there. |

Most of the other pages for users were searched for examples of messages, by
text search only. The pages for people who develop the firmware or build it
themselves were not fetched, because they are likely to quote it.

## Standards

| Standard | What it is used for |
|---|---|
| MQTT 5.0 (OASIS, 7 March 2019) §4.7, and 3.1.1 (29 October 2014) §4.7 | Topics are divided by `/`, are case sensitive and have no `+`, `#` or U+0000 in them; `+` stands for one level. |
| MQTT 5.0 §3.3.1.3, 3.1.1 §3.3.1.3 | A message that was kept for new subscribers is marked as retained, one that arrives as it is sent is not. An empty retained message removes the one that was kept. |
| MQTT 5.0 §3.1.2.5, 3.1.1 §3.1.2.5 | The broker publishes the Will of a device whose connection has ended without a goodbye. |
| RFC 8259 §4 | The names in a JSON object should be unique, and need not be. |
| RFC 9542 §2.1.1, §2.1.4 | The bit that marks the address of a group. The addresses for documentation, which the tests use. |

## What the documentation leaves open

What the crate does in each case is its own decision, and is written down
where it does it.

1. **`tasmota/discovery`**: what its messages contain. Not used.
2. **`FriendlyName` in `Status`** of a device with several outputs. The
   example shows one text. A text is the name of the first output; an array,
   the way other messages have several values, is read as one name per output.
3. **`Module`**: what the answer looks like. The model comes from `INFO1`, or
   from the template when the device uses one; otherwise it stays unknown.
4. **`HSBColor`** in a regular report. It is read there as it is written in a
   command. `Color`, which is documented in reports, is read as well.
5. **Which output belongs to the light** when a device has both relays and a
   light. Taken as the last one, because relays are numbered first.
6. **A light split in two** (`SetOption37` from 128) and **channels of their
   own** (`SetOption68`): what they report. Such a device has its outputs,
   and a light only if it reports one of the values above.
7. **Wired devices**: `Status` shows the address of the wired connection, but
   not under which name. Only `StatusNET.Mac` is used.
8. **What a device answers to a command it does not know.** The question is
   given up after a while.
9. **`Online` and `Offline` in other languages.** Only the documented words
   are understood. A device also counts as online when it says something.
10. **When a device subscribes to its commands** after it has said `Online`.
    A question that comes too early is lost, so it is asked again. The
    question who is there is asked once more behind all others, also if it
    has its answer: a second device with the same topic may have missed it.
11. **`Status` with an empty payload** is "abbreviated", without saying what
    is left out. The crate expects the object `Status` with the names.
12. **`Color` while a light is off.** All channels dark is read as nothing
    being said about the color, and the last one is kept.
13. **`White` on lights with two channels for white.** `Lights/` lists the
    command for them, `Commands/` says it is for a single channel. It is
    offered for every light that has white next to colors.
