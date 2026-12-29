# Philips Hue

The lamps, sensors, buttons and scenes of a Hue bridge are in your home when you
have paired the bridge once. Nothing about it stands in `configuration.yaml`,
and your home talks to the bridge directly, without the internet.

You need the square bridge, with an update of the last years. The round one
cannot be used.

## Pair the bridge

If your hub has found the bridge, it is on the page of your home, at the end, behind
"New devices": press the big button on the bridge, and then "Add" on the page within
half a minute. Or do it on the hub:

```sh
sudo cave-home hue pair
```

The command looks for the bridge in your network and says when to press the big
button on it. You have a minute and a half to get there. If there are several
bridges, the command lists them and asks for the number of one; the last six
digits in the list are printed on the bridge. A minute later everything is on
the page of your home, which can keep running meanwhile.

If no bridge is found:

- Look up its address in the Hue app and put it behind the command:
  `sudo cave-home hue pair 192.0.2.21`.
- Or have Hue say where it is: `sudo cave-home hue pair --ask-hue`. Hue learns
  from the question that somebody at your internet address looks for a bridge.
  Your home never asks by itself.

`cave-home hue find` shows which bridges there are and changes nothing.

## What is in your home then

| In the Hue app | In your home |
| -------------- | ------------ |
| A lamp or a plug | `light`, with the brightness, whites, colours and effects it has |
| A room or a zone | `light`, for all of its lamps together |
| A scene | `scene`; `hue.activate_scene` can do more with it than `scene.turn_on` |
| The scenes of a room or a zone together | `select`, which says which one is on |
| A motion sensor | `binary_sensor` for motion, `sensor` for temperature, light and battery |
| A sensor at a door or a window | `binary_sensor` |
| A switch, a dial or a doorbell | `event`, and `hue_event` for your rules, as in Home Assistant |

`sudo cave-home devices` shows what they are called in your rules. The names and
the rooms come from the Hue app. If you change one of them in your home, yours
counts there.

Some things can be switched off that are no lamps: the place in which lamps
notice who moves (MotionAware), and the automations of the Hue app. For one that
runs like a film, "somebody is at home" for example, on and off are start and
stop.

A motion sensor also has two switches, one for noticing motion and one for the
light level. While one is off, that sensor says `unknown`, in the Hue app as
well. A rule can switch them by their names. "Switch off everything in the hall"
leaves all of these alone, but `entity_id: all` with `switch.turn_off` does not:
that is every switch of your home, these as well, as in Home Assistant. Name the
switches you mean in such a rule, or a room.

```yaml
automation:
  - alias: Nobody is noticed in the hall at night
    triggers:
      - trigger: time
        at: "23:00:00"
    actions:
      - action: switch.turn_off
        target:
          entity_id: switch.hall_sensor_motion_sensor_enabled
```

## A second bridge

Pair it in the same way. Each bridge has its own lamps, and a new one never
takes the place of another one. A room with the same name in both apps is one
room in your home.

## When something changes

- **The bridge has a new address.** You do nothing: your home looks for the
  bridge in your network and goes on, as a rule within two minutes.
- **The bridge was reset**, or does not know your home any more. Pair it again.
  If its lamps are new to it as well, so are they in your home.
- **You have a new bridge** in place of the old one. Pair the new one, then have
  your home forget the old one with the last six digits printed on it:
  `sudo cave-home hue forget 005301`. The lamps of the new bridge are new in your
  home, also if they are the same ones, so give them their names and rooms again,
  and look through your rules.
- **You do not want the bridge in your home any more.** `sudo cave-home hue
  forget` with its digits asks you once, and removes it with its lamps, and with
  the names and rooms you gave them. In the Hue app, remove your
  home from the list of connected apps as well.
- **The file about a bridge is lost**, `hue-bridge.json` for the first one. Pair the
  bridge again: until then its lamps are not available, and they keep their names
  and rooms. If you have several, the log says which one is missing. `sudo cave-home
  hue forget` with its digits lets its lamps go.
- **You have copied your home to another computer** without any of the files that
  begin with `hue-bridge`. Pair the bridge again, and if you have several, all of
  them before you start your home there: it takes the lamps of one that is missing
  for old lamps of the others.

What the matter is with a bridge stands in the log of your home, with what to do
about it: `journalctl -u cave-home`.

## What is not possible yet

- Syncing lamps with a film or with music (Hue Entertainment). Your home only
  shows whether that is running.
- The single colours of a light strip that has several. A scene of the Hue app
  shows them.
- Finding a bridge in another network than that of your home, or by IPv6. Put
  its address behind the command.
- Lamps by Bluetooth, without a bridge.
- A remote or a voice assistant that takes your home for a Hue bridge.
