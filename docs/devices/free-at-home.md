# Busch-Jaeger free@home

Everything in your free@home app is in your home, with its name and its room:
lamps, blinds, thermostats, sensors, the door opener and the wall switches.
Your home follows a press at the wall at once.

It has not been tried with a real free@home system yet.

## In the free@home app

You need a System Access Point 2.0, the central unit of your system, with at
least version 2.6.0. The documentation of the manufacturer names no other one: if
you have the newer 3.0, look first whether the app has the page about the local
API.

1. Switch on the local API: *More → free@home Settings → Local API*.
2. Write down the name on that page. It is not the one you sign in with. The
   password is your own.
3. Have your router always give the System Access Point the same address.

## What to write

In `configuration.yaml`, in the data folder `/var/lib/cave-home`:

```yaml
freeathome:
  host: 192.0.2.10
  username: !secret free_at_home_name
  password: !secret free_at_home_password
```

And in `secrets.yaml` next to it, with your own name and password:

```yaml
# secrets.yaml
free_at_home_name: the-name-on-that-page
free_at_home_password: your-password
```

| Field | What it is |
| ----- | ---------- |
| `host` | the address of the System Access Point |
| `username` | the name on the page about the local API |
| `password` | your password for free@home |
| `certificate` | only if your home asks you for it, see below |

Then have it checked, and start your home again:

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```

## If you have replaced or reset it

Your home remembers which System Access Point took your name and your password,
and gives them to no other one. After you have replaced or reset it, your home
says so in the log, with the line to write below `freeathome:`. It begins with
`certificate:`.

## What becomes what

| In free@home | In your home |
| ------------ | ------------ |
| Switches for lamps and sockets | `switch` |
| Dimmers, also with warm and cold white | `light` |
| Blinds, shutters, awnings, roof windows | `cover` |
| Thermostats | `climate` |
| Movement, windows, wind, rain, smoke, the air and the like | `binary_sensor`, `sensor` |
| Valves of a heating or a cooling | `valve`; a thermostat sets its own again |
| Door openers | `lock` |
| Triggers, the light of the stairs for example | `button` |
| Wall switches and the door bell | `event` |

Valves, triggers, wall switches and the door bell are for your rules: the page
of your home does not show them yet.

What is in no room in the app is left out, and the log says how many things that
are. The names and rooms follow the app;
a name or a room that you have chosen in your home stays.

## What is not possible yet

- Start a scene: the local API of free@home cannot do that.
- Colours, fans, music, energy.
- More than one free@home system in a home, and finding it by itself.
