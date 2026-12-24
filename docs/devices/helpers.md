# Switches, timers, scenes and scripts

Some things in a home are no devices: a switch that says that guests are here,
a timer for the fan in the bathroom, a scene for the film, a script for the
evening. Rules use them like lamps. They stand in `configuration.yaml` as in
Home Assistant, each kind in a section of its own.

The name in front of the colon becomes the id, which has the section in front
of it: `guests` below is `input_boolean.guests` in a rule. It has small
letters from a to z, digits and `_`. `name` is what people read, and `icon` a
picture such as `mdi:sofa`; both can be left out.

## A switch, a button, a number, a text, a time

```yaml
input_boolean:
  guests:
    name: Guests are here
    icon: mdi:account-group

input_button:
  dinner:
    name: Dinner is ready

input_number:
  reading_light:
    name: How bright the reading light is
    min: 10
    max: 100
    step: 5
    unit_of_measurement: "%"

input_select:
  mood:
    options: [quiet, lively, asleep]

input_text:
  shopping:
    name: What we need
    max: 200

input_datetime:
  school_begins:
    has_time: true
    has_date: false
```

A number can have a `device_class`, which says what is measured: `temperature` or
`power`, with a unit that goes with it. A temperature in `°F` is shown and set
in `°C`, as every temperature in your home. A text can have a `pattern`, a
regular expression that it has to begin with: `"[0-9]{4}$"` takes four digits.
What does not fit is not taken, and the log says so.

A rule sets them with `input_boolean.turn_on`, `input_button.press`,
`input_number.set_value`, `input_select.select_option`, `input_text.set_value`
and `input_datetime.set_datetime`.

They are worth the same after a restart. One with `initial` begins with that at
every start.

A text with `mode: password` is left out of the history of your home. It stands in the data folder all the same, in a file that only
your home can read, and every rule can read it. It is no place for the
password of your bank.

## A counter, a timer, a weekly plan

```yaml
counter:
  coffees:
    name: Coffees today
    maximum: 20

timer:
  bathroom_fan:
    name: The fan in the bathroom
    duration: "00:15:00"
    restore: true

schedule:
  homework:
    name: Time for homework
    monday:
      - {from: "15:00", to: "16:30"}
    thursday:
      - {from: "15:00", to: "16:30"}
      - {from: "18:00", to: "18:30"}
```

A counter has `counter.increment`, `counter.decrement` and `counter.reset`, and
counts below nought as well unless `minimum` says something else. A timer has
`timer.start`, `timer.pause`, `timer.cancel` and `timer.finish`, and
`timer.change` gives a running one more time or less. When a timer is over, the
event `timer.finished` starts a rule. With `restore: true` it goes on after a
restart, and if it was over in the meantime, the rule hears that then. A plan is
`on` during its times.

## A scene

A scene says how some things are to be. `scene.turn_on` makes them so.

```yaml
scene:
  - name: Film
    entities:
      light.living_room:
        state: "on"
        brightness: 40
      cover.living_room: closed
      input_boolean.guests: "off"
```

`on` and `off` need quotes there.

## A script

A script is a list of steps, as in a rule, that a rule or a person can start:
this one with `script.good_night`.

```yaml
script:
  good_night:
    alias: Good night
    sequence:
      - action: cover.close_cover
        target:
          entity_id: cover.living_room
      - delay: "00:01:00"
      - action: homeassistant.turn_off
        target:
          area_id: living_room
```

`mode` says what happens when somebody starts it while it runs: `single` leaves
it at that, `restart` begins again, `queued` waits, and `parallel` runs twice.

## A rule with all of them

```yaml
input_boolean:
  guests:

timer:
  bathroom_fan:
    duration: "00:15:00"

script:
  fan_off:
    sequence:
      - action: switch.turn_off
        target:
          entity_id: switch.bathroom_fan

automation:
  - alias: The fan runs after a shower
    triggers:
      - trigger: state
        entity_id: light.bathroom
        to: "off"
    conditions:
      - condition: state
        entity_id: input_boolean.guests
        state: "off"
    actions:
      - action: timer.start
        target:
          entity_id: timer.bathroom_fan
  - alias: The fan has run for long enough
    triggers:
      - trigger: event
        event_type: timer.finished
        event_data:
          entity_id: timer.bathroom_fan
    actions:
      - action: script.fan_off
```

## In files of their own

`scene: !include scenes.yaml` and `script: !include scripts.yaml` work as in
Home Assistant. The files begin with what stands below `scene:` and `script:`
here.

## When something is wrong or gone

- With a mistake in it, a section is as it was when it was last all right. The
  others are as they stand in the file. The log and `cave-home check-config`
  say what to correct.
- What you take out of the file leaves your home a week later, at the first
  start after that. Until then it comes back with its name, its room and its
  value.

## Not possible yet

- Values for a script (`variables`, and `data` in a call), and an answer from
  one.
- The step `scene:` in a script. `scene.turn_on` does the same.
- Changes in the file without a restart: `reload` of each section.
- The page of your home does not show any of them, and nobody can make one
  there. Rules and scripts use them.
- `template:`. For `group:` there is [a page](groups.md).

[The whole list](../../crates/cave-home-helpers/parity.manifest.toml) is under
`[[unmapped]]`.
