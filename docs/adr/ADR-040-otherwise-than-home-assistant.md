# ADR-040 — What a home does otherwise than Home Assistant, on purpose

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: ADR-035, decision 4 ("it behaves as Home Assistant does"), by the rows
of this record
Superseded by: —

## Context

"When in doubt about behaviour, HA core's behaviour wins" (Charter §5). Where a
crate does otherwise and means it, Charter §7 asks for a record that says why.
Since November the reason has been written down where the difference was made:
in a `parity.manifest.toml`, in a comment, in the text of a pull request. That
happened more than thirty times, and no record names them. Somebody who brings
the rules of a home over from Home Assistant finds them nowhere in one place.

The tables below are from 2026-12-24: the manifests and comments of all crates
(main at `0d40697f6`), and next to them the source of Home Assistant 2026.5.2,
the release that most manifests name. Three more differences were found by
comparison. They stood nowhere, and nobody has meant them; they are in the list
of what should become the same.

## Decision

1. **The tables of this record are the list of the differences that are
   meant.** In everything else decision 4 of ADR-035 holds.
2. **Whoever makes a difference adds its row in the same pull request, and
   whoever takes one back removes it.** CONTRIBUTING.md says so. The reason
   stays at the code as well, where the next person needs it.
3. **What is not there yet is no difference.** It stands under `[[unmapped]]`
   in the manifest of its crate.
4. **A row needs a reason that a household would accept:** something is safer,
   is lost less often, or is said where it would have been silent. That it was
   less work is none.
5. **What changes a rule that most homes have gets a record of its own**, as
   ADR-038 does for the empty house.
6. **When a crate goes on to a newer release of Home Assistant, its rows are
   compared with that release**, and what both do the same goes out.

## The differences

"There" is Home Assistant 2026.5.2, if nothing else is said. The files are
below `crates/`, without the `cave-home-` in front. The page of the home is our
own and is not compared here.

### States and names

| What | There | Here, and why | Where |
|---|---|---|---|
| A device that is back | shows its last state | `unknown` until it reports: somebody may have used the switch on the wall | `hub/src/entity.rs`, `devices/src/tasmota/place.rs` |
| A device that has not said anything yet (an output of Tasmota, a KNX contact or thermostat, a free@home switch) | `off`, or a guess | `unknown`: nobody has said it | `devices/src/tasmota/place.rs`, `knx/src/home/{simple,climate}.rs`, manifest of `freeathome` |
| Name and room of what an adapter has taken out | forgotten 30 days after its integration is gone | kept for the latest 1000 entities and 1000 devices: the adapters are part of the program | `hub/src/removed.rs` |
| The file with names and rooms is damaged | put aside, and the home begins with none | the start ends with a sentence: the rules go by the ids in it | `hub/src/storage.rs` |
| A write that fails | left to the next change | tried again until it is done, at most a minute apart: a power failure would take the change | `hub/src/saving.rs` |
| `homeassistant_start` and `homeassistant_started` | when all parts are set up | 10 seconds after the start: nobody here says that all devices have answered | `hub/src/rules.rs` |
| Ids from names with rare signs | what the table does not know is left out | the table knows a few more (`₺` is `tl`) | `core/src/util.rs` |

### Services

