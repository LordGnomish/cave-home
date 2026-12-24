# The heat pump: Viessmann

Your home shows what your heat pump does and what it needs, sets how warm the
rooms and the hot water are to be, and can put more heat into the house while the
sun shines.

It asks the maker about it, over the internet, as the ViCare app does. Your home
never sees your password: you sign in once, in your browser.

So it works only while the internet and the maker do. While one of them is away,
nothing can be set from your home: what a rule has switched off stays off, and
extra heat goes back later. You can always set it at the heat pump itself.

It has not been tried with a real heat pump or a real account yet. If you are the
first one, look at the ViCare app now and then, and see whether both say the
same.

## 1. Tell the maker about your home

You need the account with which you use the ViCare app.

1. Open <https://app.developer.viessmann-climatesolutions.com> in a browser and
   sign in with that account.
2. Create a client there. The name is up to you, `my home` for example. Where it
   asks for the address to go back to, the *redirect URI*, write exactly this,
   with the `/` at the end:

   ```text
   http://localhost:4200/
   ```

3. The page shows a *client ID*, a long word of letters and digits. Copy it. It
   can take an hour until the maker knows it.

If you have Home Assistant as well, create a client of its own for this home: the
maker counts the questions of each client, and two homes with the same one take
them from each other.

## 2. What to write

In `configuration.yaml`, in the data folder `/var/lib/cave-home`:

```yaml
vicare:
  client_id: !secret vicare_client_id
  data_goes_to_the_maker: true
```

And in `secrets.yaml` next to it, with your own client ID:

```yaml
# secrets.yaml
vicare_client_id: the-word-from-the-page
```

`data_goes_to_the_maker: true` says that everybody in the house is fine with it:
from then on the maker hears when your home asks and what you set. Without this
line, or with `false`, your home asks nothing, from its next start on. Switch
extra heat off before: your home cannot end it any more then. If it is to end at
once, sign out, as the last part of this page says.

## 3. Sign in

On the computer on which your home runs, open a terminal: that is the window in
which you type commands. You can also reach it from another computer, in the way
in which you have set it up. Type these lines, and press Enter after each:

```sh
sudo cave-home check-config
sudo cave-home vicare sign-in
```

The first one says whether what you have written is all right. The second one
shows a long address. Copy it into a browser, on any computer or phone. Sign in
there and allow it.

Then the browser goes to an address that begins with `http://localhost:4200/`,
and most likely says that it cannot show that page. **That is all right.** Copy
the whole address out of the line at the top of the browser, paste it into the
terminal and press Enter. It says `You are signed in.`

Be quick with that: the address is good for a moment only. If it took too long,
type the second line again.

At last, start your home again, so that it reads what you have written:

```sh
sudo systemctl restart cave-home
```

A minute later the heat pump is on the page of your home. `sudo cave-home devices`
shows what everything is called.

## All the fields

| Field | What it is |
| ----- | ---------- |
| `client_id` | the word from the maker's page |
| `data_goes_to_the_maker` | `true` if that is all right with you |
| `scan_interval` | how many seconds from one look to the next, from 60 to 3600; otherwise 90 |
| `redirect_uri` | only if you have written another address on the maker's page |
| `token_file` | another name or place for the file with your sign-in; otherwise `heat-pump-sign-in.json` in the data folder |
| `extra_heat` | how much more heat, see below |
| `servers` | only if the maker moves: `authorize`, `token` and `api`, each an address |

The file with your sign-in is for the user your home runs as, and for nobody else.
Do not send it to anybody.

## What is in your home

The names begin with that of your heat pump. For one that the maker calls
`E3_Vitocal_250A`:

| | |
| --- | --- |
| `climate.e3_vitocal_250a_heating` | how warm the rooms are and are to be; off and on, and `comfort`, `eco`, `home` and `sleep` |
| `water_heater.e3_vitocal_250a_hot_water` | how warm the hot water is and is to be; `on` or `off` says whether it is made at all |
| `number.e3_vitocal_250a_hot_water_target_temperature` | the same as a number, for a slider: how warm it is to be |
| `sensor.e3_vitocal_250a_hot_water_temperature` | how warm it is |
| `button.e3_vitocal_250a_hot_water_now` | makes hot water once, now |
| `switch.e3_vitocal_250a_extra_heat` | more heat for a while |
| `sensor.e3_vitocal_250a_outside_temperature` | how cold it is outside |
| `sensor.e3_vitocal_250a_electricity_use`, `sensor.e3_vitocal_250a_heat_output` | what it takes and what it gives now |
| `binary_sensor.e3_vitocal_250a_compressor` | whether it runs |
| `binary_sensor.e3_vitocal_250a_fault` | on if something is wrong, with the codes |

Yours may have more of them, or fewer. What it does not have is not there.

`off` is what the maker calls *standby*. With some heat pumps that ends the hot
water as well: look at `water_heater.…_hot_water` and at your tap before you leave
it like that. Your home cannot switch the hot water on and off by itself.

## More heat while the sun shines

`switch.e3_vitocal_250a_extra_heat` makes the hot water 5 degrees warmer for two
hours, and then sets it back to what it was. If you have set it to something else
meanwhile, that stays. You can say how much and for how long, a day at most:

```yaml
vicare:
  client_id: !secret vicare_client_id
  data_goes_to_the_maker: true
  extra_heat:
    minutes: 90
    hot_water_by: 7
    rooms_by: 1
```

`rooms_by` is how much warmer the rooms get, 5 degrees at most, and not how warm
they are to be.

This rule switches it on when there is electricity to spare for ten minutes.
Write the names that the two things have in your home:

```yaml
vicare:
  client_id: !secret vicare_client_id
  data_goes_to_the_maker: true

automation:
  - alias: Hot water from the sun
    triggers:
      - trigger: numeric_state
        entity_id: sensor.sun_to_spare
        above: 2000
        for: "00:10:00"
    actions:
      - action: switch.turn_on
        target:
          entity_id: switch.e3_vitocal_250a_extra_heat
```

Hot water above 60 °C scalds. Think of small children before you go that far.

## What it does not do too often

- **Asking.** The maker answers 1450 questions a day. Your home makes them last,
  and keeps some for what you want. If the maker does not answer, your home waits,
  each time longer than before.
- **Setting.** A heat pump keeps what it is told in a memory that wears out. People
  and rules together set it 27 times in an hour at most, and 90 times in a day. After that a
  call says until when you have to wait. A heating can still be switched on or made
  warmer, and hot water that is colder than 40 °C can still be made warm.
- **Nothing at the start.** When your home starts, it sets nothing. The only thing
  it does is to go back from extra heat that is over.

## If something is wrong

`sudo journalctl -u cave-home` shows what your home has said.

| It says | What to do |
| ------- | ---------- |
| `your home is not signed in with the maker of the heat pump` | `sudo cave-home vicare sign-in`. The maker ends a sign-in after a while. `sudo cave-home check-config` says it as well |
| `the maker of the heat pump does not answer` | nothing: your home tries it again by itself |
| `the maker of the heat pump answers, and does not let your home see how it is` | look at your account and your client on the maker's page for developers |
| `your account with the maker has no heat pump` | sign in again, with the account that you use in the ViCare app |
| `extra heat is on, and your home cannot end it` | sign in again, or set the hot water at the heat pump |
| `the maker does not reach …` | see whether the heat pump is on, and connected to the internet |
| `your home has no questions left …` | wait until the time in the line. If it comes every day, make `scan_interval` longer |

What the heat pump has not said for a quarter of an hour, or for three looks if
you have made them rarer, is `unavailable`: your home does not show you something
old as if it was new. Only while your home saves its last questions for you does it
show what was before, and it says so in the log.

## If you do not want it any more

Switch extra heat off first. Then:

```sh
sudo cave-home vicare sign-out
```

Your home asks nothing from then on. Take `vicare:` out of `configuration.yaml`,
and remove the client on the maker's page.
