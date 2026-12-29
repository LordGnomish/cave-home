# Matter

Lamps, plugs, sensors, blinds, garage doors, gates, locks and thermostats with the
Matter sign work with your home directly, without the internet and without the app
of their maker.

**Nobody has tried this with a device from a shop yet.** So far it has worked with
imitated ones. If yours does not work, the command that adds it says why. The log
of your home, `sudo journalctl --unit cave-home`, says which devices have not
answered for some minutes. With `--log-level debug` in `/etc/default/cave-home` it
says more, for whoever looks for a mistake.

## What has to be there first

The device has to be in your network already. It is if

- it has a network cable,
- it is in your Wi-Fi, because the app of its maker has brought it there, or
- another app uses it already, and shares it with your home.

Your home cannot bring a new device into the Wi-Fi itself: that goes by Bluetooth,
which it does not have yet. Add the device with the app of its maker or with one
of the next ones first, and share it then. It works in both of them afterwards.

## The code

Every Matter device has a code: 11 or 21 digits next to a small square code, on
the device, on its box or in the manual. A device that waits to be added takes
this one.

A device that is in another app already has a new code for each one who is to
get it. Look for it in the settings of the device in that app:

- **Apple Home**: in the settings of the device, at the bottom, there is a way
  into pairing mode. It shows a code.
- **Google Home**: in the settings of the device there is a place for linked
  Matter apps and services, and a way to link one more with a code.
- **Alexa**: in the settings of the device there is a place for other assistants
  and apps, where you can add one.

The words change from version to version, and many makers have the same in their
own app. The code works for some minutes only, so have it ready when you type the
command.

## Add a device

```sh
sudo cave-home matter add
```

It asks for the code. Type the digits with or without lines and spaces between
them. If you have the text of the square code, which begins with `MT:`, take that
instead. The code can stand behind the command as well, but then it is in the list
of programs of this computer, in what your shell remembers, and, with `sudo`, in
the log.

After a moment the command says what the device is called in a rule. If nobody
knows who has made it, it says so as well: your hub does not ask the internet for
the list of makers.

A bridge often knows in which room its lamps are. Your home puts a new lamp into
the room of the same name, and leaves it where you move it after that.

If your home says that the maker wants you to agree to his terms first, do that in
his app: add the device there, and share it with your home then.

You need nothing in `configuration.yaml`. If you want your home to be ready for
Matter devices before there is one, this line is enough:

```yaml
matter:
```

These two show your devices, and remove one of them:

```sh
sudo cave-home matter devices
sudo cave-home matter remove light.porch
```

The second one says first what goes with the device, and asks. With a bridge, all
the devices behind it go.

## When a device is not found

1. **Is the code still good?** Let the app show a new one, or switch the device
   off and on.
2. **Does it have power, and is it in the same network as your hub?** Not in the
   Wi-Fi for guests, for example.
   [How your hub finds your devices](../finding-devices.md#the-same-network) says
   what can be in between.
3. **Was it in another home?** Reset it, as its manual says, or let the app that
   it is in share it.
4. **Has your hub a firewall?** It has to let UDP in from the addresses of your
   home network. Your devices begin to talk by themselves, and the port of your hub
   is another one after every start. [What else a firewall has to let
   in](../finding-devices.md)

## The key of your home

When the first device comes, your home makes a key and writes it to
`matter-home.json` in `/var/lib/cave-home`. By this key, and by nothing else, your
devices know that they belong to you.

- **It has to be in the copy of your home.** It is in the one that
  [`sudo cave-home backup`](../backup.md) makes. Make another one when you have
  added a device: an older copy does not know that one.
- **If it is lost**, nobody can make it again. `sudo cave-home matter devices` shows
  what is left of the devices from before. Remove each of them, reset the device,
  and add it once more, in this order: then it has its old name in your rules, if
  you have not given it another one.
- **If you put a saved copy back**, stop your home before that, and start it after.
- **Keep it to yourself.** Whoever has this file can use your devices, your locks
  among them. If somebody else has got it, stop your home, delete the file, start
  your home again, and reset and add each device.
- If the file is damaged, your home starts without its Matter devices, and leaves
  the file as it is. Put your saved copy back in its place.

## What is not possible yet

- to bring a new device into your Wi-Fi: that needs Bluetooth
- devices with Thread, unless something else in your home connects them with your
  network, a loudspeaker for example that can do that; nobody has tried it yet
- to share a device of your home with another app
- an update of the software in a device
- to add a device on the page of your home
- cameras, sirens, vacuums, fans, water valves and household appliances

[The whole list](../../crates/cave-home-matter/parity.manifest.toml) is under
`[[unmapped]]`.