| What | There | Here, and why | Where |
|---|---|---|---|
| A thing that a call finds through its room cannot do what is asked, and only the service or the device finds that out | an error | left out, as everywhere else: who opens the covers of a room does not mean its lamps. A thing that is named is an error | `hub/src/services/mod.rs` |
| `homeassistant.turn_on`, `turn_off`, `toggle` with a brightness, say | every kind of device is told all of it; the first error counts | a kind that is only found is told what it takes, so that a plug goes on with the lamps of its room; all errors are told | `hub/src/services/general.rs` |
| Scene, script and siren in a room that is switched on | go on with it | only when they are named: of several scenes the last would win | `hub/src/services/general.rs` |
| A lamp with cold and warm white | a channel can be above 255; without a known brightness, and at 0 K, an error | never above 255, which is the most a lamp takes; bright; the warmest white | `hub/src/services/light.rs` |
| A heater that goes on | gets a mode, or an error if it has none that fits | gets the same mode and may use a command of its own; one without such a mode is asked all the same: it knows best what it can | `hub/src/services/climate.rs` |
| `fan.turn_on` | takes a speed of 0; any text is a direction | 0 is off, as with `fan.set_percentage`; a fan without speeds is told none; `forward` or `reverse` | `hub/src/services/fan.rs` |
| `valve.toggle` for a closed valve that knows positions and has never said that it moves | closes it once more | opens it | `hub/src/services/valve.rs` |
| A temperature beyond the limits of a water heater | is passed on | an error: water that is too hot burns somebody | `hub/src/services/water_heater.rs` |
| Louder and quieter for a player that has not said how loud it is | do nothing | an error; `group_members` may be one text with commas | `hub/src/services/media_player.rs` |
| `true` or `false` where a number belongs | 1 and 0 | an error: it is a slip | `hub/src/service/fields.rs` |
| The event of a call with a `code` (`call_service`) | says the code | says `***`: a rule, and whatever writes down what has happened, hears that somebody wants to open the door, and not with what | `automation/src/service.rs`, `hub/src/bus.rs` |
| A code that does not suit a lock | the error says the `code_format` | the error leaves it out: it goes to the log, and what a lock takes is between the lock and whoever types | `hub/src/services/lock.rs` |
| What the log calls missing | also a thing that is there and of another kind | only what is not there; for a room that is called by its name it says the id | `hub/src/services/target.rs` |

### Rules, helpers and scripts

| What | There | Here, and why | Where |
|---|---|---|---|
| A rule for every change, and two rules for each other's entities | start themselves without an end | the first does not hear of runs, and what follows from a run does not start the same rule again | `automation/src/automation/{cause,watch}.rs` |
| A rule that starts itself by what it switches | goes on without an end | rests for a second after twenty starts in a row, and after thirty of these rests for a minute each: a lamp that flickers all night helps nobody. One that waits a second or more is left alone | `automation/src/automation/circles.rs` |
| A template with very much to do | takes as long as it takes | ends with an error after a million steps, or after two million things in lists: the whole home waits for its answer | `automation/src/template/work.rs` |
| A slip in one rule | this rule is set aside, the others run | the whole file counts as it was when it was last in order: a home that runs half of what a person wrote does something nobody has written | `automation/src/rules/mod.rs`, `binary/src/automations.rs` |
| A clock that is set forward | what is due comes late by as much | noticed within a minute; what was due in between is not made up for, unless it is less than a minute late | `automation/src/clock/alarms.rs`, `helpers/src/kinds/schedule.rs`, `presence/src/sun.rs` |
| A day without a sunrise or a sunset (there 2026.12.3) | the bound that is not there is not met, and `after: sunset` with `before: sunrise` is no at noon in the polar night | that one is yes all day then: a lamp for the night is on while it is dark; where the clocks are a day ahead of the sun, it is today's sunset and not tomorrow's | `automation/src/automation/places.rs` |
| In a condition for a state, `for` next to `attribute` or to a state that a helper says; `error: true` next to `response_variable` (there 2026.12.3) | the rule is set aside | taken as before, and `for` counts from the last change of the state: with one mistake a home follows none of its rules, so all of them would end with an update | `automation/src/rules/{conditions,steps}.rs` |
| The names of six triggers from before release 2026.12, `vacuum.docked` say | the rule is set aside | they mean the same as the new ones, for the same reason | `automation/src/rules/domains.rs` |
| `shuffle` with a seed | the order that Python gives | the same order each time, and another one than there: Python's random numbers are not rebuilt for it | `automation/src/template/lists.rs` |
| Calendar triggers | look every 15 minutes | every minute: a new event may begin soon | `automation/src/automation/watch/calendars.rs` |
| `on` where a text belongs, `delay: 5:00`, `code: 0123` | YAML makes `True`, 300 and 83 of them | the person is asked for quotes: it can mean two things | `automation/src/rules/mod.rs`, `helpers/src/reader.rs` |
| Scripts that start each other a hundred times in five seconds (there 2026.12.3) | go on for ever | end, with a line in the log | `helpers/src/script.rs` |
| A scene of `scene.create` when the files are read again (there 2026.12.3) | is gone | is still there | `helpers/src/scene.rs` |
| A scene that opens a garage, a gate, a door or a lock | says only what is in it | says in `opens` which covers and locks it opens, so that a page can ask before somebody is let in | `helpers/src/scene.rs` |
| A text whose `pattern` nobody can read (there 2026.12.3) | is in the home, and every call for it is an error | is a mistake in the file | `helpers/src/kinds/text.rs` |
| The values of helpers | saved every 15 minutes and at the stop | a second after a change, and every minute while changes go on: a power failure must not take back what somebody has set | `helpers/src/memory.rs` |

