# Shelly devices

Relays behind the switch at the wall, plugs, dimmers, lamps, blinds, meters,
thermostats and sensors by [Shelly](https://www.shelly.com), of every generation.
Your home speaks with each of them in your own network, with no account and nothing
on the internet in between. The Shelly app goes on working next to it.

## Before you begin

In the Shelly app, or on the page that every device has itself:

- Bring the device into your Wi-Fi, and its software up to date. Your home needs 1.10
  or later in a device of the first generation, and 1.0 or later in all others.
- Give it a name. Your home calls it the same: a plug that is called "Fan" there is
  `switch.fan` in a rule.
- If there is a lamp behind a relay, write `light` where the app asks what is
  connected (*Consumption type*, or *Appliance type* in the first generation). Then it
  is a light in your home, and goes out with all the others.
- A blind has to be calibrated there once. Without that it only opens, closes and
  stops.

## Add a device

The lines in the grey boxes that begin with `sudo` go into the program called
Terminal on the computer that your home runs on. Copy one of them into it and
press Enter. It may ask for your password, which you do not see while you type.

**1. Find its address.** This shows the devices that are not in your home yet, each
with its address and the line to write:

```sh
sudo cave-home found
```

If yours is not there, open the page of your router in a browser and look at the
list of the devices in your network. The router can also always give the device the
same address: switch that on.

**2. Write it down.** This opens the settings of your home:

```sh
sudo nano /var/lib/cave-home/configuration.yaml
```

Go to the end of the file and write these lines with your own addresses, and with
the spaces at the beginning of the lines:

```yaml
shelly:
  - 192.0.2.30
  - 192.0.2.31
```

Press Ctrl and O and then Enter to save it, and Ctrl and X to leave. In the line that
`cave-home found` shows, a name stands behind `shelly`, so that there can be one for
each device. Both forms are right.

**3. Start your home again.** The first line says what to correct, if there is
anything. The second one starts your home again, and a few seconds later the device
is on its page.

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```

If it is not there, look at [what your home says](#if-something-is-wrong).

## A device with a password

If you have given the device a password, that goes into a file of its own. This opens
the file, and makes it if there is none:

```sh
sudo nano /var/lib/cave-home/secrets.yaml
```

Go to its end and write a line with a name that you choose, and the password in quotes
behind it:

```yaml
# secrets.yaml
plug_in_the_hall: "the password of the device"
```

Save it, and leave as before. In `configuration.yaml` the device is a block then, and
the name stands behind `!secret`:

```yaml
shelly:
  - 192.0.2.30
  - host: 192.0.2.31
    password: !secret plug_in_the_hall
    mac: 00:00:5E:00:53:21
```

| Field | What it is |
| ----- | ---------- |
| `host` | Its address or its name in your network. This is the only one that has to be there. |
| `password` | The password of the device itself. The one of your Shelly account does nothing here. |
| `mac` | Its MAC address, which the app shows. With it your home leaves every other device at this address alone, and tells the password to nobody else. |
| `username` | Only in the first generation, if you have chosen another name than `admin` there. |
| `port` | Only if it is not 80. |

Write `mac` whenever there is a password: addresses change, and without it whatever
answers at this one is asked to take the password.

The password is in no line of the log. What your home and a Shelly say to each other
is not encrypted. A device of the second generation or later never gets the password
itself. One of the first gets it with every question, because it knows no other way,
and whoever is in your network and listens can read it: do not use one there that you
use elsewhere, and keep guests in a network of their own.

A wrong password is tried once in five minutes. A device that hears too many of them
lets nobody in for a while.

## Sensors with a battery

Sensors for temperature, smoke, water, doors and movement sleep most of the time. They
say how they are when they wake up, and your home keeps that.

**From the second generation on** (their names have *Plus*, *Gen3* or *Gen4* in them)
they call your home. There are two ways to tell a sensor where it is:

- Write its address down like that of any other device, and start your home again.
  Then press the button of the sensor, so that it is awake: its instructions say
  where the button is. If it does not call anybody else, your home tells it once where
  to call, and the sensor starts again.
- Or tell the sensor yourself. Your home says at its start where they find it,
  `ws://192.0.2.7:8126/` for example, and this shows the line:

  ```sh
  sudo journalctl -u cave-home -o cat --no-pager | grep 8126
  ```

  In the settings of the sensor switch *Outbound WebSocket* on, and write that address
  there. The sensor itself needs no line in your home then, but `shelly:` has to be
  there. With nothing but such sensors it stands there alone:

```yaml
shelly:
```

**Those of the first generation** need a line with their address, and are in your
home when they wake up next. They tell of themselves with *CoIoT*: look on the page of
the sensor, below *Internet & Security* and *Advanced - Developer settings*, whether
that is switched on. If your home hears nothing of them all the same, write the address
of your hub and `:5683` behind it into the field for the *CoIoT peer* there.

A sensor that says nothing for a little more than two of its periods is not there any
more: most of them say something once in a few hours, or once a day. One that you have
written down is shown as not available then. One that has come by itself leaves your
home, unless you have given it a name or a room, and has the names it had in your rules
when it calls again. Until its time is over a sensor is also there after a start of
your home, with what it said last.

## What you get

| In the Shelly app | In your home |
| ----------------- | ------------ |
| A relay or a plug | `switch`, or `light` with a lamp behind it, as above |
| A dimmer, a lamp, a strip | `light`, with the brightness, whites, colours and effects it has |
| A blind | `cover`, with a position and with slats if it has them |
| A button | `event`, and `shelly.click` for your rules, as in Home Assistant |
| A switch at the wall | `binary_sensor` |
| Power, energy, voltage, current | `sensor`, for each phase if there are three |
| A thermostat, the valve of a radiator | `climate`, and `number` for how far the valve is open |
| Temperature, humidity, light, battery | `sensor` |
| Smoke, water, gas, a door, movement, somebody who is there | `binary_sensor` |
| A circuit breaker | `switch`, and `binary_sensor` for its safety switch |
| A fan | `fan`, and `switch` for its boost |
| The buttons of a remote control that it has learned | `button` |
| A value or a button that you have made yourself | `switch`, `number`, `select`, `text`, `button` or a sensor, as you have it there |
| Newer software | `update`: your home says that there is some, and the app installs it |

A box with several outputs is there once for each of them, with the names you have
given them. `sudo cave-home devices` shows what all of it is called in your rules.

## In a rule

The fan goes on when the bath is damp, and a long press on the button at the door
switches it off:

```yaml
shelly:
  - 192.0.2.30
  - 192.0.2.31

automation:
  - alias: It is damp in the bath
    triggers:
      - trigger: numeric_state
        entity_id: sensor.bath_humidity
        above: 70
    actions:
      - action: switch.turn_on
        target:
          entity_id: switch.fan
  - alias: No fan now
    triggers:
      - trigger: state
        entity_id: event.door_button
    conditions:
      - condition: state
        entity_id: event.door_button
        attribute: event_type
        state: long_push
    actions:
      - action: switch.turn_off
        target:
          entity_id: switch.fan
```

A button says `single_push`, `double_push`, `triple_push` or `long_push`, and in the
first generation `single`, `double`, `triple` or `long`.

## What is not possible yet

- Installing new software, and everything else that is a setting of the device: that
  stays in the app.
- The picture of a camera, valves for gas and water, sensors with Bluetooth that a
  Shelly hears, scripts.
- A device that only answers with `https://`.
- Saying that a relay or a blind moves a garage door or a gate. The page
  [does not ask](README.md#what-opens-a-garage-a-gate-a-door) before one opens then.
- Adding a device without starting your home again.

[The whole list](../../crates/cave-home-shelly/parity.manifest.toml) is under
`[[unmapped]]`.

## If something is wrong

This shows what your home has to say. A line with the address of the device says why
it is not there, and what to do:

```sh
sudo journalctl -u cave-home -n 30 -o cat --no-pager
```

| What stands there | What to do |
| ----------------- | ---------- |
| *It does not answer* | Look whether it has power, and whether the app shows the same address. A sensor with a battery sleeps: press its button. |
| *It has a password* | Write it down, [as above](#a-device-with-a-password). |
| *Its password is another one* | Correct it, and start your home again. |
| *It lets nobody in for some minutes* | Somebody has tried wrong passwords. Wait: your home goes on by itself. |
| *Another device has this address now* | Look for the right address, and correct the line. |
| *Its software is too old* | Bring it up to date with the app. |
| *another program listens at …:8126 already* | Your sensors do not find your home. Stop the other program, and start your home again. |
| *another program listens at …:5683 already* | Often this is Home Assistant on the same computer. Devices of the first generation are asked every few seconds instead. Write another port, as below, or stop the other program. |

If there is a firewall on your hub, let these in from the network of your home:

| Port | For |
| ---- | --- |
| TCP 8126 | sensors with a battery that call your home |
| UDP 5683, also to 224.0.1.187 | devices of the first generation that tell of a change |

Both are open only while `shelly:` is in your settings. The second one can be another
one, with the name that it has in Home Assistant:

```yaml
shelly:
  - 192.0.2.30
  - coap_port: 5684
```

Then each device of the first generation needs the address of your hub with this
port as its *CoIoT peer*, on its own page.

This part of your home was tried with imitated devices and with what ten real ones
have said to others. Nobody has connected a real one yet.
