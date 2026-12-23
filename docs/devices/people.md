# People, zones and the sun

Your home can know who is there and where the sun stands. Then rules like these
work: "half an hour after sunset the light in the hall goes on", and "when the
last one has left, the heating goes down".

**Nobody is followed who has not agreed.** Ask everybody yourself, and write
`followed: true` only for those who have said yes. Without it your home shows
the name of a person and knows nothing about where they are.

## What to write

All of this stands in `configuration.yaml`. The places in this example are
well-known ones in Istanbul.

```yaml
homeassistant:
  # Where your home is, in degrees, and metres above the sea.
  latitude: 41.0054
  longitude: 28.9768
  elevation: 40
  # How far around it somebody is at home, in metres: 100 if you leave it out.
  radius: 100
  time_zone: Europe/Istanbul

zone:
  - name: School
    latitude: 41.0256
    longitude: 28.9741
    radius: 150
  - name: Old Town
    latitude: 41.0106
    longitude: 28.9681
    radius: 800
    # Only rules look at it. Nobody is shown as being there.
    passive: true

person:
  - name: Ada
    # Ada has agreed.
    followed: true
    device_trackers:
      - device_tracker.ada_phone
      - device_tracker.ada_watch
  - name: Ben
    # Ben has not.
    followed: false
```

Your home needs its place for the sun, and to tell by a position who is at home.
Without it everything else works, and a rule that needs the place is refused
with a sentence that says so. The place is in no line of the log.

## What is in your home then

| | |
| --- | --- |
| `sun.sun` | `above_horizon` or `below_horizon`, and when the sun rises and sets next |
| `zone.home`, `zone.school` | how many people are there |
| `person.ada` | `home`, `not_home`, or the name of the zone Ada is in |

A person can have several devices. One that is in the network of your home
counts first: then Ada is at home. After that the latest position counts. A
device that says the same as before has no news, however often it says it.

A phone that sleeps is not gone. It counts as there for some minutes after it was
seen last.

The devices themselves, `device_tracker.ada_phone` here, come from the part of
your home that sees them. **No part that the program starts today does that yet.**
You can write the people down already: they are `unknown` until a device is
there. The sun and the rules by the sun work today.

## Rules

They stand under `automation:`, or as the same list in a file of their own,
`automations.yaml`. The first and the last of these need to know where your home
is.

```yaml
homeassistant:
  latitude: 41.0054
  longitude: 28.9768

automation:
  - alias: Light in the hall
    triggers:
      - trigger: sun
        event: sunset
        offset: "+00:30:00"
    actions:
      - action: light.turn_on
        target: { entity_id: light.hall }

  - alias: The last one has left
    triggers:
      - trigger: numeric_state
        entity_id: zone.home
        below: 1
    actions:
      - action: light.turn_off
        target: { entity_id: light.hall }

  - alias: Ada is at school
    triggers:
      - trigger: zone
        entity_id: person.ada
        zone: zone.school
        event: enter
    conditions:
      - condition: sun
        after: sunrise
        before: sunset
    actions:
      - action: light.turn_off
        target: { entity_id: light.hall }
```

## Good to know

- **After a start** nobody knows who is there: everybody is `unknown` until one of
  their devices is seen. A rule for somebody who comes home starts then as well,
  unless it says where they come from: `trigger: state` with `from: not_home` and
  `to: home`. Whoever leaves before they were seen does so unseen.
- **`trigger: zone` needs positions.** Somebody whom your home knows only from its
  network has none once they are gone. Use the state of the person, or the number
  in `zone.home`.
- **One zone called Home at most.** It takes the place of the one around your home.
  With two of them nobody can tell which one somebody is in.
- **In the far north and south** there are days without a sunrise or a sunset, and
  a rule waits for the next one. In the polar night `after: sunset` with
  `before: sunrise` holds all day. Within half a degree of a pole there is no
  sunrise and no sunset at all, and such a rule never starts.

## What your home keeps

It knows where somebody is, and not where they were. Nothing of it is in a file:
the history leaves people and their devices out by itself. It does
have the numbers of the zones, so in a home with one person it shows when that
person was in a zone. If you do not want that, leave the zones out as well:

```yaml
recorder:
  exclude:
    domains: [zone]
```

Whoever does not want to be followed any longer gets `followed: false`, and your
home knows nothing about them from its next start on.
