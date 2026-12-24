# A UniFi console

A UniFi console, a Dream Machine or a Cloud Gateway for example, looks after the
Wi-Fi of a house, and often after cameras and doors as well. With it your home
knows

- who is at home, by their phones,
- who rings, and what the cameras see,
- how the doors are, and who has come in.

It can also switch the Wi-Fi for your guests, pause the tablet of a child, and open
a door. Your home has of all this only what you write down.

**It has not been tried with a real console yet.**

**Nobody is followed who has not agreed.** Your home follows only the phones that
you name. Ask everybody yourself first, children as well.

## An account for your home

Your home signs in at the console as you do, and needs an account of its own there.
Do not give it yours: that one also works from outside your house, and it asks for
a second factor, a code from a phone, which a home cannot give.

1. Open the page of your console in a browser, with the address of the console
   itself: `https://192.0.2.1` for example. The browser warns you, because the
   console has made its certificate itself. That is usual.
2. Go to *People*, or *Admins & Users* on an older one, and add a new admin.
3. Give it a name, `home` for example, and a password that you use nowhere else.
4. Choose *Local Account Only*, or *Restrict to local access only*. The account
   works only in your house then, and has no second factor.
5. Choose what it may do yourself (*Admin Custom*): *Full Admin* or *Full
   Management* for Network, the same for Protect if you want the cameras, and
   nothing for everything else.
6. Have the router always give the console the same address, if it is not the
   router itself.

The words on that page change with the versions.

## What to write

On your hub, open the program called Terminal, copy this line into it and press
Enter. It opens the file with the settings of your home:

```sh
sudo nano /var/lib/cave-home/configuration.yaml
```

Write this into it, with your own address, names and numbers, and mind the spaces at
the beginning of the lines. Then press Ctrl and O and Enter to save it, and Ctrl and X
to leave.

```yaml
unifi:
  host: 192.0.2.1
  username: home
  password: !secret unifi_password
  phones:
    - name: Ada phone
      mac: 00:00:5E:00:53:01
    - name: Ben phone
      mac: 00:00:5E:00:53:02
  guest_wifi: true
```

The password has a file of its own next to it, so that you can show somebody your
settings. Open `/var/lib/cave-home/secrets.yaml` in the same way:

```yaml
# secrets.yaml
unifi_password: the-password-of-that-account
```

Begin with the address, the name and the password. The phones come when you know
which ones there are: the next part says how to find out. In the end type these two
lines. The first one says what to correct, and the second one starts your home again:

```sh
sudo cave-home check-config
sudo systemctl restart cave-home
```

