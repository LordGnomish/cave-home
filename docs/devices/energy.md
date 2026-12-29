# The energy of your home

How much comes from the roof, how much from the grid, how much the car takes,
and what is left for the rest of the house: your home works that out from
sensors it has already, of an inverter, a meter or a wallbox, whoever made them.
[Inverters, batteries and wallboxes](solar.md) have a page of their own.

```yaml
sunspec:
  host: 192.0.2.10

evcc:
  host: 192.0.2.11

energy:
  grid:
    power: sensor.meter_power
    energy_from: sensor.meter_energy_consumed
    energy_to: sensor.meter_energy_produced
  roofs:
    - power: sensor.roof_ac_power
      energy: sensor.roof_total_energy
  batteries:
    - power: sensor.home_battery_power
      energy_from: sensor.home_energy_from_the_battery
      energy_to: sensor.home_energy_into_the_battery
  cars:
    - power: sensor.garage_charging_power
      energy: sensor.garage_total_energy
```

`cave-home devices` shows what your sensors are called. Everything can be left
out but the `power` of a part that stands there.

| Part | Field | What it is |
| ---- | ----- | ---------- |
| `grid` | `power` | what comes from the grid at the moment, below 0 what goes there |
| | `inverted` | `true` if your meter counts the other way around |
| | `energy_from`, `energy_to` | the counters for what came from the grid, and for what went there |
| `roofs` | `power`, `energy` | what the inverter gives at the moment, and the counter for all it has given |
| `batteries` | `power` | what the battery gives, below 0 what it takes; `inverted` is there as well |
| | `energy_from`, `energy_to` | the counters for what came out of it, and for what went into it |
| | `behind` | if the battery hangs at the inverter of a roof: the `power` of that roof |
| `cars` | `power`, `energy` | what the wallbox takes at the moment, and its counter |

## What you get

So they are called in a home that speaks English. With another `language` in the
section `homeassistant` they get names in that one, and `cave-home devices`
shows yours.

- `sensor.solar_power`, `sensor.grid_power`, `sensor.battery_power` and
  `sensor.car_charging_power`
- `sensor.rest_of_the_home_power`: what everything else takes
- `sensor.solar_power_to_spare`: what goes to the grid and does not come out of a
  battery
- the kilowatt-hours of the day, `sensor.solar_energy_today` and
  `sensor.rest_of_the_home_today` among them. They begin at midnight and are
  still there after a restart.

If one of the parts says nothing, the sum is unknown, and its attribute
`missing` names the part. Your home does not guess. If more goes out of the
house than comes in, it is unknown as well: a part of the roof is not named, or
a meter counts the other way around, and `inverted: true` puts that right.

## On the page of your home

"Energy" at the top of the page leads to today, this week and this month: what
your home has used and how much of that did not come from the grid, what the roof
has made, what came from the grid and went there, the battery and the car. A
column for each hour or each day says where it came from, sun, battery or grid.
The numbers are the ones you would see in Home Assistant with the same meters, but
for [a few things](../adr/ADR-040-otherwise-than-home-assistant.md) that are
otherwise on purpose.

It needs the counters, `energy` and `energy_from` and `energy_to`, and a home that
[remembers](history.md) them. If it comes to know one of them within the week or
the month, all of them count from then on, and the page says since when. A new
battery that begins at 0 cuts nothing, and neither does the car.

If a part says nothing any more by day, the page names it with the hour, and adds
nothing up after that. An inverter that is away every night is asleep. The meter at
the grid never is: what you take meanwhile is there when it speaks again.

A part without a counter is named there, and so is one whose sensor does not say that it counts:
its `state_class` has to be `total` or `total_increasing`. Without the grid, the
roof or the battery nobody can say what your home has used.

## The washing machine runs on sun

Take the names that the sensor and the switch have in your home.

```yaml
automation:
  - alias: "The washing machine runs on sun"
    triggers:
      - trigger: numeric_state
        entity_id: sensor.solar_power_to_spare
        above: 1500
        for:
          minutes: 10
    actions:
      - action: switch.turn_on
        target:
          entity_id: switch.washing_machine
```

## What is not possible yet

- Another day, week or month than the one it is now.
- Prices, and rules that wait for the cheapest hour.
- Other devices that are measured one by one, a heat pump say: they are in the
  rest of the home.
