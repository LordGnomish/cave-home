# Groups

A group is several things as one: all lamps downstairs, both halves of a
curtain, whether any window is open, the mean of three rooms. It has an id and
a state like a lamp, and rules use it like one.

## Lamps, blinds and others of one kind

A group stands in the section of its kind, with `platform: group`:

```yaml
light:
  - platform: group
    name: Downstairs
    entities:
      - light.hall
      - light.kitchen

cover:
  - platform: group
    name: Curtains
    entities: [cover.curtain_left, cover.curtain_right]

binary_sensor:
  - platform: group
    name: Windows
    device_class: window
    entities: [binary_sensor.window_kitchen, binary_sensor.window_bath]
```

`device_class` says what it is, for a picture that fits: `window` or `door` for
something that is on or off, `curtain`, `shutter` or `awning` for a `cover`.

The first one is `light.downstairs`. What a rule asks of it, its members are
asked for, each in the way it knows: a lamp without colours is only made as
bright as the others.

There are groups for `light`, `switch`, `binary_sensor`, `cover`, `valve`,
`fan`, `lock`, `media_player`, `button`, `event` and `sensor`, and for
[calendars](calendars.md). One is `on` when any of its members is. For `light`, `switch` and `binary_sensor`, `all: true`
makes it `on` only when all of them are. With a `unique_id` it stays the same
one when you give it another `name`.

## A number made of several

```yaml
sensor:
  - platform: group
    name: Warmest room
    type: max
    entities: [sensor.bedroom, sensor.bath, sensor.kitchen]
  - platform: group
    name: Power of the office
    type: sum
    unit_of_measurement: W
    device_class: power
    ignore_non_numeric: true
    entities: [sensor.desk_power, sensor.printer_power]
```

`type` is `min`, `max`, `mean`, `median`, `last`, `first_available`, `range`,
`stdev`, `sum` or `product`. Watts and kilowatts are added up as they should be.
When one of the sensors says no number, the group says none either, unless
there is `ignore_non_numeric: true`.

## Things of any kind

```yaml
group:
  family:
    name: The family
    entities: [person.ada, person.deniz]
  evening:
    name: Off in the evening
    icon: mdi:weather-night
    entities:
      - light.hall
      - switch.fountain
      - media_player.kitchen

automation:
  - alias: Everybody has left
    triggers:
      - trigger: state
        entity_id: group.family
        to: not_home
    actions:
      - action: homeassistant.turn_off
        target:
          entity_id: group.evening
```

A group of people is `home` as long as one of them is. A service for such a
group is for what is in it: `light.turn_on` for `group.evening` is for the lamp
in the hall. With `all: true` it is `on` only when all of them are.

`group.set` and `group.remove` make and change such groups while the home runs.
After a restart they are as they stand in the file.

## A message for several people

```yaml
notify:
  - platform: group
    name: Everybody
    services:
      - action: ada
      - action: deniz
        data:
          data:
            priority: 4
```

This makes the action `notify.everybody`. What stands below `data` is added to
the message for that person. Who can get messages at all stands in
`notifications.yaml`.

## Good to know

- As long as somebody in a group of people who is followed was not seen yet, and
  nobody else is at home, the group is `unknown`: they may be there. So a rule for
  when all have left does not run after a start before your home knows about
  everybody. Whoever is not followed is never known, and counts as away.
- A group for messages needs a name that no person and no phone has already;
  otherwise it is left out, and the log says so.
- A room with some lamps and a group of them has each lamp switched once.
- A group can have groups in it, and these can as well, up to 20 in one another.
  It cannot be in itself, also not through another one.
- Blinds in a group move at the speed that a rule asks for, if they know it. The
  others move as they always do.
- A group whose members are all away is away. One without a member that says
  something is `unknown`.
- What you take out of the file leaves your home at the next start.

## Not possible yet

- Changes in the file without a restart (`group.reload`).
- Making a group on the page of your home.
- After a restart, a group of buttons or events does not know what was last.

[The whole list](../../crates/cave-home-groups/parity.manifest.toml) is under
`[[unmapped]]`.
