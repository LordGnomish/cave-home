# Devices and bridges that introduce themselves

Some devices, and programs that speak for many of them, tell a home what they
are: a lamp says that it is a lamp, where it says whether it is on, and where it
listens. Home Assistant calls this
[MQTT discovery](https://www.home-assistant.io/integrations/mqtt/#mqtt-discovery),
and your home reads the same announcements. Whatever signs in to your home and
introduces itself this way is on its page a moment later. You write nothing for
it.

## Sign in

A device or a bridge needs this in its settings:

| Field | What to enter |
| ----- | ------------- |
| Address, or host | the address of your computer, `192.0.2.7` for example |
| Port | `1883` |
| User | `home` |
| Password | the one that `sudo cat /var/lib/cave-home/device-sign-in.txt` shows |

A device that can encrypt its connection takes port `8883` instead: [how that
works, and how to allow nothing else](https.md). Keep port 1883 inside the network
of your home.

If a device stays away because its user or its password is wrong, the log of your
home says so, with the address of the device. After five wrong passwords your home
takes longer to answer that address, ten seconds at most. Once you have put the
password right, the device is in with its next try. Devices at other addresses notice
nothing of it. Behind a bridge or a proxy all devices have one address, and with IPv6
those of one network count as one: there a device that comes for the first time can take
a few minutes.

## A garage door has its own

The sign-in above is one for all: whoever has it can speak in the name of every
device. For a lamp that is good enough. A garage door, a lock or an alarm is better
off with a name and a password of its own:

```sh
sudo cave-home device-sign-in add garage
```

This shows a password, once. Enter `garage` as the user and that password in the
device, and have the device called `garage` in its topics as well:

| Device | Where it is called so |
| ------ | --------------------- |
| Tasmota | *Configure MQTT*, the field *Topic*. Leave *Full Topic* as it was |
| ESPHome | the `name:` of the device, and `topic_prefix:` below `mqtt:` if it is there |
| Nuki | it is called by the number that is printed on it. Make the sign-in for that: `add 3A4B5C6D` |
| Others | the first part of its topics: `garage/state`, `garage/set`. Where it introduces itself, the part behind the kind: `homeassistant/cover/garage/config` |

- Until the device signs in with it, everything goes on as before.
- All topics that begin with `garage/` are its own then, and those with `garage` behind
  `cmnd/`, `stat/`, `tele/`, `home/`, `homie/`, `nuki/` or `valetudo/`. If a thermometer in
  the garage says `home/garage/temperature`, choose another name for the door.
- From then on nobody else speaks as `garage`, or opens it by a message or by a button
  that they announce. That goes for programs of your own as well, which send it
  commands with the sign-in for all: have a [rule](rules.md) of your home do that.
  All others can still hear what it says and what it is told.
- The device says and hears what is its own, and nothing else. When somebody has got at
  the lamp on the porch, and it has a sign-in of its own, that is all they have.
- A bridge that speaks for many devices, such as Zigbee2MQTT, keeps the sign-in for all.

`sudo cave-home device-sign-in` shows who has their own and who shares one, and
`sudo cave-home device-sign-in remove garage` takes it away again. A password that is
lost cannot be shown again: take it away, and make a new one.

## Who introduces itself

- **[OpenMQTTGateway](https://docs.openmqttgateway.com/integrate/home_assistant.html)**
  does it unless somebody has switched it off.
- **[ESPHome](https://esphome.io/components/mqtt.html)** does it in a device that
  has `mqtt:` in its settings. One that your home speaks to [by
  itself](esphome.md) is there once.
- **[Zigbee2MQTT](https://www.zigbee2mqtt.io/guide/usage/integrations/home_assistant.html)**
  does it when `enabled: true` stands below `homeassistant:` in its
  `configuration.yaml`.
- **Devices with Tasmota and robot vacuums with Valetudo** need none of this.
  Your home knows them anyway, and shows a device that does both once.
- **Locks of Nuki** have [a part of their own](nuki.md) in your home. What they say
  of themselves here is not used.

Nobody has tried this with a real device yet. The announcements that your home
has been tested with are our own.

## What your home understands

Lamps, plugs, blinds, valves, fans, heatings, water heaters, humidifiers,
vacuum cleaners, sirens, alarm systems, sensors, buttons, and what else can be
set on a device: a number, a choice, a text. A strip of sockets can have each
socket as a device of its own. It also shows whether there is a
newer program for a device, and starts the update when you ask for it.

A lock is not in your home until you ask for it, because locks that introduce
themselves have not been tried with a real one yet. The log says so when there is
one. If you want it, write this, and try it at an open door before you rely on it:

```yaml
mqtt:
  locks: true
```

A lock that was in your home before this line was needed stays there, so that your
rules go on locking the door. The log says what to write each time your home starts.

What opens something does it now or not at all: a lock, a valve, an alarm system,
a door, a gate, a garage. A blind that does not say what it is counts as a gate. What
you want of them counts for ten seconds. If it is not connected, you see an error,
and it does not open later, when it is back and nobody stands in front of it any
more. A device that sleeps most of the time can say in its announcement that your
home is to wait for it, and for how many seconds: `message_expiry_interval`, next to
`qos: 1` or `retain: true`. Closing a valve is the exception: with `qos: 1` or
`retain: true` it hears that it is to close whenever it is back, so that no water runs
on.

A button of a remote control is an event in your home. It shows when it was
pressed last, and a rule can wait for it. `sudo cave-home devices` shows what it
is called in a rule:

```yaml
automation:
  - alias: Fresh air
    triggers:
      - trigger: state
        entity_id: event.remote_control_button_1_short_press
    actions:
      - action: fan.turn_on
        target:
          entity_id: fan.window
```

If a device wants a code that is not right, or cannot do what you ask of it, it
is told nothing, and you see an error.

## What you can write

Nothing of this is needed. The words are those of Home Assistant.

```yaml
mqtt:
  # `false`: devices that introduce themselves are not in your home.
  discovery: true
  # The word that your devices put in front of what they say about themselves.
  discovery_prefix: homeassistant
```

With `discovery: false` your home adds nobody and hears nobody. Those that were
in it before stay on the page, as not available.

`locks` is a word of this home alone. With `true` the locks that introduce themselves
are in your home as well, and with `false` it is for them as with `discovery: false`.

`server` in the same section is about [encrypted connections](https.md). What else
stands in `mqtt:` in Home Assistant is not used: the address and the
sign-in of another computer, because your devices sign in to your home, and
things that somebody has described by hand.

## A device that has moved

Your home knows each thing by the place at which it introduced itself first, also
after a restart. If something else says that it is the same one, it is left out, and
the log names both places. So the switch or the lock that your rules mean stays the one
it was.

Sometimes a device has really moved: a new program or a new name in its settings
gives it another place. Then send an empty message to the old one, which the log
names, and have the device introduce itself again (many do when they are switched
off and on). It keeps its name, its room and its rules:

```sh
mosquitto_pub -h 192.0.2.7 -u home -P "the password" -r -n -t homeassistant/switch/old/config
```

## What is not possible yet

- Things that somebody has described by hand in `configuration.yaml`.
- Cameras and pictures, senders of infrared light, lawn mowers, dates and times,
  and scenes that a device keeps.
- A rule with `trigger: device`. Use the event of the button.
- When you remove a device from your home and it still introduces itself, it is
  there again after the next start.

The whole list is in
[the notes for developers](../../crates/cave-home-mqtt-discovery/parity.manifest.toml).

If your home cannot use what a device says about itself, the log says why, in one
line that names its place:

```sh
sudo journalctl -u cave-home | grep "cannot be shown"
```

One device can have 256 things in your home, and one announcement up to 512 parts.
All that devices say about themselves takes 64 megabytes of memory at most, and a
quarter of that for one device; an ordinary home needs a hundredth of it. What goes
beyond that is left out, and the log says so.

There is no line for a part that the device itself has marked as not needed at
first (`enabled_by_default: false`), and it is not shown. Nor is there one for a
device that your home has in another way already: it is on the page once.
