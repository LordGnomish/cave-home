# The air in your rooms: AirGradient

Your home knows how fresh the air in a room is, and can say when it is time to open a
window. It asks a monitor of AirGradient in your own network, once a minute, and
nothing goes into the internet for that.

## What to write

```yaml
airgradient:
  - host: 192.0.2.50
    name: Bedroom
```

| Field | What it is |
| ----- | ---------- |
| `host` | the address of the monitor. Your router shows it. |
| `port` | if it has another one than 80 |
| `name` | what you call it, the room for example. Without it, it has the name of its model |
| `scan_interval` | how many seconds your home waits before it asks again; 60 without it |

Your home finds such a monitor by itself, if it introduces itself in your network:
`sudo cave-home found` shows the line to write, with its address.

Give the monitor a fixed address in your router, so that it is still there next month.

## What is in your home

For a monitor called Bedroom:

| | |
| --- | --- |
| `sensor.bedroom_air` | `good`, `fair`, `sensitive`, `poor`, `very_poor` or `hazardous`. Its attribute `advice` is a sentence for the family in the language of your home |
| `sensor.bedroom_carbon_dioxide` | what people breathe out, and what makes a closed room stuffy |
| `sensor.bedroom_temperature`, `sensor.bedroom_humidity` | |
| `sensor.bedroom_pm1`, `sensor.bedroom_pm2_5`, `sensor.bedroom_pm10`, `sensor.bedroom_pm0_3` | dust, from the smallest that counts to the largest |
| `sensor.bedroom_voc_index`, `sensor.bedroom_nox_index` | vapours and exhaust, compared with what is usual in the room: 100 and 1 |
| `sensor.bedroom_battery_percentage` | for a monitor with a battery |

A model has only some of them. The names are those that Home Assistant gives in
English. In a German or a Turkish home they are in that language:
`sudo cave-home devices` shows what they are.

**The word for the air goes by the carbon dioxide alone**: `fair` begins at 800 parts
in a million, `sensitive` at 1,000, `poor` at 1,400, `very_poor` at 2,000 and
`hazardous` at 5,000. Dust is not a part of it, because an open window helps against
stale air, and lets dust in when there is smoke outside. So `good` does not say that the
air is clean. A monitor that has not answered for three minutes is not available: that is
no good air.

## Say when it is time to open a window

```yaml
automation:
  - id: open_a_window
    alias: Say when it is time to open a window
    triggers:
      - trigger: numeric_state
        entity_id: sensor.bedroom_carbon_dioxide
        above: 1400
        for: "00:05:00"
    actions:
      - action: notify.family
        data:
          message: "Bedroom: {{ state_attr('sensor.bedroom_air', 'advice') }}"
```

It is said once, and again when the air has been better in between, or the monitor was
away for more than three minutes: nobody knows what it was then. Air that is bad already
when your home starts is told to nobody. To hear of it too, add the trigger
`homeassistant` with `event: start`, and the same limit as a condition, as in [the rule
for the awning](weather-station.md#bring-the-awning-in-when-the-wind-rises).

For a room without a window write into `message` what helps there. Nobody is told without
such a rule. For messages to your phones there is [`notifications.yaml`](README.md).

## If something does not work

- **The log says that the monitor does not answer.** Look whether it has power and is in
  your Wi-Fi, and whether `http://` with its address and `/measures/current` or
  `/api/v1/measures` behind it shows something in a browser.
- **"No AirGradient monitor that your home understands".** Something else has this
  address, or the software of the monitor is older than this interface.

What can be set in a monitor, its lights and its display for example, stays in the page
of AirGradient. Your home only reads.
