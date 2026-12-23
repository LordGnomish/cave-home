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

The connection is **not encrypted yet**: keep port 1883 inside the network of
your home.

## Who introduces itself

- **[OpenMQTTGateway](https://docs.openmqttgateway.com/integrate/home_assistant.html)**
  does it unless somebody has switched it off.
- **[ESPHome](https://esphome.io/components/mqtt.html)** does it in a device that
  has `mqtt:` in its settings.
- **[Zigbee2MQTT](https://www.zigbee2mqtt.io/guide/usage/integrations/home_assistant.html)**
  does it when `enabled: true` stands below `homeassistant:` in its
  `configuration.yaml`.
- **Devices with Tasmota** need none of this. Your home knows them anyway, and
  shows a device that does both once.

Nobody has tried this with a real device yet. The announcements that your home
has been tested with are our own.

## What you can write

Nothing of this is needed. The words are those of Home Assistant.

```yaml
mqtt:
  # `false`: devices that introduce themselves are not in your home.
  discovery: true
  # The word that your devices put in front of what they say about themselves.
  discovery_prefix: homeassistant
```

What else stands in `mqtt:` in Home Assistant is not used: the address and the
sign-in of another computer, because your devices sign in to your home, and
things that somebody has described by hand.

## What is not possible yet

- Things that somebody has described by hand in `configuration.yaml`.
- Cameras and pictures.
- When you remove a device from your home and it still introduces itself, it is
  there again after the next start.

The whole list is in
[the notes for developers](../../crates/cave-home-mqtt-discovery/parity.manifest.toml).

If something does not appear, the log says why, in one line that names its place:

```sh
sudo journalctl -u cave-home | grep "cannot be shown"
```
