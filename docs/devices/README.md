# What can be in your home, and what to write for it

Each part of the home has a section in `configuration.yaml`, in the data folder
`/var/lib/cave-home`. The sections have the names and the fields that they have
in Home Assistant, wherever Home Assistant has them. A part that is not there is
not missed, and the order does not matter. Where a part has a page of its own,
its name leads there.

| In your home | What to write |
| ------------ | ------------- |
| Lamps, plugs and blinds with Tasmota | nothing: they [sign in](../../README.md#from-a-fresh-box-to-the-first-lamp) at your home |
| Devices and bridges that [introduce themselves](mqtt.md) | nothing: they sign in at your home |
| [Philips Hue](hue.md) | nothing: `sudo cave-home hue pair` |
| [Zigbee](zigbee.md), with a stick | `zigbee:` |
| [Robot vacuums with Valetudo](robot-vacuums.md) | `valetudo:`, or nothing if they sign in at your home |
| KNX | `knx:` |
| [Matter](matter.md) | nothing: `sudo cave-home matter add`, and the code on the box |
| [Light strips with WLED](wled.md) | `wled:` |
| [Heat pumps of Viessmann](heat-pump.md) | `vicare:`, and `sudo cave-home vicare sign-in` once |
| [Who is at home, zones, the sun](people.md) | `person:`, `zone:`, `sun:`, `device_tracker:` |
| Garden: [OpenSprinkler](opensprinkler.md) | `opensprinkler:` |
| The weather in your garden, with a [station of Ecowitt](weather-station.md) | `ecowitt:` |
| The air in your rooms, with a [monitor of AirGradient](air.md) | `airgradient:` |
| Inverters, batteries and meters with SunSpec | [`sunspec:`](solar.md#inverters-and-meters-with-sunspec) |
| Wallboxes and cars with evcc | [`evcc:`](solar.md#wallboxes-and-cars-with-evcc) |
| Microinverters behind an OpenDTU | [`opendtu:`](solar.md#microinverters-behind-an-opendtu) |
| What the roofs will make | [`solar_forecast:`](solar.md#what-the-roofs-will-make) |
| What the roof gives and the house takes | [`energy:`](energy.md) |
| Devices with [ESPHome](esphome.md) | `esphome:` |
| [Busch-Jaeger free@home](free-at-home.md) | `freeathome:` |
| Awnings, blinds, gates and garage doors of Somfy | [`somfy:`](somfy.md) |
| A garage door with OpenGarage | [`opengarage:`](opengarage.md) |
| [Door locks and Openers of Nuki](nuki.md) | nothing for a lock with Wi-Fi or Thread; `nuki:` for a bridge, a code or names |
| [UniFi](unifi.md): who is at home by their phones, the Wi-Fi for guests, cameras, the doorbell, doors | `unifi:` |
| [Calendars](calendars.md): the days of the bins, the family | `calendar:` |
| [Lists](lists.md): what to buy, what to do | `todo:` |
| Switches, numbers and texts of your own, counters, timers, weekly plans, scenes, scripts | [`input_boolean:`, `timer:`, `scene:` and others](helpers.md) |
| [The alarm of the house](alarm.md) | `alarm_control_panel:` |
| Several things as one: lamps, blinds, people, the mean of some sensors | [`group:` and `platform: group`](groups.md) |
| Rules, and [what happens when they switch each other](rules.md) | `automations.yaml` |
| [What has happened](history.md) | `recorder:` |
| New devices | nothing: they are [on the page of your home](../finding-devices.md#on-the-page-of-your-home), and `sudo cave-home found` shows them. [`finder:`](finding.md) says where to look |
| The page with `https://`, and devices that encrypt | nothing, or [`http:` and `mqtt:`](https.md) |
| Messages to your phones | [`notifications.yaml`](../../crates/cave-home-notify/src/lib.rs) |

## What opens: a garage, a gate, a door

The page asks before a garage, a gate or a door opens, so that a slip of the
finger does not open the house. It goes by what the device says about itself, and
not by its name. Open its page: if "Open" has a small arrow, your home asks. If it
has none, say what it is:

| How it is connected | Where to say it |
| ------------------- | --------------- |
| KNX | in `configuration.yaml`, with its addresses: `device_class: garage` |
| ESPHome | in the settings of the device itself, in its `cover:`, with the same words. Put them on the device and start your home again. |
| MQTT, if the device announces itself | in that announcement: `"device_class": "garage"` |

`gate` and `door` ask as well. None of the three is a blind: *All blinds down* asks
before it closes one. On its page a garage that can stop on its way has a second
answer, *Open a little*, for some air or for the cat.

An actuator for blinds of free@home always says that it moves something at a
window, and that cannot be changed yet. A garage behind one of them opens with one
press, and *All blinds down* closes it.

## Passwords

A password, a key or a code can stand in a file next to it, `secrets.yaml`, so
that you can show somebody your settings without them:

```yaml
# secrets.yaml
address_of_the_interface: 192.0.2.20
```

```yaml
knx:
  tunneling:
    host: !secret address_of_the_interface
  light:
    - name: Hall
      address: 1/0/1
```

What stands in `secrets.yaml` is in no line of the log and in no message.

## After a change

The first command says what to correct, with the file and the line, and what
your home does not know yet. The second one starts your home again.

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```
