# Warnings of the weather, in Germany

The German weather service, Deutscher Wetterdienst, warns of storms, heavy rain,
ice and heat. Your home can go by that: the awning goes in before the storm, also
when nobody is there.

**Your home asks nobody before you write this**, in `configuration.yaml`, in the
data folder of your home:

```yaml
dwd_weather_warnings:
  region_identifier: Zwiesel
```

`region_identifier` is the name of your town or district, of a lake or of a part
of the coast. Several places in Germany have the same name. Then write the number
of yours, which is in the list
[Warncell-IDs](https://www.dwd.de/DE/leistungen/opendata/hilfe.html) of the
weather service. For more than one region, write them as a list:

```yaml
dwd_weather_warnings:
  - region_identifier: 809276148
  - region_identifier: Forggensee
```

The weather service wants no name and no registration. It hears the region that
you have written, that a cave-home asks, and the address of your connection, as
with everything on the internet. Your home asks every quarter of an hour.

## What your home knows then

Two sensors for each region, with the name of the region in front. For `Stadt
Zwiesel` they are

| Sensor | |
| ------ | --- |
| `sensor.stadt_zwiesel_current_warning_level` | the highest level of the warnings that there are now, also when what they are about begins a little later |
| `sensor.stadt_zwiesel_advance_warning_level` | the same for a first word about severe weather that may come in the next days |

In a home in German they end with `_aktuelle_warnstufe` and `_vorab_warnstufe`,
and in Turkish with `_gecerli_uyari_duzeyi` and `_on_uyari_duzeyi`.

| Level | |
| ----- | --- |
| 0 | no warning |
| 1 | weather warning |
| 2 | marked weather warning |
| 3 | severe weather warning |
| 4 | extreme weather warning |

The sensors also say what the warnings are about. `warning_1_headline`,
`warning_1_description` and `warning_1_instruction` are the words of the weather
service, in German. `level_name` and `warning_1_about` say in a few words, in the
language of your home, how high the level is and what the first warning is about.

Some warnings hold only above a height, in the mountains say. The level does not
know that, and the description says it.

`levels` has the highest level for each kind of weather: `WIND`, `RAIN`, `HAIL`,
`THUNDERSTORM`, `SNOWFALL`, `SNOWDRIFT`, `FOG`, `FROST`, `SLIPPERINESS`, `THAW`,
`HEAT`, `UV` and some more. An awning goes in for wind, hail and snow, and not for
frost.

## The awning goes in

```yaml
automation:
  - alias: The awning goes in before the storm
    triggers:
      - trigger: state
        entity_id: sensor.stadt_zwiesel_current_warning_level
      - trigger: state
        entity_id: cover.terrace_awning
        to: open
      - trigger: homeassistant
        event: start
    conditions:
      - condition: template
        value_template: >-
          {% set levels = state_attr('sensor.stadt_zwiesel_current_warning_level', 'levels') or {} %}
          {{ levels.get('WIND', 0) >= 2 or levels.get('HAIL', 0) >= 2 }}
    actions:
      - action: cover.close_cover
        target:
          entity_id: cover.terrace_awning
```

`cover.close_cover` brings an awning in. Try it once and watch, before you go by
it.

**This is a help in the house, and no more.** The internet can be away, and a gust
can come without a warning. Keep the wind sensor of the awning, which brings it in
by itself, and for your own safety listen to the authorities.

## If something is missing

- `unavailable` means that your home has not heard from the weather service for
  three quarters of an hour. It does not mean that there is no warning.
- There are no sensors: the log of your home says why,
  `sudo journalctl -u cave-home`. The name may be another one in the list, or
  there may be several places with it.
- When you take the section out, your home asks nobody any more, and forgets the
  sensors at its next start.

Source of the warnings: Deutscher Wetterdienst, [CC BY
4.0](https://creativecommons.org/licenses/by/4.0/).