### Groups

Compared with 2026.12.3; `groups/tests/compared/groups.yaml` has a case for each
of the first five.

| What | There | Here, and why | Where |
|---|---|---|---|
| A group that is in itself, also through another one | every call for it is an error | is a mistake in the file | `groups/src/nested.rs` |
| More than 20 groups in one another | have a state; with some eighty in a row a call for the outermost one is an error | are a mistake in the file, or are left out at the start with a line in the log: each of them is found out in the turn of the change below it, and there has to be an end to that | `groups/src/nested.rs` |
| A member that cannot do what the group is asked for | is asked all the same, and with some services the whole call is an error | is left out, the others do it | `groups/src/asks.rs` |
| `media_player.volume_up` for a group | all get the same volume | each gets louder from where it is | `groups/src/asks.rs` |
| A group of people, locks or blinds, none of which says anything | everybody is away, every door is locked | `unknown`: nobody knows it | `groups/src/combine/old.rs` |
| A group of blinds with a garage, a gate or a door in it, without a `device_class` in the file | has none | has that of the first of these: the page asks before they open, and asks for the group as well | `groups/src/combine/moving.rs` |
| A group for messages with the name of an action that is there | takes its place | is left out, and the log says so | `groups/src/messages.rs` |

### Files, people, history, calendars, messages

