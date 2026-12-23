# Zigbee

Lamps, plugs, buttons and sensors with Zigbee talk to your home through a small
radio stick. It is in a USB port of your hub, or somewhere else in your network
if it has a network cable.

**Nobody has tried this with a real stick yet.** So far it has worked with an
imitated one. If yours does not work, the log of your home is what helps:
`sudo journalctl --unit cave-home`.

## Which stick

One with a chip of Silicon Labs (EFR32) and the software for "EZSP" that most of
them come with. The Sonoff ZBDongle-**E** and the SMLIGHT SLZB-06**M** are of this
kind.

Not possible: the Sonoff ZBDongle-**P** and other sticks with a chip of Texas
Instruments, the ConBee, and a stick with software for Thread.

## Tell your home where it is

Put the stick in, and look for its name:

```sh
ls /dev/serial/by-id/
```

Take the whole name, with the folder in front. It stays the same when you use
another USB port. This goes into `/var/lib/cave-home/configuration.yaml`:

```yaml
zigbee:
  port: /dev/serial/by-id/usb-Example_Zigbee_Stick_0001-if00-port0
```

A stick with a network cable has an address and a port. Its own page shows both:

```yaml
zigbee:
  port: tcp://192.0.2.30:6638
```

Look for mistakes, and start your home again:

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```

Only one program can use a stick. If another one had it before, stop that first.

If you have not installed the package but start your home yourself, your user has
to be allowed to use the stick: `sudo usermod -aG dialout "$USER"`, and then sign
in again.

## Let a device join

```sh
sudo cave-home zigbee join
```

For four minutes new devices can join. Reset the device now, as its manual says:
a lamp often has to be switched on and off a few times, a sensor has a small
button. The command shows what has joined, and what it is called in a rule. When
all of them are there, press Ctrl and C.

You give it a name and a room on the page of your home.

Some devices have a code on their label. With the code and the address that
stands next to it, only this one can join:

```sh
sudo cave-home zigbee join --code "83FE D340 …" --address 0200000000000001
```

These two show your devices, and remove one of them:

```sh
sudo cave-home zigbee devices
sudo cave-home zigbee remove light.porch
```

## When a device is silent

1. **Does it have power?** A lamp that is switched off at the wall cannot be
   reached. In a sensor it is usually the battery.
2. **Is it too far away?** Lamps and plugs pass on what others say, so one of
   them halfway helps. Put the stick on an extension cable, away from the hub:
   USB 3 ports disturb it.
3. **Reset it, and let it join again.** It keeps its name and its room.

A sensor with a battery says something only now and then. Your home takes it for
gone after about a day.

## When the stick is broken

The new one needs a new network, and every device has to join again. The names
and rooms wait for them for 30 days.

```sh
sudo cave-home zigbee new-network
```

This says first what you lose, and does nothing before you agree. You need it
as well for a stick that was in another home.

What your home knows of the network is in the two files `zigbee-network.json` and
`zigbee-devices.json` in `/var/lib/cave-home`. They are in the copy when you
[save your home](../install.md#save-your-home). Keep that to yourself: whoever
has the first file can listen to your devices.

## What is not possible yet

- blinds, locks, heating and fans: they join, and your home can do nothing with
  them
- groups, and scenes that are kept in the lamps
- an update of the software in a device
- to take over a network from Zigbee2MQTT or Home Assistant: the devices have to
  join again
- to let a device join on the page of your home
- a code for a device if the software on the stick is old
