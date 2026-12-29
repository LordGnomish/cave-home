# Light strips with WLED

For light strips and lamps with [WLED](https://kno.wled.ge). Write where they are,
and nothing else: a strip says itself what it is called, which parts it has and
what it can show.

```yaml
wled:
  - 192.0.2.30
  - 192.0.2.31
```

You need not write it yourself: "New devices" at the end of the page of your home has
an "Add" button for each strip that your hub has found, and the strip is in your home a
moment later ([more about that](../finding-devices.md#on-the-page-of-your-home)).

`sudo cave-home found` shows the strips that are not in your home yet, each with
the line to write. In that line a name stands behind `wled`, so that there can be
one for each strip.

Most routers have a setting that keeps the address of a device the same. It has
to stay the same: your home does not follow a strip that has moved.

## What you get

This is what a strip has that you call "Shelf" in its app:

| Name | What it is |
| ---- | ---------- |
| `light.shelf` | the strip |
| `select.shelf_color_palette` | the colors that an effect is made of |
| `number.shelf_speed` | how fast the effect is, from 0 to 255 |
| `number.shelf_intensity` | how much there is of it, from 0 to 255 |
| `select.shelf_preset` | the looks you have saved in the app, if there are any |
| `select.shelf_playlist` | the playlists you have saved there, if there are any |
| `switch.shelf_nightlight` | the light that fades away; how long it takes is a setting in the app |

Where you have divided the strip into several parts, each part is a light with a
palette, a speed and an intensity of its own, and `light.shelf_main` is the whole
strip. `sudo cave-home devices` shows what yours are called.

## In a rule

Every evening the shelf becomes a quiet fire, within three seconds:

```yaml
wled:
  - 192.0.2.30

automation:
  - alias: The shelf in the evening
    triggers:
      - trigger: time
        at: "19:30"
    actions:
      - action: wled.effect
        target:
          entity_id: light.shelf
        data:
          effect: Candle
          palette: Fire
          speed: 60
      - action: light.turn_on
        target:
          entity_id: light.shelf
        data:
          brightness_pct: 40
          transition: 3
```

`wled.effect` takes an `effect`, a `palette`, a `speed` and an `intensity`, all of
them or some, and does not switch the light on. The effects and palettes have the
names that they have in the app.

## What is not possible yet

- A strip that your home has found is not in it before somebody has added it or
  written it down, and your home does not follow it to another address.
- Parts, presets and playlists are made in the app of the strip, and so are the
  settings of the night light.
- Several strips that show the same, a strip that turns around, and new software
  for it.

[The whole list](../../crates/cave-home-lighting-wled/parity.manifest.toml) is
under `[[unmapped]]`.