| What | There | Here, and why | Where |
|---|---|---|---|
| A slip in a section of `configuration.yaml` | that integration is not set up | the section is as it was when it was last in order, the others count as they stand: half a KNX installation is a home nobody has asked for | `binary/src/configuration/mod.rs` |
| What does not fit in an included file or folder | left out without a word | told, with file and line: a person would look for it for a long time | `configuration/src/include.rs` |
| Who is followed | everybody who has a device | whoever has `followed: true`: it is theirs to agree to (Charter §9) | `binary/src/adapters/presence.rs` |
| Where somebody was before a restart | comes back | `unknown` until a device says it: it is not kept (Charter §9) | manifest of `presence` |
| Two devices of one person that tell a position | the last report decides | the last news does: the same answer once more is none, or the device that is asked most often would have the last word | `presence/src/presence.rs` |
| `zone.home` while nobody knows where anybody is | 0 | `unknown`: a rule for an empty house must not start in a full one (ADR-038) | `presence/src/find.rs` |
| A home without a place in its settings | is at 0°, 0° | `zone.home` counts who is there and has no coordinates | `presence/src/find.rs` |
| The history (there 2026.12.3) | on with `default_config`, for everything | only with a section of its own, and never for people, their devices, zones, whatever else says who is at home (the class `presence`, the state `not_home`, a group with one of all these in it), who was let in at a door, messages and passwords: nobody is to find out later that it was written down | `binary/src/adapters/history.rs`, `history/src/recorder/choice.rs` |
| Averages while a device says no number (there 2026.12.3) | go on with the last one | leave that time out: a thermometer with an empty battery measures nothing | `history/src/store/window.rs` |
| Which numbers have averages (there 2026.12.3) | those with a state class, and a meter has only its growth | all of them, meters as well: a family can look back at each number it sees | `history/src/store/tidy.rs` |
| A meter says for the first time when it began (`last_reset`; there 2026.12.3) | it has begun again, and all that it shows is counted once more | it goes on: nothing was used in that moment | `history/src/store/window.rs` |
| Attributes in the history (there 2026.12.3) | all of them, for ten days | those that people look at over time; every value for ten days, averages of five minutes for 60 days and of an hour for ten years: a small computer has a small disk | `history/src/recorder/attributes.rs`, `history/src/store/mod.rs` |
| A calendar whose server does not answer | unavailable | goes on with what the server said last, also after a restart; looks for the next event five years ahead and not one | `calendar/src/home/{kept,calendars}.rs` |
| `calendar.create_event` (there 2026.12.3 with its local calendar) | writes the whole file anew; the two ends have to be at the same distance from Greenwich; in the hour that the clocks show twice the first one counts; no limit | adds a block and leaves the rest of the file; they may differ; the moment that was meant; texts of 16 KB and 500 events a day at most, because a rule that runs wild would wear out the disk | `calendar/src/home/{create,calendars}.rs` |
| A list that is taken out of the settings (there 2026.12.3, `local_todo`) | its file is deleted | its file stays, and with the same name the list is there again: somebody may have slipped in the name | `household/src/home/shelf.rs` |
| A long list | has no end | 5,000 entries or 8 MB of text, and 16 KB for each text: the whole file is written with each change | `household/src/home/{item,service}.rs` |
| Reading a calendar (there with `ical` 13.2.2) | one wrong event takes the calendar out | the event is left out and the others are there; a cancelled event is not shown; a changed one takes the place of the old one also if its time is in UTC; `UNTIL` with a day has that day in it | `calendar/src/feed/` |
| A message to several people (there 2026.12.3) | only the log says who could not be told | the call does as well, after all the others have been told; the event of a button has the `person` in it | `notify/src/runtime/services.rs` |
| `exclude` in `notify.send_message` (there 2026.12.3) | takes floors, labels and devices as well; says nothing of a name that is not there; a group is one more entity, and tells all of its own | those three are refused, the log names whoever is not there, and `notify.family` stands for its people: somebody who was to be left out would have the message | `notify/src/runtime/services.rs` |
| The picture of a camera with a message (there 2026.12.3) | an iPhone shows `entity_id` live; `image` is taken when the phone asks | one picture of the moment the message is made, for three hours, and the message does not wait longer than five seconds: who rang is on it, and not the empty doorstep | `notify/src/runtime/pictures.rs` |
| `authenticationRequired` at a button (there 2026.12.3) | the iPhone asks for its code | the phone gets a second question, whose button counts once and for two minutes, and the first one asks for ten minutes after its message: the ntfy app cannot ask for the code, and one tap in a pocket opens no door | `notify/src/runtime/answers.rs` |
| Topics of the message server (there ntfy 2.39.0) | open, unless a setting says otherwise | closed: what the home writes is for one person | manifest of `notify` |
| The energy of a day, a week or a month (there 2026.12.3), and a part of which nothing is known | the part counts as 0, and the sum is shown | the part is named and there is no sum; when the home comes to know one of the counters later, all of them count from then on, unless it begins at 0 and so had nothing to count before: a sum without the roof is not what the home has used | `energy/src/report.rs`, `binary/src/energies.rs` |
| The same, and a battery behind the inverter of a roof | what it gives counts twice, as sun and as battery | it is taken out of what that inverter gives | `energy/src/report.rs` |
| The same, and a counter that says 0 for ten minutes and goes on where it was | it has begun again and counted all of its years; a person takes that out by hand | a step that no house can have made since the counter was heard last is what it says more than before, and nothing if that cannot be either: there is no tool to take it out. One that tells once a day can have counted all day | `energy/src/counted.rs` |
| The same, and a part that falls silent by day | the others go on counting: a house without its sun | nothing is added up after that, and the part is named with the hour; one that is silent every night is asleep and has counted nothing, but for the meter at the grid | `energy/src/counted.rs`, `binary/src/energies.rs` |
| Weather without an answer (not in the program yet) | unavailable | the last forecast goes on, and `last_answer` says how old it is | `weather/src/weather.rs` |
| A message of an Ecowitt station with one value that cannot be read (there 2026.12.3) | the whole message is lost | that value is unknown, the others count | `garden/src/ecowitt/message.rs` |
| A wind, a rain or a light below 0 from such a station | shown as it comes | unknown: a rule with `below:` would take it for calm and dry | `garden/src/ecowitt/message.rs` |
| The forecast of a day (not in the program yet) | the hour behind noon stands for the day | the afternoon does, and four smaller points of rain, extremes and hours | top of `weather/src/forecast.rs` |
| What stations send to `/api/webhook/` (there 2026.12.3) | any number of messages and stations; a path that nobody has is answered as if it were there | 60 messages in a minute from each device, with 16 KiB each, and eight stations, of which one that has been silent for three days gives its place to a new one, so that one that goes wrong does not keep the home busy; a path that nobody has is no page, like any other that is not there | `portal-server/src/deliveries.rs`, `garden/src/ecowitt/stations.rs` |
| `vpd` of an Ecowitt station (there 2026.12.3) | every place behind the point that the conversion gives | one, like its other numbers: a change in the eleventh is no news for a rule or the history | `garden/src/ecowitt/message.rs` |
| Something below 0 from a monitor of AirGradient, and a temperature below −273.15 °C (there 2026.12.3) | shown as it comes | unknown: the air would count as good, and a heating would go on | `air-quality/src/airgradient/message.rs` |
| The air of a room with such a monitor | numbers | also a word for it and an advice, by the carbon dioxide alone: an open window helps against that, and not against dust. Without a number there is no word | `air-quality/src/airgradient/things.rs` |
| Such a monitor that misses one answer, or has older software than 3.1.1 | unavailable at once; not taken in | unavailable after three minutes without an answer, since a rule that tells somebody of bad air tells it again after each gap; taken in when it answers, since nothing is set in it | `air-quality/src/airgradient/mod.rs` |

