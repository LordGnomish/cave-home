# Devices with ESPHome

Sensors, plugs, garage doors and whatever else somebody has built with
[ESPHome](https://esphome.io/) are in your home when they stand in
`configuration.yaml`, in the data folder `/var/lib/cave-home`:

```yaml
esphome:
  - host: 192.0.2.30
    encryption:
      key: !secret key_of_the_garage
  - host: 192.0.2.31
```

```yaml
# secrets.yaml
key_of_the_garage: "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE="
```

Your home looks into the file when it starts. `sudo cave-home check-config` says
what to correct, and `sudo systemctl restart cave-home` starts it again.

## What to write for a device

| Field | What it is |
| ----- | ---------- |
| `host` | Its address or its name in your network. This is the only one that has to be there. Give the device the same address for good, in the settings of your router. |
| `encryption`, and in it `key` | The key of the device, if it has one. |
| `port` | 6053, unless the settings of the device say something else. |
| `password` | Its password. Only devices with software from before 2026 can have one. |
| `name` | The name the device has given itself. With it your home leaves every other device at this address alone. |
| `mac` | Its MAC address, `00:00:5E:00:53:21` say, for the same reason. Without it the device that answers first is the right one, until your home starts again. |
| `replaces` | The MAC address of a broken device that this one stands in for. See [below](#if-you-replace-a-board). |

The key stands in the settings of the device itself, in the file that the
software for it was made of: behind `api`, `encryption` and `key`. Copy it from
there, with the `=` at its end. If Home Assistant has asked you for a key when
you added the device, it is the same one.

Neither the key nor the password is in a line of the log, also when one of them is
wrong. Your home speaks to a device without a key as well, and then everybody in
your network could listen, so give every device a key.

One mistake in this section keeps all of it as it was before: either every device
is as it stands there, or none. If there was nothing before, your home starts
without these devices until the mistake is corrected.

## What you get

Everything the device lists has a name that begins with that of the device:
`Garage Door` is `cover.garage_door` in a rule. `sudo cave-home devices` shows
the names. What is `disabled_by_default` in the settings of the device is not there.

- A device that sleeps most of the time keeps what it said last. After a start
  of your home it is not available until it has been awake once.
- A text that is a password can be set, and your home shows `unknown` for it, so
  that it is neither on the page nor in the history.
- What changes many times in a second is shown once a second.
- If your router gives two devices the address of one another, both are the same
  as before.

If your home cannot reach a device, the log has one sentence that says why:
`journalctl -u cave-home`.

## If you replace a board

Your home sees by the MAC address that another device is at the address, and
leaves it alone. The log says which MAC address the old one had. Write that behind
`replaces`, and start your home again:

```yaml
esphome:
  - host: 192.0.2.30
    replaces: 00:00:5E:00:53:20
```

The new one has the names, the rooms and the rules of the old one then, for as long
as the line stands there. Without it the new one gets names of its own at the next
start, and those of the old one stay without a device.

## What is not possible yet

- Your home does not find these devices by itself.
- Cameras, the microphone and the loudspeaker for talking to your home, and
  passing on Bluetooth.
- Actions that a device wants your home to take, and states of your home that a
  device wants to know.
- Giving a key to a device that has none.

[The whole list](../../crates/cave-home-esphome/parity.manifest.toml) is under
`[[unmapped]]`.
