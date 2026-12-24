# The garden: OpenSprinkler

Your home opens and closes the valves in your garden, shows what runs and for
how long, and waters by your rules. It speaks to the controller itself, in your
own network and without a cloud. The controller needs firmware 2.1.9 or a newer
one.

## What to write

```yaml
opensprinkler:
  host: 192.0.2.30
  password: !secret garden_password
```

```yaml
# secrets.yaml
garden_password: what you have chosen
```

The password is the one you type in the app of the controller. Choose one that
you use nowhere else.

| Field | What it is |
| ----- | ---------- |
| `host` | the address of the controller |
| `port` | if you have changed it; otherwise 80 |
| `password` | leave it out only if your controller is set to ask for none |
| `name` | what you call the garden, if not as in the controller |
| `stations` | other names for some stations, by their number |
| `volume_unit` | `L` or `gal`: what the pulse rate of your water meter counts; otherwise `L` |

With two controllers, each of them begins with a dash:

```yaml
opensprinkler:
  - host: 192.0.2.30
    password: !secret garden_password
    name: Garden
    stations:
      - station: 1
        name: Lawn
      - station: 3
        name: Roses
  - host: 192.0.2.31
    port: 8080
    password: !secret garden_password
    name: Greenhouse
    volume_unit: gal
```

## What is in your home

For a garden called Garden, with a station called Lawn and a programme called
Morning:

| | |
| --- | --- |
| `valve.lawn` | opens and closes the station, and says how many minutes are left |
| `number.lawn_duration` | how many minutes it runs when you open it; 10 at first |
| `switch.program_morning` | whether the programme runs by itself |
| `button.start_program_morning` | starts it now, and ends what runs |
| `sensor.garden_running_program` | its name, `manual`, `once` or `idle`, with the minutes that are left |
| `sensor.garden_last_watering` | when water ran last, where and for how long |
| `sensor.garden_watering_level` | how much of the time in the programmes it waters, after the weather |
| `number.garden_rain_delay` | for how many hours the programmes wait |
| `switch.garden_watering` | whether the controller waters at all |
| `button.garden_stop_everything` | closes every station |
| `binary_sensor.garden_paused` | whether it is held for a while |
| `binary_sensor.garden_rain`, `binary_sensor.garden_soil` | on when it is wet |
| `sensor.garden_water_flow`, `sensor.garden_water_used_today` | with a water meter |

A station may have to wait for its turn while others run. Its valve is closed
then, `waiting` is true, and it opens later by itself. Close the valve or stop
everything if you do not want that any more.

If the controller opens several stations together through one of them, closing any
that is open closes that one, and with it all that it holds open.

A station that is switched off in the controller is not there. One for a pump
only shows how it is: the controller starts the pump with the others. If you give
a programme another name in the controller, it is a new one in your home, and your
rules need the new name.

Water never runs for ever: every station is opened with its time, 18 hours at
most, and the controller closes it by itself, also while your home is switched
off.

## Rules

Your home can do three things that no switch has: run a station for some minutes,
stop everything, and hold the garden for a while. A rain delay can be set in the
same way.

Water the lawn when the sun rises, if it is dry, and stop when it rains. For the
sun, your home has to know where it is:

```yaml
homeassistant:
  latitude: 48.21
  longitude: 16.37
  time_zone: Europe/Vienna

opensprinkler:
  host: 192.0.2.30
  password: !secret garden_password

automation:
  - alias: Water the lawn
    triggers:
      - trigger: sun
        event: sunrise
    conditions:
      - condition: state
        entity_id: binary_sensor.garden_rain
        state: "off"
      - condition: numeric_state
        entity_id: number.garden_rain_delay
        below: 1
    actions:
      - action: opensprinkler.run_station
        target:
          entity_id: valve.lawn
        data:
          minutes: 15

  - alias: Stop in the rain
    triggers:
      - trigger: state
        entity_id: binary_sensor.garden_rain
        to: "on"
    actions:
      - action: opensprinkler.stop_all
        target:
          entity_id: switch.garden_watering
      - action: opensprinkler.set_rain_delay
        target:
          entity_id: switch.garden_watering
        data:
          hours: 24
```

`opensprinkler.pause` holds the garden for some `minutes`, and 0 lets it go on.
It needs firmware 2.2.1(1) or a newer one.

### Water on the floor

A sensor for water, whoever has made it, closes a valve. Write the names that the
two have in your home:

```yaml
automation:
  - alias: Water on the floor
    triggers:
      - trigger: state
        entity_id: binary_sensor.laundry_floor
        to: "on"
    actions:
      - action: valve.close_valve
        target:
          entity_id: valve.lawn
```

With a water meter, your home can also tell that water runs although nothing is
open: a pipe that leaks, or a valve that has not closed. Here it closes the tap
for the whole house:

```yaml
opensprinkler:
  host: 192.0.2.30
  password: !secret garden_password

automation:
  - alias: Water runs and nothing is open
    triggers:
      - trigger: numeric_state
        entity_id: sensor.garden_water_flow
        above: 0
        for: "00:05:00"
      - trigger: state
        entity_id: sensor.garden_running_program
        to: idle
        for: "00:05:00"
    conditions:
      - condition: numeric_state
        entity_id: sensor.garden_water_flow
        above: 0
      - condition: state
        entity_id: sensor.garden_running_program
        state: idle
    actions:
      - action: switch.turn_off
        target:
          entity_id: switch.main_tap
```
