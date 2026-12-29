# Inverters, batteries, wallboxes and the forecast

What the roof gives, in your home. Four sections of `configuration.yaml`, and
each works without the others. When they are there, the page about the
[energy of your home](energy.md) says how it works out what the house takes.

## Inverters and meters with SunSpec

Many inverters speak SunSpec over the network, among them those of Fronius,
SMA, SolarEdge and Kostal. Switch it on in the settings of the inverter: it is
called `Modbus TCP`, sometimes `Modbus` or `SunSpec`.

Your hub finds an inverter of SolarEdge by itself once that is on:
`sudo cave-home found` shows the line to write for it. For the others, look up the
address yourself.

| Maker | `port` | `units` | In the settings of the inverter |
| ----- | ------ | ------- | ------------------------------- |
| [Fronius](https://manuals.fronius.com/html/4204102649/en-US.html) | `502` | `1`, and `200` for its Smart Meter, if nobody has changed it; `240` on older inverters | `Modbus` is on, over `TCP` |
| [SMA](https://files.sma.de/downloads/SunSpecModbus-TI-en-11.pdf) | `502` | `126`, if nobody has changed it | |
| [Kostal Plenticore](https://documents.kostal.com/PLENTICORE-G3/BA/en-GB/473015051.html) | `1502` | `71`, if nobody has changed it | the order of the bytes is `big-endian (ABCD) Sunspec` |
| most others | `502`, or `1502` | `1` | |

```yaml
sunspec:
  - host: 192.0.2.10
    units: [1, 200]
```

| Field | What it is |
| ----- | ---------- |
| `host` | the address of the inverter |
| `port` | `502` if you leave it out; some makers have `1502` |
| `units` | the numbers of the devices behind that address, `1` if you leave it out. A meter that is connected to the inverter often has a number of its own; it is in the manual, `200` say |
| `scan_interval` | how many seconds are between two questions, `10` if you leave it out |

An inverter with one address needs no list: `sunspec:` with `host:` below it is
enough. An address stands there once, with all its `units`. Whoever has no
inverter any more takes the line `sunspec:` out as well.

A battery that is connected to a Fronius needs nothing more. It shows up with
what it gives and takes, and with two counters: one for what came out of it, and
one for what went into it. The section `energy` takes these three, with `behind`
naming the power of the inverter.

At night many inverters are gone from the network. They are `sleeping`
then, with 0 W, and that is no fault. Your home knows when it is night if
`latitude` and `longitude` stand in the section `homeassistant`.

## Wallboxes and cars with evcc

[evcc](https://evcc.io) charges cars with the sun. If it runs somewhere in your
house, your home has its meters and its charge points, and can set the mode, the
charge limit and the currents.

```yaml
evcc:
  host: 192.0.2.11
```

`port` is `7070` if you leave it out.

A car that should always get a little, sun or not: a newer evcc has that as a
switch next to the mode, `Always charge` with `off`, `on` and `once`. Your home
shows it as soon as your evcc has it. In an older one it is the mode `minpv`.

## Microinverters behind an OpenDTU

```yaml
opendtu:
  host: 192.0.2.12
  password: !secret opendtu
```

```yaml
# secrets.yaml
opendtu: the password of its page
```

With the password your home can also set how much an inverter may give at most.
The inverter forgets that in the night. OpenDTU has changed how the limit is
set in its version 25.9.11, and this has not been tried with a newer one: if it
does not take a limit, your home says so. Without the password your home reads
only, as long as OpenDTU lets everybody look. `port` is `80`, and
`scan_interval` is `10`. More than one OpenDTU is a list, as above.

## What the roofs will make

```yaml
homeassistant:
  latitude: 48.2203
  longitude: 16.3561

solar_forecast:
  roofs:
    - name: South
      modules_power: 6200
      declination: 30
      azimuth: 180
  clouds:
    today: sensor.clouds_today
    tomorrow: sensor.clouds_tomorrow
  production: sensor.roof_total_energy
```

| Field | What it is |
| ----- | ---------- |
| `modules_power` | the power of all panels on that roof in watts, as it says on them |
| `declination` | how steep they are: `0` lies flat, `90` stands upright |
| `azimuth` | where they look: `0` north, `90` east, `180` south, `270` west |
| `efficiency` | how much of it reaches the house, `0.86` if you leave it out |
| `clouds` | sensors that say how much of the sky is covered, in percent, for the whole day |
| `production` | the counter of the inverter, or a list of several: what really came stands next to the forecast then |

Your home works this out by itself and asks nobody on the internet. That is why
it does not know about clouds: without the two sensors, the forecast is that of
a clear sky, and a real day brings less.

## What a rule can do with it

`cave-home devices` shows what everything is called in your home. A new device
gets its names in the language of your home.

```yaml
automation:
  - alias: "Charge fast at night"
    triggers:
      - trigger: time
        at: "23:00:00"
    actions:
      - action: select.select_option
        target:
          entity_id: select.garage_mode
        data:
          option: now
```

## What is not possible yet

- Inverters with a cable for data (RS485) instead of the network.
- Setting anything at an inverter with SunSpec. Your home only reads there.
- The charging plans and the tariffs of evcc.
- Devices that take encrypted connections only (`https`).
- A forecast that knows about shadows, or gets the weather by itself.
