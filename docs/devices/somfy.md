# Awnings, blinds and gates of Somfy

Your home speaks with the box from Somfy that you have already: a TaHoma, a
TaHoma Switch or a Connexoon. It does that inside the house, and nothing goes
through the internet. What opens and closes, and the sensors for the weather, are
in your home a moment after it has started, with the names they have in the app.
Lights, plugs, locks and heating behind the box are not in your home yet.

The very first TaHoma, the square one, and the Connectivity Kit cannot do this.
[Somfy's own page](https://github.com/Somfy-Developer/Somfy-TaHoma-Developer-Mode)
says which boxes can.

## The token

Your home shows the box a token, a long word that only the two of them know. You
make it in the TaHoma app:

1. Open the settings of your box in the app and look for its PIN, a number like
   `1234-5678-9012`.
2. Tap on the PIN seven times. The app then has a page about the developer mode.
3. Make a token on that page and copy it. The app shows it only once.

Give the box a fixed address in the settings of your router, so that your home
finds it again tomorrow.

## What to write

The token stands in `secrets.yaml`, next to `configuration.yaml`:

```yaml
# secrets.yaml
somfy_token: 0123456789abcdef0123
```

```yaml
somfy:
  host: 192.0.2.30
  token: !secret somfy_token
```

If something is to have another name in your home than in the app, say so. On the
left is the name in the app:

```yaml
somfy:
  host: 192.0.2.30
  token: !secret somfy_token
  devices:
    Store banne:
      name: Terrace awning
    Moteur 3:
      name: Balcony awning
      device_class: awning
```

| Field | What it is |
| ----- | ---------- |
| `host` | the address of the box |
| `port` | only if it is not 8443 |
| `token` | the token from the app |
| `devices` | the names in the app, each with a `name`, a `device_class` or `one_button` |

A `device_class` is for older motors of which the box does not know what they
move. Until you say what such a motor moves, your home takes it for a gate: "all
blinds down" leaves it alone, and your home asks before it closes everything. It
can be `awning`, `blind`, `curtain`, `door`,
`garage`, `gate`, `shade`, `shutter` or `window`. What the box itself calls a
garage door or a gate stays one.

**An awning on an older motor.** Such a motor only knows up and down, and an
awning comes in with "up". When you say that it moves an `awning`, your home turns
the two round: "close" brings it in. Try that on a calm day before you rely on a
rule. The motor does not say where it is, so nobody notices if it goes the wrong
way.

**A gate or a garage door with one button.** Some motors have a single button that
opens, stops and closes in turn, and they do not say which comes next. Your home
shows such a door and does not move it, and neither does a rule. If you want that
all the same, say so for this one door:

```yaml
somfy:
  host: 192.0.2.30
  token: !secret somfy_token
  devices:
    Portail:
      name: Driveway gate
      one_button: true
```

"Open" and "close" then both press the button. Your home does not know where the
gate is, so a rule that is to close it can open it. After a press, one in the app as
well, it waits half a minute before the next one, which would stop the gate half way.
There is no "stop": the button would start a gate that stands still already, and your
home does not know when it does.

## What is in your home then

| Behind the box | In your home |
| -------------- | ------------ |
| Awnings, blinds, shutters, screens, curtains, pergolas, windows, gates, garage doors | something that opens, closes and stops, and goes to a position if its motor can |
| Slats | they tilt, with a position of their own if the motor can |
| Positions you have saved, with the button "my" say, or for a gate that lets people through | a button for each |
| Sensors for wind, sun, rain, temperature, contacts at windows | what they measure, their battery and how well the box hears them |
| A motor that could not do what it was asked | a problem, with the reason |

**Motors that answer and motors that do not.** Newer motors, those with
io-homecontrol, tell the box where they are. Older ones, those with RTS, only
take orders. Your home does not guess where they are, and says that it does not
know.

**When a motor cannot.** If the wind protection holds an awning, or something is
in the way of a door, whoever has asked reads that at once. If it happens on the
way, there is a problem in your home that you can use in a rule.

**A blind and its slats at once.** A motor stops for the second of two orders. In a
rule, `overkiz.set_cover_position_and_tilt` with a `position` and a
`tilt_position` moves both together, if the blind can do that. If you give the two one
after the other, the slats turn when the blind has arrived.

**Quietly.** Some shutters can move slowly. In a rule, write `speed: slow` below the
`position`, or alone for `cover.open_cover` and `cover.close_cover`. One that cannot
moves as it always does.

**"Stop" on an older motor.** On the remote control of a motor with RTS, "stop" and
"my" are the same button: while the motor runs it stops, and while it stands still it
goes to the position you have saved with "my". "Stop" in your home can do the same.
Use it only while something moves.

**All at once.** The button for all blinds leaves gates and garage doors alone. A rule
of your own does not: `cover.close_cover` for `all`, or for a room, closes everything
that opens and closes there, a gate and a garage door as well. Write the names of the
blinds into such a rule.

## Bring the awning in when the wind rises

The wind sensor of Somfy brings an awning in by itself, without your home, and
that is how it should stay. This rule is there in addition, or if your wind is
measured by something else: put the name of your sensor in its place.

```yaml
automation:
  - id: awning_in_when_the_wind_rises
    alias: Bring the awning in when the wind rises
    mode: restart
    triggers:
      - trigger: numeric_state
        entity_id: sensor.roof_wind_speed
        above: 10
      - trigger: state
        entity_id: sensor.roof_wind_speed
        to: [unavailable, unknown]
        for: "00:05:00"
      - trigger: state
        entity_id: cover.terrace_awning
        to: opening
      - trigger: state
        entity_id: cover.terrace_awning
        to: open
        not_from: closing
      - trigger: state
        entity_id: cover.terrace_awning
        to: open
        for: "00:05:00"
      - trigger: state
        entity_id: cover.terrace_awning
        from: unavailable
      - trigger: homeassistant
        event: start
    conditions:
      - condition: or
        conditions:
          - condition: numeric_state
            entity_id: sensor.roof_wind_speed
            above: 10
          - condition: state
            entity_id: sensor.roof_wind_speed
            state: [unavailable, unknown]
            for: "00:05:00"
    actions:
      - action: cover.close_cover
        target:
          entity_id: cover.terrace_awning
```

The wind is in metres per second: 10 are 36 kilometres per hour. Which wind your
awning can stand is in its papers.

The awning comes in for five reasons:

- The wind rises above that.
- The sensor is silent for five minutes, because its battery is empty say. Nobody
  knows then how the wind blows.
- Somebody opens the awning while one of the two is so.
- It is still out after five minutes, because something was in its way say. Your
  home tries it again then, and not at once: it would push against whatever is
  there. For that, the motor has to say where it is.
- The box is back after it was away, or your home has just started, and one of the
  two is so already.

`mode: restart` is there for whoever opens the awning again just when it is coming
in: the rule then begins anew.

If the box itself does not answer, your home cannot move the awning at all. That is
why it looks at the wind again as soon as the box is back.

## If something does not work

`sudo cave-home check-config` says what is wrong in your settings. Everything else
is in the log:

- **The box does not take the token.** After a start, a box can refuse a good token
  for a while. If it has taken yours before, your home tries it again every half
  minute, and says after ten minutes that you need another one. Make a new one in the
  app then. From there on it is tried every five minutes and not more often, because
  the box listens to nobody for a while when it has seen a wrong token too often.
- **This is not the box your home knows.** Your home remembers the box it has met
  first and gives the token to no other. If you have replaced or reset the box, first
  write the names that the app has today into your settings, because the file also
  says which motor an old name meant. Then delete the file `somfy.json` in the data
  folder and start your home again.
- **Your box has nothing with a name from your settings.** Look for the name in the
  app, and write it as it stands there. If you change a name in the app later, your
  home still knows which motor you meant, and says what it is called now.
