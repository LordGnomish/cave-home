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
    # Only for rules: nobody is shown as being there, and everybody who is there
    # is counted.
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
| `zone.home`, `zone.school` | how many people are there, or `unknown` |
| `person.ada` | `home`, `not_home`, or the name of the zone Ada is in |

A person can have several devices. One that is in the network of your home
counts first: then Ada is at home. After that the latest position counts. A
device that says the same as before has no news, however often it says it.

One zone can lie in another one, a school in a district say. Then Ada is shown
where it is smallest: at `School`, and not in the whole district. She counts in
both, and `in_zones` of `person.ada` names both. Whoever is at home counts in
every zone that has your whole home in it.

A phone that sleeps is not gone. It counts as there for some minutes after it was
seen last.

The devices themselves, `device_tracker.ada_phone` here, come from the part of
your home that sees them: today that is a [UniFi console](unifi.md) with the
phones in its Wi-Fi. Without one you can write the people down already: they are
`unknown` until a device is there. The sun and the rules by the sun work without.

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

- **An empty house.** `zone.home` is `0` when everybody who is followed is known
  to be somewhere else. While one of them was not seen yet and nobody is at
  home, it is `unknown`, because they may be there. So a rule for an empty house
  asks for `below: 1`, as the one above does, or for the state `"0"`. Do not
  write that `zone.home` is *not* above 0: that also holds while it is
  `unknown`. As long as no part of your home sees devices, such a rule never
  starts; and give everybody who is followed a device, or `zone.home` never
  gets to `0`. In a template write `is_state('zone.home', '0')`:
  `states('zone.home') | int(0) == 0` is also true while it is `unknown`, and so
  is a count of `persons`.
- **Once, or each time.** While everybody is away the router may not answer for a
  moment. Then `zone.home` is `unknown`, and `0` again after that, and
  `below: 1` starts each time. That does no harm to a lamp. For what shall
  happen once, a robot that cleans say, write
  `{ trigger: state, entity_id: zone.home, from: "1", to: "0" }`. That one does
  not start if the last one leaves while nobody can see it.
- **Whoever is not followed is not counted.** With `followed: false` for Ben, the
  house is empty for your home when Ada has left, also while Ben sits on the
  sofa. `persons_unknown` of `zone.home` says how many people your home knows
  nothing about. This condition stands next to `below: 1` if the lamps shall
  stay on for Ben:
  `{ condition: numeric_state, entity_id: zone.home, attribute: persons_unknown, below: 1 }`.
- **After a start** nobody knows who is there: everybody is `unknown` until one of
  their devices is seen. A rule for somebody who comes home starts then as well,
  unless it says where they come from: `trigger: state` with `from: not_home` and
  `to: home`. Whoever leaves before they were seen does so unseen.
  A rule for an empty house starts once more if everybody turns out to be away.
- **Who comes into a zone.** `trigger: zone` does not start for somebody who is
  seen for the first time after a start: they may have been there all the time.
  While your router does not answer nobody leaves and nobody comes, and whoever
  has left meanwhile leaves when it answers again. For `zone.home` the network
  of your home is enough. To know who is at school your home needs a device that
  says its position.
- **One zone called Home at most.** It takes the place of the one around your home.
  With two of them nobody can tell which one somebody is in.
- **In the far north and south** there are days without a sunrise or a sunset, and
  a rule waits for the next one. In the polar night `after: sunset` with
  `before: sunrise` holds all day. Within half a degree of a pole there is no
  sunrise and no sunset at all, and such a rule never starts.

## What your home keeps

It knows where somebody is, or where they were seen last, and nothing from
before that. Nothing of it is in a file: the history of your home leaves people,
their devices and the zones out by itself.

Whoever does not want to be followed any longer gets `followed: false`, and your
home knows nothing about them from its next start on.
