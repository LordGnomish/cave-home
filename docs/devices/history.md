# What your home remembers

When was the front door opened, how warm was it last night, how much water did
the washing machine take this month: your home can write down what happens, on
the computer it runs on and nowhere else. It does so only if you want it to:

```yaml
recorder:
```

`history:` does the same. Without one of the two nothing is written down.

## Where you see it

Open a device on the page of your home. Below what can be set is its last day,
with the last week and the last month one tap away:

- a line for what is measured: temperature, power, humidity. Around an average
  there is a shade from the smallest to the largest number.
- a bar for what is on or off, open or closed. A block is on, a line is off, and
  dots are a time about which nothing is known. For a week and a month there is a
  column for each day instead: how long it was on.
- a column for each hour or day for a meter: how much it has counted.

"In numbers" opens the same as a table. It says from when until when a door was
open, and for what goes on and off all day how often and how long in each hour.

A week is today and the six days before, a month today and the 29 days before.
Everybody who signs in to the page of your home sees this. A sensor that says
words has no history there, and neither has a scene or a camera.

## For how long

| What | How long |
| ---- | -------- |
| every change of every device | 10 days |
| the average of each five minutes, with the smallest and the largest number | 60 days |
| the average of each hour, and when something was on or off, open or closed | 10 years |

```yaml
recorder:
  purge_keep_days: 30
  commit_interval: 10
```

| Field | What it is |
| ----- | ---------- |
| `purge_keep_days` | for how many days every change is kept, 10 unless you say otherwise |
| `commit_interval` | how many seconds may be missing after a power cut, 1 unless you say otherwise; with more your home writes less often, and an SD card lives longer |
| `include`, `exclude` | what is written down and what is not, below |

The days are those of the time zone of your home, `time_zone` in `homeassistant:`.

## What is written down

What your devices say: on and off, temperatures, meters. Of some it is more than
that: how bright a lamp is, how far a blind is open, what a thermostat is set to
and what it measures, how full a battery is.

A meter that says kWh one day and has said Wh before goes on in Wh, and so does
everything that is measured: the first unit stays.

Leave something out:

```yaml
recorder:
  exclude:
    domains: camera
    entities:
      - binary_sensor.bedroom_motion
    entity_globs:
      - sensor.*_signal
```

Or choose what you want:

```yaml
recorder:
  include:
    domains: [light, cover, climate]
    entity_globs: sensor.*_temperature
  exclude:
    entities: light.bedroom
```

`domains` is the part of a name before the point, `entities` are whole names, and
in `entity_globs` a `*` stands for anything. With both lists they decide together
as in Home Assistant: a whole name counts more than a pattern, and a pattern more
than a `domains`. `sudo cave-home devices` shows the names.

## What is never written down

Whatever stands in the lists:

- where people are: `person`, `device_tracker` and `zone`
- what says in another way who is at home: a sensor of the class `presence`, which
  is `on` while somebody or their phone is there, whatever says `not_home`, and a
  group with one of all these in it
- who was let in at a door that knows them, and when: `event.front_door_access` for
  example
- when somebody got a message: `notify`
- a text that is a password: a `text` or an `input_text` with the `mode`
  `password`. If a text becomes one later, what was written down about it before
  goes as well. One that is no password any more has a history again after the
  next start of your home.

A sensor for motion, for somebody in a room (`occupancy`) or for a door says
something about people, too. Leave it out if nobody should read that later.

## How much room it takes

A home with 200 sensors that each say something new every minute takes about 1.3
million bytes a day for every change, and 0.4 million for the averages. Most homes
have less. After ten years that is about 300 million bytes.

It never takes more than two billion bytes: before that the oldest goes. And 100
million bytes of the disk stay free for the rest of your home. If there is no room
left, your home goes on without writing anything down, and the log says so.

It is all in the folder `history` in `/var/lib/cave-home`, for the user your home
runs as only.

## Take something out

Stop your home, take everything about a device out, and start your home again.
This cannot be undone.

```sh
sudo systemctl stop cave-home
sudo cave-home history remove binary_sensor.bedroom_motion
sudo systemctl start cave-home
```

[Copies of your home](../backup.md) from before still have it, until they are
removed.

If the device is still there, it begins anew, unless you leave it out as above. A
device that you remove from your home keeps its history until you do this, or
until it is too old.

If a new lamp comes in the place of an old one, its history can go on:

```sh
sudo cave-home history rename light.old_lamp light.new_lamp
```

Another name on the page of your home changes nothing here: what a device is
called in your rules stays the same.

If you want nothing of it any more, take `recorder:` out of the settings and remove
the folder `history`.
