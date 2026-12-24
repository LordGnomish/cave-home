# A garage door with OpenGarage

[OpenGarage](https://opengarage.io/) is a small device below the ceiling of your
garage. It sees whether the door is open and whether the car is there, and it
moves the door. Your home speaks with it inside the house.

## What to write

You need the address of the device and its key. The key is the one you have
chosen when you set it up; it stands in the settings on its own page. Give the
device a fixed address in the settings of your router.

```yaml
# secrets.yaml
garage_key: the-key-of-the-device
```

```yaml
opengarage:
  host: 192.0.2.40
  device_key: !secret garage_key
  name: Garage door
```

With two garages, both stand in a list:

```yaml
opengarage:
  - host: 192.0.2.40
    device_key: !secret garage_key
    name: Left garage
  - host: 192.0.2.41
    device_key: !secret garage_key
    name: Right garage
```

| Field | What it is |
| ----- | ---------- |
| `host` | the address of the device |
| `port` | only if it is not 80 |
| `device_key` | its key |
| `name` | what the door is called in your home; without it, it has the name of the device |

## What is in your home then

- The door, which opens and closes. It is a garage door for your home: "all blinds
  down" leaves it alone, and your home asks before it closes everything.
- Whether there is a car, if the device can tell.
- A problem, when the door was to close and has not. The reason is with it if the
  device knows one.
- The distance the device measures and how well it hears your Wi-Fi, and
  temperature and humidity if it has a sensor for them.

## When the door moves

The door moves only when somebody asks for it, you or a rule you have written.
Your home looks at the door before, and tells it to open or to close. It never
gives an order twice. If the device does not say whether it has heard, you read
that, and look at the door yourself.

A rule with `cover.close_cover` for `all`, or for the room of the door, closes the door
as well. If you mean only the blinds, write their names into the rule.

While the door moves it cannot be turned round from your home, unless your
OpenGarage can tell the door which way to go. With the usual two wires it cannot.

Your home gives the door a minute to arrive. Set up the device so that it makes a
noise before it closes.

**The key goes through your house in plain text**, because the device knows no
other way. Whoever is in your Wi-Fi and listens can read it: do not use a key that
you use elsewhere.

## If something does not work

- **It does not take the key.** Your home notices that only when somebody moves
  the door, because the device needs no key to say how it is.
- **It does not know the order.** Update the software of the device.
- **The address belongs to something else.** Your home remembers the first
  OpenGarage it finds after its start, and takes no other for it.