### Devices

| What | There | Here, and why | Where |
|---|---|---|---|
| ESPHome: a device that drops each connection at once | is asked again without a pause | a connection counts as good after a minute only, so the pauses grow | `esphome/src/adapter/device.rs` |
| ESPHome: `preset_mode` with `fan.turn_on`, a mode with the temperature of a water heater | dropped | told to the device: somebody has asked for it | `esphome/src/adapter/entities/{fan,commands}.rs` |
| ESPHome: what the setup of a device disables at first | in the list, disabled | left out: the home cannot disable anything yet | `esphome/src/adapter/place.rs` |
| A lock that nobody has tried with what a real one has said: ESPHome, free@home, devices that introduce themselves | is in the home | comes when somebody writes `locks: true`, and one from before stays until somebody says no: who relies on it has to know that (ADR-016) | `[[unrecorded]]` in the manifests |
| ESPHome: a text that is a password | is the state | the state is `unknown`: a state is on the page and in the history | `esphome/src/adapter/entities/shown.rs` |
| ESPHome: a lamp with two whites | its warmest and coldest white are not said | they are in its attributes: the home needs them to ask it for one | `esphome/src/adapter/entities/light.rs` |
| Tasmota: two devices with one topic | neither is shown | the one that answered first is, and the log names the topic | `devices/src/tasmota/place.rs` |
| Tasmota: how a device is found | `tasmota/discovery` | by its first message (ADR-036, decision 8), so the unique ids are our own | `devices/src/tasmota/devices.rs` |
| Hue: the certificate of the bridge | any | the one it had when it was paired, and pairing over HTTPS only | `hue/src/tls.rs` |
| Hue: the stream was interrupted | the bridge repeats its last events | everything is asked for again, and nothing is repeated: a press must not count late | `hue/src/home/{devices,link}.rs` |
| Hue: the bridge does not answer | its lamps keep their state | they are `unavailable` | `hue/src/home/view.rs` |
| Hue: a lamp gets another room in the Hue app | its area stays | its area follows, and has the new name of a room | `hue/src/home/{view,shown}.rs` |
| Hue: effects and transitions | the bridge is asked for an effect that the lamp does not have, and for any length | the first is refused, the second is cut to what the bridge takes; an effect with an end is ended as one; a scene chosen in the app says when | `hue/src/home/{light,scenes}.rs` |
| KNX: a telegram that is lost with the connection | sent once more after the next one | not sent again: the caller is told, and decides; the pauses between attempts are 1 to 60 seconds (there always 3); a confirmation with an error is an error | `knx/src/line/tunnel.rs` |
| KNX: a thing with an address for its state | takes also what was sent for the state | only what comes from that address is the state; it is asked for if it says nothing for a second after a command | `knx/src/home/point.rs` |
| KNX: lamps | a dimmer without an address for its state stays off in the home and burns in the room; a colour does not switch on every lamp; a white that somebody else has chosen is not seen | it is on; it does; it is | `knx/src/home/light.rs` |
| KNX: the hub stops a blind at a place | the stop waits behind everything else and is said once; up or down is chosen when somebody wants the place | the stop goes first and is said up to three times; up or down is chosen when it is its turn, because on a slow bus the blind may have passed the place by then; the blind is asked where it is when it should be there | `knx/src/home/{house,cover}.rs` |
| KNX: a command for all blinds that is older than what somebody wanted of one of them | counts for that one as well | that one goes along for a moment and comes back | `knx/src/home/{house,cover}.rs` |
| KNX: the connection ends while a blind is on its way to a place | it goes on to its end, and nobody hears of it | it is sent to its place if there is a connection again before that, and otherwise the log says that it is at its end | `knx/src/home/cover.rs` |
| KNX: where a blind is while it moves | in whole numbers, so it is somewhere else after many small ways; at an end at once on its first way; an answer at the address for up and down moves it | counted exactly; there after the time of the whole way; an answer moves nothing, a panel at the wall has only asked | `knx/src/home/{cover,travel}.rs` |
| KNX: a thermostat that is turned at the wall | the next wish is counted from the temperature that came last, and cut if it is too much | it is counted from a temperature and a shift of the same time, and refused if it is too much | `knx/src/home/climate.rs` |
| KNX: steps and scenes that come faster than the bus takes them | wait, however many they are | 64 wait for one address, and the next one is an error | `knx/src/home/house.rs` |
| KNX: a blind after a break of the connection | is where it was, as if that were sure | is where it was, and `assumed_state` says that nobody has told it since; a garage, a gate or a door that stood is `unknown` until something tells how it is: somebody may have opened it at the wall | `knx/src/home/cover.rs` |
| KNX: a sensor that says that it has no value | keeps the last one | `unknown` | `knx/src/home/simple.rs` |
| KNX: many ask for the value of a switch that answers (`respond_to_read`) | each question gets an answer, and what people want waits behind all of them | one answer for all who ask before it is on the bus | `knx/src/home/house.rs` |
| KNX: a status, a medium or a service of an interface that nobody knows yet | breaks the frame | the rest of the frame is read | `knx/src/knxip.rs` |
| KNX: a letter beyond ASCII in a type for ASCII | the sign for what cannot be read | the letter (`ü`) | `knx/src/dpt.rs` |
| KNX: the file | a thing may have no name at all, two may have one address | the first is told as a mistake; of two at one address the first one is in the home, and the log says why the other is not if they have a `unique_id`, otherwise that is a mistake as well | `knx/src/installation/` |
| Rain, the wet soil of a garden, stale air | only the class `moisture` or `gas`, as a leak and gas that burns have | the same class, and `danger: false`: the page says on top of everything when there is a leak or gas, and what to do | `matter/src/home/states.rs`, `water/src/opensprinkler/view.rs`, `garden/src/ecowitt/sensors.rs`, `freeathome/src/home/things.rs` |
| free@home (there `local-abbfreeathome-hass` 1.21.0; Home Assistant has none) | | twelve differences, `[[deviation]]` in the manifest: among them a lost connection is `unavailable` at the first attempt that fails, and a stop is written as the maker documents it | manifest of `freeathome` |
| A garage door with OpenGarage | the button of the device is pressed, which turns a door that is closing round again | `open` or `close` is asked for, and nothing if the door is there already | `cover/src/garage/` |
| Somfy: a motor of which the box does not know what it moves; a device that can stop | a cover without a class; some cannot be stopped | a `gate` until the household says what it is, because a gate asks before it opens; it can be stopped, whatever it is | `cover/src/somfy/kinds.rs` |
| Robot vacuums: the rooms of `vacuum.clean_area` | a person says in a dialogue which they are | those with the same name, or those in the settings | `vacuum/src/valetudo/services.rs` |
| MQTT discovery: an order for a lock, a valve, an alarm, or a cover that may be a gate | goes out as the announcement says (`qos`, `retain`), so it can wait for the device for hours; it has an end if the announcement gives one (2026.12.3) | without `message_expiry_interval` it counts for ten seconds, once and not kept: a gate must not open when nobody stands in front of it any more. Whoever has asked is told that the device is not connected. Only that a valve is to close goes out as announced | `mqtt-discovery/src/entity.rs` |
| MQTT discovery | a light that is announced again forgets its colour, and keeps an old schema until the next start; a device without a name is called `MQTT` | it keeps the colour, the new schema counts at once, and the name is not made up | `mqtt-discovery/src/devices/tests.rs` |
| Heat pump: what it does | `heating` whenever the compressor runs, and `cooling` if it says so | hot water and defrosting are said as well; "on" goes on as it was | `hvac/src/home/entities.rs` |
| Heat pump: how often it is set | as often as somebody calls | 30 times in an hour and 100 times in a day at most, with a part kept for whoever is cold; after that a call is an error that says until when. The way back from extra heat is always written. The heat pump keeps what it is told in a memory that wears out | `hvac/src/home/pump.rs` |
| Heat pump: extra heat while the sun shines | is not there | a switch and a service, for a time, with the way back in a file: it is found also after a restart | `hvac/src/home/extra.rs` |
| Heat pump: the hot water (`water_heater`) | one for each circuit; the temperature that it is to have is not said while its times say off; an `operation_mode` in `set_temperature` is dropped | one, because the heat pump has one setting for it; the temperature is always said; a call with an `operation_mode` is an error, because nobody can switch the hot water that way | `hvac/src/home/entities.rs` |
| Shelly (there 2026.12.3; not in the program yet) | voltage, current, the energy of each phase and what is about the device itself are hidden at first | the first three are shown and the rest is left out: the home cannot hide any | `shelly/src/gen2/things.rs` |
| Shelly: a sensor with a battery that came by itself and does not call any more (there 2026.12.3) | is unavailable until somebody removes it | leaves the home after 2.2 of its periods, unless a person has given a name or a room to anything of it, and has its ids again when it calls: nobody has written it down, so nobody would know what it is | `shelly/src/{keeper/mod,shown}.rs` |
| Shelly: which one of several (there 2026.12.3) | sensors of one box can have the same name, two circuit breakers in one box are one device, and the software of an old relay is `20230913-112003/v1.14.0-gcb84623` | each has its own name or a number, each breaker is a part of the box as a relay is, and it is `1.14.0`: a person has to find the right one | `shelly/src/gen1/things.rs`, `shelly/src/gen2/{known,things}.rs` |
| Shelly: a number of the household that the app draws as a bar (there 2026.12.3) | left out | a sensor: somebody has made it to see it | `shelly/src/gen2/things.rs` |
| Shelly: a blind of the first generation that does not know its position (there 2026.12.3) | is closed at the next question, up to a minute after it has stopped | is closed when it stops: a rule may wait for it | `shelly/src/gen1/known.rs` |

