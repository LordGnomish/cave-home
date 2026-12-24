# Devices with ESPHome

Sensors, plugs, garage doors and whatever else somebody has built with
[ESPHome](https://esphome.io/) are in your home when they stand in a file with
its settings, `configuration.yaml`.

## Add a device

The lines in the grey boxes that begin with `sudo` go into the program called
Terminal on the computer that your home runs on. Copy one of them into it and
press Enter. It may ask for your password, which you do not see while you type.

**1. Find the address of the device.** This shows the devices that are not in your
home yet, each with its address and the line to write:

```sh
sudo cave-home found
```

If yours is not there, open the page of your router in a browser and look at the
list of the devices in your network. The address is four numbers with points
between them, such as `192.0.2.30`. The router can also always give the device the
same address: switch that on.

**2. Write the key down.** If the device has a key, it goes into a file of its own:

```sh
sudo nano /var/lib/cave-home/secrets.yaml
```

This opens the file, and makes it if there is none. Go to its end and write a line
with a name that you choose, and the key in quotes behind it:

```yaml
# secrets.yaml
key_of_the_garage: "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUE="
```

Press Ctrl and O and then Enter to save it, and Ctrl and X to leave.

**3. Write the device down.** This opens the settings of your home:

```sh
sudo nano /var/lib/cave-home/configuration.yaml
```

Go to the end of the file and write these lines with your own address, and with the
spaces at the beginning of the lines. The second device here has no key:

```yaml
esphome:
  - host: 192.0.2.30
    encryption:
      key: !secret key_of_the_garage
  - host: 192.0.2.31
```

Save it and leave as before. There is one `esphome:` in the file, and all your
devices stand below it.

**4. Start your home again.** The first line says what to correct, if there is
anything. The second one starts your home again, and a few seconds later the device
is on its page.

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```

If it is not there, this shows what your home has to say. A line with the address
of the device says why, and what to do:

```sh
sudo journalctl -u cave-home -n 30 -o cat --no-pager
```

## What to write for a device

| Field | What it is |
| ----- | ---------- |
| `host` | Its address or its name in your network. This is the only one that has to be there. |
| `encryption`, and in it `key` | The key of the device, if it has one. |
| `port` | 6053, unless the settings of the device say something else. |
| `password` | Its password. Only devices with software from before 2026 can have one. |
| `name` | The name the device has given itself. With it your home leaves every other device at this address alone. |
| `mac` | Its MAC address, `00:00:5E:00:53:21` say, for the same reason. Without it the device that answers first is the right one, and your home remembers it. |
| `replaces` | The MAC address of a broken device that this one stands in for, together with `mac`. See [below](#if-you-replace-a-board). |
| `locks` | `true` if the locks of the device are to be in your home and `false` if not, see below. |

The key stands in the settings of the device itself, in the file that the
software for it was made of: behind `api`, `encryption` and `key`. Copy it from
there, with the `=` at its end. If Home Assistant has asked you for a key when
you added the device, it is the same one.

Neither the key nor the password is in a line of the log, also when one of them is
wrong. Your home speaks to a device without a key as well, and then everybody in
your network could listen, so give every device a key. For a door, a gate or a lock,
write its `mac` as well.

One mistake in this section keeps all of it as it was before: either every device
is as it stands there, or none. If there was nothing before, your home starts
without these devices until the mistake is corrected.

## What you get

Everything the device lists has a name that begins with that of the device:
`Garage Door` is `cover.garage_door` in a rule. `sudo cave-home devices` shows
the names. What is `disabled_by_default` in the settings of the device is not there.

- A device that sleeps most of the time keeps what it said last. After a start
  of your home it is not available until it has been awake once.
- Heating and water heaters are in degrees Celsius, also when the device counts in
  Fahrenheit. The temperature of a sensor is in the unit that the device has for it.
- A text that is a password can be set, and your home shows `unknown` for it, so
  that it is neither on the page nor in the history.
- What changes many times in a second is shown once a second. Something that
  happens, such as somebody who rings, counts each time.
- If your router gives two devices the address of one another, your home finds both
  again by itself, if neither has a key, or if both have one and their software is
  from April 2025 or later (ESPHome 2025.4). With older software and a key, or with
  `mac`, `name` or `password`, a device waits for you instead: correct the addresses,
  and start your home again.

## If you replace a board

Your home sees by the MAC address that another device is at the address, and
leaves it alone, also if you have switched your home off in the meantime. The log
says what to write: the MAC address of the new one behind `mac`, and that of the old
one behind `replaces`. Then start your home again:

```yaml
esphome:
  - host: 192.0.2.30
    mac: 00:00:5E:00:53:21
    replaces: 00:00:5E:00:53:20
```

The new one has the names, the rooms and the rules of the old one then, for as long
as both lines stand there. If the new one breaks one day as well, only the line with
`mac` changes, and `replaces` stays as it is.

If it is another device that is to have names of its own, write only the line with
`mac`. The names of the old one stay without a device then.

## Locks

A lock is not in your home until you ask for it, because locks with ESPHome have
not been tried with a real one yet. The log says so when a device has one. If you
want it, write `locks: true` as a line of its own below the `host` of the device,
and try it at an open door before you rely on it. `sudo cave-home check-config`
says so once more.

A lock that was in your home before this line was needed stays there, so that your
rules go on locking the door. The log says what to write each time your home
starts. `locks: false` takes the lock out.

## What is not possible yet

- Cameras, the microphone and the loudspeaker for talking to your home, and
  passing on Bluetooth.
- Actions that a device wants your home to take, and states of your home that a
  device wants to know.
- Giving a key to a device that has none.

[The whole list](../../crates/cave-home-esphome/parity.manifest.toml) is under
`[[unmapped]]`.
