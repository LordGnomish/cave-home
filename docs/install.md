# cave-home on a Raspberry Pi

This page takes you from a Raspberry Pi in its box to a home that runs, and
that comes back by itself after every power cut. You need no experience with
Linux. The commands are the lines in the grey boxes: copy them one box at a
time.

cave-home is young. It has a page for the phones of your family, follows the
rules you write, and knows [many kinds of devices](devices/README.md): this page
begins with a lamp, a plug or a switch with
[Tasmota](https://tasmota.github.io/docs/).
[What works today](../README.md#what-works-today), and what each part was tried
with, is in the README.

## What you need

- A Raspberry Pi 4 or 5. A small PC works too: see
  [On a small PC](#on-a-small-pc).
- A memory card of 32 GB or more, and a computer that can write to it.
- A network cable to your router, or the name and the password of your Wi-Fi.
- For the first hour: a power supply, a screen with a cable that fits the
  Raspberry Pi, a keyboard and a mouse. Later it needs only its power supply.

You need no account anywhere. Once cave-home is installed, it works without
the internet. Keep its page inside your own network, and do not open it to the
internet in your router.

## Prepare the card

1. Install the
   [Raspberry Pi Imager](https://www.raspberrypi.com/software/) on your
   computer and put the card in.
2. Choose your Raspberry Pi, then **Raspberry Pi OS (64-bit)**, then the card.
   It has to be the one with 64-bit in its name.
3. The Imager asks for a few settings. Give the Raspberry Pi a name, choose a
   user name and a password for yourself, fill in your Wi-Fi if you use it,
   and choose your time zone: rules that go by the clock follow it.
4. Let it write the card, put the card into the Raspberry Pi and switch it on.
   The first start takes a few minutes.

## Get the file

On the Raspberry Pi, open the browser and go to the
[releases of cave-home](https://github.com/LordGnomish/cave-home/releases).
Open the newest one that has a file ending in `_arm64.deb`, and click on that
file. It ends up in the folder Downloads.

If there is no such file yet, take [the newest state](#the-newest-state).

## Install it

Open the program called Terminal, copy this line into it and press Enter. It
may ask for the password you chose for the card; you do not see it while you
type.

```sh
sudo apt install "$(ls -t ~/Downloads/cave-home_*.deb | head -n 1)"
```

If your folder for downloads has another name, because your system speaks
another language, write that name instead of `Downloads`.

The line takes the newest file of cave-home from that folder and installs it.
At the end it says that your home is installed. If it also says that a download
was done "unsandboxed", that is all right.

## See that it runs

```sh
systemctl is-active cave-home
```

This says `active` when your home runs. From now on it starts whenever the
Raspberry Pi starts.

## Open its page

The first of these lines shows what your home has to say, its log. One line of
it says where the page of your home is, `http://192.0.2.7:8123` for example.
The second shows the name and the password for your family.

```sh
sudo journalctl -u cave-home -n 30 -o cat --no-pager
sudo cat /var/lib/cave-home/portal-sign-in.txt
```

Open the page on your phone, which has to be in the same Wi-Fi, and sign in.
The phone stays signed in until somebody chooses *Sign out* at the end of the
page: here, or everywhere if a phone is lost. On the page is everything your home
knows; at the beginning that is nothing.

## Protect the page

Without this step the page works as well, but everybody in your Wi-Fi can read
what your phone and your home say to each other, the password for example. It is
worth a quarter of an hour if guests or many devices use your Wi-Fi. This line
says what to do on each phone, tablet and computer, once. With `--language de` or
`--language tr` behind it, it says so in German or Turkish.

```sh
sudo cave-home certificate
```

[Encrypted connections](devices/https.md) has the rest: what it protects against,
a name in the internet, and lamps that encrypt their connection.

## Add the first lamp

A lamp, a plug or a switch with Tasmota has a page of its own. Open that,
choose *Configuration* and then *Configure MQTT*, and enter:

| Field | What to enter |
| ----- | ------------- |
| Host | the address of your home, without `http://` and `:8123` |
| Port | `1883` |
| User | `home` |
| Password | the one that the line below shows, with its dashes |
| Topic | a word that no other device has, `porch` for example |

```sh
sudo cat /var/lib/cave-home/device-sign-in.txt
```

Save, and a few seconds later the lamp is on the page of your home, with a
button. A tap on its name opens a page of its own. Under *Name and room* you give
it both, and a new room is made there as well. A tap on the name of a room shows
what is in it, and there a room gets another name or, when it is empty, can be
removed.

**Other devices**: this shows what your home has noticed around it, and what to do
with each. [What can be in your home](devices/README.md) has all of it, also what
your home does not notice by itself.

```sh
sudo cave-home found
```

If your router gives the Raspberry Pi another address one day, the lamps no
longer find it, and the phones have to open the new address and sign in again.
Most routers have a setting that always gives a computer the same address.

## Your rules and settings

- What your home does by itself stands in the file
  `/var/lib/cave-home/automations.yaml`. The README shows
  [how to write the first rule](../README.md#write-the-first-rule).
- Where your home is, who lives there and what else is in it stands next to
  that, in `configuration.yaml`. The README has
  [an example](../README.md#say-what-is-in-your-home).
- A Zigbee stick is allowed to work with your home as soon as it is in a USB
  port. [Zigbee](devices/zigbee.md) says how the first lamp joins.
- How your home is started, with another port for example, stands in
  `/etc/default/cave-home`, which explains itself.
- The passwords stand in the two files you have seen above. You can put one of
  your own into each of them: 15 characters at least, and the file says what
  else to think of.

These lines open the rules, and how your home is started. Write what you want to change, press Ctrl and
O and then Enter to save it, and Ctrl and X to leave.

```sh
sudo nano /var/lib/cave-home/automations.yaml
```

```sh
sudo nano /etc/default/cave-home
```

The first of these lines shows what your devices are called in a rule. The
second looks for mistakes in the rules, in `configuration.yaml`, in the two
files with the passwords and in how your home is started. After a change in any
of these files, the third line starts your home again.

```sh
sudo cave-home devices
sudo cave-home check-config
sudo systemctl restart cave-home
```

## Update it

Get the new file as you got the first one, and use the same command again:

```sh
sudo apt install "$(ls -t ~/Downloads/cave-home_*.deb | head -n 1)"
```

If your folder for downloads has another name, write that name here too. Your
home is away for a few seconds. Your devices, your rules, your settings
and the passwords stay as they are. The old file may stay in the
folder Downloads.

If you go back to an older file, put back the
[copy of your home](#save-your-home) from that time as well. A newer cave-home
may write the names and rooms of your home, `names-and-rooms.json`, in a way
that an older one does not read. That one then does not start, and says so.

## Save your home

The usual way is a USB stick and one command. The home keeps running, each copy
is locked, and one more command brings the home back on a new card:
[A copy of your home](backup.md) says how.

Everything your home knows is in one folder. If you have no stick at hand, these
lines put a copy of it into one file that is not locked, `cave-home-backup.tar.gz`, in your own folder. Your home stands still
for that moment.

```sh
umask 077
sudo systemctl stop cave-home
sudo tar -cz -C /var/lib cave-home > ~/cave-home-backup.tar.gz
sudo systemctl start cave-home
```

Copy the file to a USB stick or another computer: on the card alone it is lost
together with the card. Keep it to yourself, because your passwords
are in it, and the key that your phones trust. The settings in `/etc/default/cave-home` are not in it.

## Bring it back

On a new card, install cave-home first. Then put the file
`cave-home-backup.tar.gz` into your own folder and use these lines. They
replace the home that is there with the saved one.

```sh
gzip -t ~/cave-home-backup.tar.gz
```

If this says nothing, the file is all right. If it says anything at all, stop
here and use another copy.

```sh
sudo systemctl stop cave-home
sudo tar -xz --recursive-unlink -C /var/lib -f ~/cave-home-backup.tar.gz
sudo systemctl start cave-home
```

## Remove it

This removes the program and keeps your home and its settings. If you install
cave-home again, everything is as it was.

```sh
sudo apt remove cave-home
```

## Remove everything

This also deletes your home: the devices, the rules, the settings and the
passwords. Nothing brings them back except a copy you have saved.

If you have ever put a copy in the place of a home, the home from before is still
next to it, with its passwords: `ls -d /var/lib/cave-home.before-*` shows it, and
it is up to you to delete it.

```sh
sudo apt purge cave-home
```

## The newest state

Every change of cave-home becomes a package that anybody with an account at
GitHub can try, also before there is a release. It has been tried by a program
and not by a person.

1. Sign in at GitHub in the browser of the Raspberry Pi and open
   [the list of the packages](https://github.com/LordGnomish/cave-home/actions/workflows/release.yml?query=event%3Apush+branch%3Amain+is%3Asuccess).
2. Click on the first line of the list. At the bottom of the page that opens,
   click on `package-arm64`, or on `package-amd64` for a small PC.
3. Open the file from the folder Downloads and unpack it into the same folder.
   What comes out ends in `.deb`.

Then go on with [Install it](#install-it), or with [Update it](#update-it) if
your home runs already. A release that comes later is an update as well,
if its number is higher than the one your home has.

## On a small PC

Install [Debian](https://www.debian.org/distrib/) 12 or 13 on it, for "64-bit
PC". Everything on this page is the same, except that your file ends in
`_amd64.deb`. If the Terminal says that you are not allowed to use `sudo`,
you gave the administrator a password of their own while installing Debian:
type `su -`, then that password, and then the commands without `sudo` and with
the whole path of the folder, for example `/home/anna/Downloads` instead of
`~/Downloads`. The copy that saves your home then belongs to the administrator;
this gives it to you, if you are called anna:
`chown anna /home/anna/cave-home-backup.tar.gz`.

The PC must not go to sleep: your home would sleep with it, and Debian with a
desktop goes to sleep after a while when nobody uses it. This keeps it awake:

```sh
sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target
```

## When something is wrong

- **`No such file or directory`**: the file is not in the folder Downloads, and
  nothing was installed. Look for it in the browser, below its downloads. Your
  folder for downloads may have another name, `İndirilenler` for example: write
  that one in the command.
- **The file is for another system (`arm64` or `amd64`)**: the card has a
  system with 32 bits, or you have the file for the other kind of computer.
- **The log says that a network port is already in use**: another program on
  this computer has it. Stop that program, or choose another port for your home
  in the file `/etc/default/cave-home`: `CAVE_HOME_OPTIONS="--portal-port 8124"`
  for the page, for example. Then start your home again with
  `sudo systemctl restart cave-home`.
- **The browser warns about the page**: its address begins with `https://`, and
  this phone does not trust your home yet. [Protect the page](#protect-the-page)
  says what to do. If all phones warn that have not done so before, the log says
  why.
- **The page asks for the password again after you have protected it**: that is
  right, once on each phone.
- **It does not say `active`, or the page does not open**: the last lines of
  the log say why. After a change of the settings, `sudo cave-home
  check-config` looks for a slip in them.