### The alarm of the house

"There" is the platform `manual` of Home Assistant 2026.12.3. An alarm is as
serious as a lock (ADR-016): it says nothing that is not so, and nobody is locked
out.

| What | There | Here, and why | Where |
|---|---|---|---|
| The home starts again | an alarm that sounded waits for its `delay_time` once more; one that was armed a moment ago is `arming` again | everything goes on, and what was over by then is over: whoever has left finds it armed | `alarm/src/home/kept.rs` |
| It was about to sound when the power failed, and is back after that time | armed again, and nobody has heard anything | it sounds as soon as the home is there, whenever that is: nobody has heard it yet | `alarm/src/home/kept.rs` |
| It sounded when the home stopped | is `triggered` before the rules are there | `pending` until they are, and then `triggered`: otherwise the rule for the siren hears nothing | `alarm/src/home/running.rs` |
| Nobody knows whether it was armed: its file is damaged or gone, or could not be written before the power failed | `disarmed` | `unknown`, and the log says so | `alarm/src/home/running.rs` |
| When it is written down | every 15 minutes and at the stop | as soon as it has changed: a power failure must not disarm the house | `alarm/src/home/kept.rs` |
| Arming it while it is `pending` or `triggered`, with `code_arm_required: false` | silences it without a code | needs the code | `alarm/src/home/running.rs` |
| `alarm_trigger` while it sounds, or after `disarm_after_trigger` has disarmed it | an error; nothing | nothing changes; it sounds again | `alarm/src/home/panel.rs` |
| `alarm_trigger` while somebody leaves for a way with `trigger_time: 0` | `triggered` for an instant, and armed at once | nothing: this way does not sound, and whoever leaves has all of the time | `alarm/src/home/panel.rs` |
| Arming it in another way while somebody leaves | `previous_state` is the way it was never armed in | what it really was before | `alarm/src/home/panel.rs` |
| Somebody sets the clock | the times that run end earlier or later | they do not change | `alarm/src/home/panel.rs` |
| An alarm without a `code` | something has to be typed to arm it | nothing has to | `alarm/src/home/running.rs` |
| Wrong codes | as fast as somebody can type | after five, a pause of up to ten seconds before each: nobody is refused, or one person could keep the others out | `alarm/src/home/tries.rs` |
| Codes typed on the page for an alarm of another maker | each is handed on | after five that have not turned it off, one a minute, as for a lock: many an alarm does not say that a code was wrong | `portal-server/src/codes.rs` |
| `code: 0123` | YAML makes 83 of it | `0123`, as it stands there | `alarm/src/home/config.rs` |

