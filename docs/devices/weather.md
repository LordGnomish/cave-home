# The weather outside

Your home can know the weather outside, and what is to come in the next days:
your rules can close the skylight before the rain. It asks the Norwegian
Meteorological Institute, MET Norway, which has forecasts for every place on
earth.

**Your home asks nobody before you write this**, in `configuration.yaml`, in the
data folder of your home:

```text
homeassistant:
  latitude: 59.91
  longitude: 10.75

weather:
  service: met.no
  contact: YOUR MAIL ADDRESS
```

| Field | |
| ----- | --- |
| `service` | who is asked. There is only `met.no`. |
| `contact` | your own mail address, or a page that says how to reach you. MET Norway wants to be able to write to whoever asks, if something goes wrong. An address that is only an example is refused. |

Read [the terms of MET Norway](https://api.met.no/doc/TermsOfService) first. With
this section you say that you accept them.

## What leaves your house

- Where your home is, rounded to about a kilometre, and its height above the sea,
  rounded to 50 metres, if `elevation` stands in `homeassistant:`.
- What stands behind `contact`, and that a cave-home asks.
- The address of your connection, as with everything on the internet.

MET Norway writes that its logs keep what was asked for and from which address.
Your home asks every one to three hours.

## In your rules

The weather is `weather.home`. Its state is a word such as `sunny`, `cloudy` or
`rainy`, and it knows the temperature, the wind and more. The action
`weather.get_forecasts` answers with the coming hours or days.

```yaml
automation:
  - alias: Close the skylight
    triggers:
      - trigger: state
        entity_id: weather.home
        to: [rainy, pouring]
    actions:
      - action: cover.close_cover
        target:
          entity_id: cover.skylight
```

Without the internet your home goes by the last forecast, which reaches ten days
into the future. `last_answer` says when the last answer came.

## If something is missing

- `sudo cave-home check-config` says what is wrong in `configuration.yaml`.
- The log of your home says why there is no forecast:
  `sudo journalctl -u cave-home`.
- When you take the section out, your home asks nobody any more, and forgets
  `weather.home` and the forecast at its next start.
