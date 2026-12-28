# cave-home on a Raspberry Pi

**No finished system is supported yet.** cave-home is made for Debian 14 with
Linux 7.1 or newer, on a Raspberry Pi 5 or a small PC with 64 bits, and Debian
14 is not released yet. On the systems of today, which are Debian 13 and the
Raspberry Pi OS made from it, your home may work all the same, and nobody
promises it: a fault that is only there is not worked on. One line of its log
says so at every start. The steps below are for these systems, because there is
no newer one to install yet.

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

- A Raspberry Pi 5, or a small PC: see [On a small PC](#on-a-small-pc). A
  Raspberry Pi 4 may work too, also without a promise.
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

If this computer has no internet, see [Without the internet](#without-the-internet).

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
- Passwords and keys of what is in your home, that of a bridge for example,
  stand in `secrets.yaml` next to it. Then you can show `configuration.yaml` to
  somebody who helps you.
- The two sign-ins stand in the files you have seen above. You can put a password
  of your own into each of them: 15 characters at least, and the file says what
  else to think of.

Each of these lines opens one of the files, also one that is not there yet: the
rules, what is in your home, its passwords, and how it is started. Write what you
want to change, press Ctrl and O and then Enter to save it, and Ctrl and X to
leave.

```sh
sudo nano /var/lib/cave-home/automations.yaml
```

```sh
sudo nano /var/lib/cave-home/configuration.yaml
```

```sh
sudo nano /var/lib/cave-home/secrets.yaml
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

First [make a copy of your home](#save-your-home). A newer cave-home may write
its files in a way that an older one cannot read, and then only that copy brings
you back.

Get the new file as you got the first one, and use the same command again:

```sh
sudo apt install "$(ls -t ~/Downloads/cave-home_*.deb | head -n 1)"
```

If your folder for downloads has another name, write that name here too. Your
home is away for a few seconds. Your devices, your rules, your settings
and the passwords stay as they are. The old file may stay in the
folder Downloads.

If you want to go back to an older file, install it with the same command, with
the name of that file in it, and then [bring back](#bring-it-back) the copy from
before the update. Without it, the older one may not start, and says so.

## Save your home

The memory card breaks one day, usually without a warning. For that day you need
a USB stick, a pen and a sheet of paper. Plug the stick in. This line shows its
folder:

```sh
ls -d /media/*/*
```

Write that in this line, in the place of `/media/stick`. If it stands between two
marks, `'/media/anna/USB DISK'` for example, they belong to it:

```sh
sudo cave-home backup /media/stick
```

The first time, this shows a **key**. Write it down on paper: the copy is locked,
and nobody can open it without the key, not even you. It is shown only once.

From then on `sudo cave-home backup` is enough. Do that now and then, and before
every update: your home does not do it by itself yet. It goes on running
meanwhile. Not in the copy is `/etc/default/cave-home`, how your home is started.

[A copy of your home](backup.md) has the rest: a copy every night, how to see
whether it is good, and what to do without the key.

## Bring it back

On a new card, install cave-home first, the same version or a newer one. Plug the
stick in, look for its folder as above, and write it in the second line, in the
place of `/media/stick`. These lines put the newest copy from the stick in the place
of the home that is there. The second one asks for the key from your paper.

```sh
sudo systemctl stop cave-home
sudo cave-home restore --replace "$(ls /media/stick/cave-home-*.age | tail -n 1)"
sudo systemctl start cave-home
```

The home that was there before is not deleted. It is in a folder next to yours,
with its passwords. The second line says in which one, and shows the command that
deletes it: use that when everything works.

If you have a file `cave-home-backup.tar.gz` from an earlier time, see
[A copy from before these](backup.md#a-copy-from-before-these).

## Remove it

This removes the program and keeps your home and its settings. If you install
cave-home again, everything is as it was.

```sh
sudo apt remove cave-home
```

## Remove everything

This also deletes your home: the devices, the rules, the settings and the
passwords, and the homes from before that are next to it because you have brought
back a copy. Nothing brings them back except a copy on a stick, which stays, with the
key on your paper. If `/var/lib/cave-home` is a link to a folder on another disk, that
folder stays too, and the last lines name it.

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
   What comes out ends in `.deb`. The file `SHA256SUMS` next to it is for a stick,
   see [Without the internet](#without-the-internet).

Then go on with [Install it](#install-it), or with [Update it](#update-it) if
your home runs already. A release that comes later is an update as well,
if its number is higher than the one your home has.

## Without the internet

Your home can be installed without it, and never asks for it. On a computer that
has the internet, [get the file](#get-the-file), and the file `SHA256SUMS` from the
same place. Copy both to a USB stick, and plug it into the computer of your home.
This line shows the folder of the stick:

```sh
ls -d /media/*/*
```

Write that in the lines below, in the place of `/media/stick`, with the marks around
it if there are any. This one looks whether the file has arrived whole:

```sh
cd /media/stick && sha256sum --check --ignore-missing SHA256SUMS
```

It says the name of the file, and `OK` behind it, or `Tamam` in Turkish. If it says
anything else, copy both files once more. Then install it:

```sh
sudo apt install "$(ls -t /media/stick/cave-home_*.deb | head -n 1)"
```

That one file is enough: what else it needs is part of every Debian and
Raspberry Pi OS that starts. An update goes the same way.

## On a small PC

Install [Debian](https://www.debian.org/distrib/) on it, for "64-bit PC". Debian
14 is the one that cave-home is made for, as soon as it is released. Until then
take Debian 13, without a promise. Everything on this page is the same, except
that your file ends in `_amd64.deb`. If the Terminal says that you are not
allowed to use `sudo`, you gave the administrator a password of their own while
installing Debian: type `su -`, then that password, and then the commands
without `sudo` and with the whole path of the folder, for example
`/home/anna/Downloads` instead of `~/Downloads`.

The PC must not go to sleep: your home would sleep with it, and Debian with a
desktop goes to sleep after a while when nobody uses it. This keeps it awake:

```sh
sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target
```

## When something is wrong

- **`No such file or directory`, while you install**: the file is not in the
  folder Downloads, and nothing was installed. Look for it in the browser, below
  its downloads. Your folder for downloads may have another name, `İndirilenler`
  for example: write that one in the command.
- **`No such file or directory`, with a USB stick**: the stick is not plugged in,
  or its folder has another name than the one in your command. `restore` also
  says then that a copy cannot be read. Nothing was changed. Pull the stick out,
  plug it in again, wait a moment, and look for its folder once more.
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
