# Where the part for weather stations comes from

`src/ecowitt/` was written anew after these were read, on 2026-12-24. Tests compare it
with their answers.

| Source | Licence | What for |
|---|---|---|
| [Home Assistant 2026.12.3](https://pypi.org/project/homeassistant/2026.12.3/), `components/ecowitt` | Apache-2.0 | which entities there are, their classes and units, and when they are not available |
| [`aioecowitt` 2026.6.0](https://pypi.org/project/aioecowitt/2026.6.0/) | Apache-2.0 | the fields of a message and their English names (`sensor.py`), what is worked out from them (`calc.py`) |
| [`meteocalc` 1.1.0](https://pypi.org/project/meteocalc/1.1.0/) | MIT | the formulas for wind, heat and dew that `aioecowitt` asks: those of the National Weather Service of the USA for [wind](https://www.weather.gov/safety/cold-wind-chill-chart) and [heat](https://www.wpc.ncep.noaa.gov/html/heatindex_equation.shtml), and that of Arden Buck |

The first three messages in `tests/ecowitt/answers.json` are those that `aioecowitt`
has in `tests/test_calc.py`, with other keys. The others are made up by
`tests/tools/ecowitt.py`, which has asked the original for all the answers.

## Otherwise than in the original

- One value that nobody can read, or that is missing, is unknown. The original refuses
  the whole message.
- What Home Assistant converts itself (`vpd`) has one place behind the point here, like
  everything else.
- Wind, rain, light and other things that cannot be below 0 are unknown then.
- There are at most eight stations. One that is silent for three days gives its place
  to a new one that needs it.