## What should rather become the same as there

A list for later work, not a decision.

- Three that nobody has meant. `valid_entity_id` takes ids that Home Assistant
  refuses, such as `light._kitchen` (`automation/src/state.rs`). The event
  `call_service` has the data as they were checked, and there as they were
  given (`automation/src/service.rs`). A name of an event with more than 64
  characters is an error there, and here in tests only
  (`automation/src/event_bus.rs`). Home Assistant's own cases for them become
  our tests.
- A slip in one rule sets the whole file back. Setting aside that one rule, and
  saying so where the household sees it, would serve a home with fifty rules
  better.
- The id of a device in an event of Hue (`device_id`) is another one after each
  start. The registry of devices needs a way to put one back (ADR-035,
  consequences).
- What an ESPHome device has said about itself is kept there. With it a device
  that sleeps would be known after a restart.
- Hidden and disabled entities, as soon as the home has them: the rows for
  ESPHome and Shelly are then gone.
- Three answers of templates in MQTT discovery: there a pair is `(1, 2)`, a
  division by zero is an error, and `-0` is `0`.
- What ESPHome's integration drops is something to give back to Home Assistant
  (Charter §7) and not a row for ever.

## What was considered

- **A record for each difference.** Some seventy files with three sentences
  each. Nobody who moves a home would read them.
- **Leaving them in the manifests.** They are written for whoever works on a
  crate, there are 86 of them, and ADR-035 would go on saying the opposite.
- **A list that a program makes** from `[[deviation]]` entries. Only one
  manifest has such entries today; the others say it in a sentence. It is a
  good next step, and this table can then be made from them.
- **Doing everything as there.** It would take back what protects somebody: the
  limits of a water heater, who is followed, what is written down.

## Consequences

- A household that moves can read here what will be different, and a page for
  such households can be made from the tables.
- Nothing in CI checks that a new difference has a row. Whoever reviews a pull
  request looks for it.
- The rows describe main on this day. Several of the pull requests that are
  open change one, and that row changes when they go in.
