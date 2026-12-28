# Robot vacuums

A robot vacuum with [Valetudo](https://valetudo.cloud) is a part of your home
without the cloud of its maker. Valetudo runs on the robot itself, and putting
it there is something you do once, with the instructions on its page.

## A robot that appears by itself

On the page of the robot, set up MQTT with the address of your home, port 1883
and [the sign-in for your devices](../../README.md#from-a-fresh-box-to-the-first-lamp).
You need to write nothing then.

If you have changed the topic prefix there, write down the same one:

```yaml
valetudo:
  topic_prefix: home/robots
```

## A robot at its address

Your home can also talk to the robot directly. It then knows more about it, such
as its quiet time and the mop in its dock, and it hears when the robot cannot do
something. A robot that is seen both ways is still one robot.

```yaml
valetudo:
  robots:
    - host: 192.0.2.30
```

If the page of the robot asks for a name and a password, your home needs them
too:

```yaml
# secrets.yaml
password_of_the_robot: a-long-password
```

```yaml
valetudo:
  robots:
    - host: 192.0.2.30
      username: robbie
      password: !secret password_of_the_robot
```

They go through your home network as they are, because the page of the robot has
no encryption. Take a password that you use nowhere else.

Have your router always give the robot the same address.

## Two robots that have had the same name

If a robot has got the name that another one had on its MQTT page before, your
home does not guess which of the two it is after a start: an order could go to
the wrong one. It is clear again as soon as one of them answers at its address.
So write down the addresses of both, with the name and the password of the page
if it asks for them. If your home cannot find out by itself, it says so in its
log.

## Rooms

This rule cleans the kitchen every evening. `kitchen` is the room of your home,
and the robot goes to the room that has the same name on its map:

```yaml
automation:
  - alias: Kitchen in the evening
    triggers:
      - trigger: time
        at: "20:30"
    actions:
      - action: vacuum.clean_area
        target:
          entity_id: vacuum.robbie
        data:
          cleaning_area_id: kitchen
```

If a room has another name on the map, or several rooms there are one room of
your home, write it down:

```yaml
valetudo:
  rooms:
    kitchen: Küche
    upstairs:
      - Bath
      - Hall
```

Each room on the map is also something of its own in your home: `Robbie Clean
Kitchen`, say. A rule presses it:

```yaml
automation:
  - alias: Kitchen after lunch
    triggers:
      - trigger: time
        at: "14:00"
    actions:
      - action: button.press
        target:
          entity_id: button.robbie_clean_kitchen
```

It goes by the name of the room, also if the robot makes its map anew. If you
give the room another name on the map, it is another button.

Give each room a name of its own on the map before you use its button in a rule.
Without one, or with one that two rooms have, the button goes by the number of the
room, and the robot can give that to another room when it makes its map anew.

## What else a rule can ask for

- `vacuum.start`, `vacuum.pause`, `vacuum.stop`, `vacuum.return_to_base`,
  `vacuum.locate`, and `vacuum.set_fan_speed` with a `fan_speed`
- `valetudo.clean_rooms` with `rooms`, the names on the map of the robot. It can
  have `repeats` and `in_order` as well.
- `valetudo.clean_zone` with a `zone` as `[left, top, right, bottom]`, and
  `valetudo.go_to` with `x` and `y`, in centimetres on the map

`sudo cave-home devices` shows what your robot and everything that belongs to it
are called in a rule.
