# The weather in your garden: Ecowitt

Your home knows how warm it is outside, how the wind blows, how much rain has
fallen and how wet the soil is, from a weather station in your garden. The station
sends that to your home itself. Nothing of it goes into the internet, unless you
have set the station up for that as well.

It works with the gateways and stations of Ecowitt that can send to an address of
your own ("Customized"), and with those that are sold under other names and have
that field.

## What to write

```yaml
ecowitt:
```

That is enough. Without it nobody can send any weather to your home. If you would
rather have the name of your garden in front of everything than that of the model:

```yaml
ecowitt:
  name: Garden
```

## What to type into the station

At the next start your home writes a file, `weather-station.txt`, into its data
folder:

```sh
sudo cat /var/lib/cave-home/weather-station.txt
```

It says what to type in, and where: in the app of the station or on its page in
your network, under *Weather Services*, *Customized*.

| Field | What to type |
| ----- | ------------ |
| Protocol | `Ecowitt`, and not `Wunderground` |
| Server | the address with which you open the page of your home, without the port |
| Path | the long one from the file |
| Port | 8123, unless your page has another one |
| Interval | 60 seconds; 10 minutes at most |

After a minute everything that the station measures is in your home.

**The path is like a password.** Your home has made it up, and nobody can guess it.
The station sends it without encryption, because it knows none, also if your page
is encrypted. Whoever reads along in your network could tell your home a wrong
weather with it, and nothing else. If you want a new one, delete the file, start
your home again, and type the new path into the station.

With `https_only: true` this path is the one address that still takes something without
encryption: a station cannot do otherwise. It is there only as long as `ecowitt:` stands
in your settings.

## What is in your home

For a station called Garden:

| | |
| --- | --- |
| `sensor.garden_outdoor_temperature`, `sensor.garden_feels_like_temperature` | how warm it is, and how warm it feels |
| `sensor.garden_humidity`, `sensor.garden_dewpoint` | how damp it is, and when dew falls |
| `sensor.garden_wind_speed`, `sensor.garden_wind_gust`, `sensor.garden_wind_direction` | the wind, in kilometres per hour |
| `sensor.garden_rain_rate`, `sensor.garden_daily_rain` and others | how much rain falls, and how much there was today, in millimetres |
| `sensor.garden_solar_radiation`, `sensor.garden_uv_index` | the sun |
| `sensor.garden_relative_pressure` | the pressure of the air |
| `sensor.garden_soil_moisture_1` and so on | how wet the soil is at each probe, in percent |
| `sensor.garden_indoor_temperature`, `sensor.garden_temperature_1` and so on | what the gateway and further sensors measure indoors |
| `sensor.garden_wh90_battery` and others | the batteries, in volts or percent; or `binary_sensor`, which is on when one is low |

A station with a rain sensor without moving parts has names with *piezo* in them,
`sensor.garden_rain_rate_piezo` for example. The names are those that Home Assistant
gives in English. In a German or a Turkish home they are in that language:
`sudo cave-home devices` shows what they are.

**A station that says nothing for eleven minutes is not available**, and neither is
one of its sensors that the station has not heard for so long. It does not count as
calm and dry then: nobody knows.

## Bring the awning in when the wind rises

```yaml
automation:
  - id: awning_in_when_it_is_windy
    alias: Bring the awning in when it is windy or wet
    triggers:
      - trigger: numeric_state
        entity_id: sensor.garden_wind_gust
        above: 35
      - trigger: numeric_state
        entity_id: sensor.garden_rain_rate
        above: 0
      - trigger: state
        entity_id: [sensor.garden_wind_gust, sensor.garden_rain_rate]
        to: [unavailable, unknown]
      - trigger: state
        entity_id: cover.terrace_awning
        to: open
      - trigger: homeassistant
        event: start
    conditions:
      - condition: not
        conditions:
          - condition: and
            conditions:
              - condition: numeric_state
                entity_id: sensor.garden_wind_gust
                below: 35.1
              - condition: numeric_state
                entity_id: sensor.garden_rain_rate
                below: 0.1
    actions:
      - action: cover.close_cover
        target:
          entity_id: cover.terrace_awning
```

Which wind your awning can stand is in its papers. The condition says it the other
way round: the awning stays out only as long as somebody knows that it is calm and
dry. So it also comes in when the station is silent, or when somebody opens it while
it is. Keep the `and` in it: `not` alone would wait until it is windy and wet at once.

A wind sensor that belongs to the awning itself is quicker than a station that sends
once a minute. Leave it switched on. With a motor of Somfy, [the rule on that
page](somfy.md#bring-the-awning-in-when-the-wind-rises) knows more: what to do when
the motor does not answer.

## Water only when it has not rained

```yaml
automation:
  - id: lawn_in_the_morning
    alias: Water the lawn in the morning if it is dry
    triggers:
      - trigger: time
        at: "06:00:00"
    conditions:
      - condition: numeric_state
        entity_id: sensor.garden_soil_moisture_1
        below: 40
      - condition: numeric_state
        entity_id: sensor.garden_daily_rain
        below: 2
    actions:
      - action: valve.open_valve
        target:
          entity_id: valve.lawn
  - id: no_water_in_the_rain
    alias: Close the valve when it rains
    triggers:
      - trigger: numeric_state
        entity_id: sensor.garden_rain_rate
        above: 0
    actions:
      - action: valve.close_valve
        target:
          entity_id: valve.lawn
```

If nobody knows how wet it is, the lawn is not watered. An empty battery in summer is
bad for the lawn, so have your home tell you when `sensor.garden_soil_moisture_1`
is `unavailable`.

## If something does not work

- **Nothing arrives.** The log of your home says when the station has said something
  for the first time. Look at the address and the port, and whether the path is the
  one in the file, with one `/` in front of it and not two. Look at the protocol too:
  with `Wunderground` nothing arrives, and the log says that something else has come.
- **"Something that is no message of an Ecowitt station".** The protocol is another
  one. Choose `Ecowitt`.
- **The station is new.** It has a key of its own, and is another station for your
  home. There is room for eight. When all places are taken, the one that has been
  silent for longest, three days at least, gives its place to the new one. You do not
  have to remove it yourself. Its names come back with it.