| Field | What it is |
| ----- | ---------- |
| `host` | The address of the console. |
| `username`, `password` | The account for your home. |
| `phones` | Whom your home follows: a `name` and a `mac` for each. |
| `detection_time` | How many seconds a phone may be silent before somebody has left. It is 300 if you leave it out. With less, a phone that sleeps leaves the house. |
| `guest_wifi` | `true`: a switch for each Wi-Fi that is one for guests at the console. If yours is an ordinary one there, write its name instead. |
| `block_client` | What you want to pause, each with a `name` and a `mac` as well. |
| `cameras` | `true`: the cameras and the doorbell. |
| `doors` | The doors, [see below](#doors). |
| `site` | Only if your console has several. |
| `port` | Only if it is not 443. |
| `certificate` | Only if you know it: the 64 digits and letters by which your home tells your console from others. |

## Which phones there are

When the address, the name and the password stand there, your hub can show what is
on the Wi-Fi at this moment, except for your guests:

```sh
sudo cave-home unifi phones
```

There are two lines for each, ready to be copied below `phones:`, or below
`block_client:`. Give them the names that you want to read in your home. Nothing of
that list is kept: who does not stand in `configuration.yaml` is in no file, on no
page and in no line of the log.

If you cannot tell which one is yours, look at the phone: it shows its address in its
settings, where your Wi-Fi stands.

A phone makes up an address of its own for each Wi-Fi, so that nobody recognises it
from one place to the next. Your home needs the one for your Wi-Fi, and that one has
to stay the same:

- **iPhone and iPad**: *Settings → Wi-Fi*, the *i* next to your Wi-Fi, *Private Wi-Fi
  Address*: *Fixed*, not *Rotating*.
- **Android**: it stays the same for your Wi-Fi, unless somebody has changed that in
  the settings for developers.

If your home thinks that somebody has left who is there, this is the first thing to
look at.

## Who is at home

Each phone is a `device_tracker`, which is `home` or `not_home`. Which one belongs to
whom stands in `person:`, and then your rules can ask about Ada and not about a phone.
[The page about people](people.md) has more on that:

```yaml
unifi:
  host: 192.0.2.1
  username: home
  password: !secret unifi_password
  phones:
    - name: Ada phone
      mac: 00:00:5E:00:53:01

person:
  - name: Ada
    followed: true
    device_trackers: device_tracker.ada_phone
```

Somebody who comes home is there within seconds. Somebody who leaves is away after
five minutes, because a phone that sleeps is as quiet as one that is gone.

## Cameras and the doorbell

With `cameras: true` there is for each camera whether it records, whether something
moves, and whether it has seen a person, a vehicle or an animal, as far as you have
set that at the console. You can choose when it records, and `Privacy mode` makes its
picture black and ends the sound. A doorbell is an `event`: its state is the time when
somebody rang last. A rule for it needs `not_to`, so that nobody seems to ring when the
console comes back:

```yaml
unifi:
  host: 192.0.2.1
  username: home
  password: !secret unifi_password
  cameras: true

automation:
  - alias: Light when somebody rings
    triggers:
      - trigger: state
        entity_id: event.front_door_doorbell
        not_to: [unavailable, unknown]
    actions:
      - action: light.turn_on
        target:
          entity_id: light.porch
```

If you only want the cameras and the doorbell, a key does instead of the account. As
an administrator, make one on the page of the console, in *Protect* below
*Integrations*, and write `api_key: !secret unifi_key` instead of `username` and
`password`. With a key your home cannot change how a camera records, nor its privacy.

## Doors

UniFi Access has a token of its own. Make it on the page of the console: *Access →
Settings → General*, *API Token*, *Create New*. It has to be allowed to see the doors
and the devices and to open the doors. You see it once.

```yaml
unifi:
  host: 192.0.2.1
  doors:
    api_token: !secret unifi_doors
```

```yaml
# secrets.yaml
unifi_doors: the-token-of-the-doors
```

Each door is a `lock`, and says whether it is open. To unlock it opens it for a
moment, as with a card, and then it locks itself. Your home does not hold a door
open. Who has come in is an `event`, and whoever rings there as well.

Nobody has tried this with a real door yet. Try yours while it is open before you
rely on it; `sudo cave-home check-config` says so once more.

## What your home keeps

- If your home remembers what has happened (`recorder:`), it leaves out where people
  and their phones were and who came in. When a door was unlocked or open is in it.
- Whoever you take out of `phones` is gone with the next start of your home, and so is
  everybody when you take out `unifi:` as a whole.
- Your home remembers the certificate of your console, and gives the password to no
  other one. After you have replaced the console or set it up anew, the log says so,
  and which file to delete. The very first time it takes the console that it finds at
  the address. To be sure from the beginning, look at the certificate on the page of
  your console, in the browser, and write its SHA-256 fingerprint behind
  `certificate:`.
- Neither the password nor a key nor an address of a phone is in a line of the log.

`sudo cave-home devices` shows what everything is called in a rule. If something is not
as it should be, the log has a sentence that says what to do: `journalctl -u cave-home`.

## What is not possible yet

- Pictures of the cameras on the page of your home.
- Phones and the Wi-Fi with a key: that may work, and nobody has tried it.
- More than one console, or the program for the network on a computer of your own
  instead of a console.
- Access points, switches and their sockets, how fast the internet is, packages,
  faces and licence plates, and the lamps, sensors and chimes of Protect.

[The whole list](../../crates/cave-home-unifi/parity.manifest.toml) is under
`[[unmapped]]`.
