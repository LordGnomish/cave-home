# cave-home on a Raspberry Pi

This page takes you from a Raspberry Pi in its box to a home that runs, and
that comes back by itself after every power cut. You need no experience with
Linux. The commands are the lines in the grey boxes: copy them one box at a
time.

cave-home is young. Your devices can connect to it and it follows the rules
you write, but there is no page to look at yet and few devices take part so
far. [What works today](../README.md#status) is in the README.

## What you need

- A Raspberry Pi 4 or 5. A small PC works too: see
  [On a small PC](#on-a-small-pc).
- A memory card of 32 GB or more, and a computer that can write to it.
- A network cable to your router, or the name and the password of your Wi-Fi.

You need no account anywhere. Once cave-home is installed, it works without
the internet.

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

If there is no such file yet, there has been no release with a package so far.

## Install it

Open the program called Terminal, copy this line into it and press Enter. It
may ask for the password you chose for the card; you do not see it while you
type.

```sh
sudo apt install "$(ls -t ~/Downloads/cave-home_*.deb | head -n 1)"
```

It takes the newest file of cave-home from the folder Downloads and installs
it. At the end it says that your home is installed. If it also says that a
download was done "unsandboxed", that is all right.

## See that it runs

```sh
systemctl is-active cave-home
```

This says `active` when your home runs. What it has to say for itself, its
log, you see with:

```sh
sudo journalctl -u cave-home -n 30 --no-pager
```

From now on your home starts whenever the Raspberry Pi starts.

## The password for your devices

Your devices need a name and a password to connect to your home. Your home has
made them up when it started for the first time:

```sh
sudo cat /var/lib/cave-home/device-sign-in.txt
```

Type them into the settings of the device. It also asks where your home is:
that is the name you gave the Raspberry Pi with `.local` behind it, or its
address in your network, and port 1883.

There is no page of your home for the browser yet, so there is no password for
one either.

## Your rules and settings

- What your home does by itself stands in the file
  `/var/lib/cave-home/automations.yaml`. The README shows
  [how to write the first rule](../README.md#write-the-first-rule).
- The settings are in the file `/etc/default/cave-home`, which explains them.

After a change in either of them, start your home again:

```sh
sudo systemctl restart cave-home
```

## Update it

Get the new file as you got the first one, and use the same command again:

```sh
sudo apt install "$(ls -t ~/Downloads/cave-home_*.deb | head -n 1)"
```

Your home is away for a few seconds. Your rules, your settings and the
password for your devices stay as they are. The old file may stay in the
folder Downloads.

## Save your home

Everything your home knows is in one folder. These lines put a copy of it into
one file, `cave-home-backup.tar.gz`, in your own folder. Your home stands still
for that moment.

```sh
umask 077
sudo systemctl stop cave-home
sudo tar -cz -C /var/lib cave-home > ~/cave-home-backup.tar.gz
sudo systemctl start cave-home
```

Copy the file to a USB stick or another computer: on the card alone it is lost
together with the card. Keep it to yourself, because the password for your
devices is in it. The settings in `/etc/default/cave-home` are not in it.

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

This also deletes your home: the rules, the settings and the password for your
devices. Nothing brings them back except a copy you have saved.

```sh
sudo apt purge cave-home
```

## On a small PC

Install [Debian](https://www.debian.org/distrib/) 12 or 13 on it, for "64-bit
PC". Everything on this page is the same, except that your file ends in
`_amd64.deb`. If the Terminal says that you are not allowed to use `sudo`,
you gave the administrator a password of their own while installing Debian:
type `su -`, then that password, and then the commands without `sudo` and with
the whole path of the folder, for example `/home/anna/Downloads` instead of
`~/Downloads`.

## When something is wrong

- **`No such file or directory`**: the file is not in the folder
  Downloads. Look for it in the browser, below its downloads.
- **The file is for another system (`arm64` or `amd64`)**: the card has a
  system with 32 bits, or you have the file for the other kind of computer.
- **It does not say `active`**: the last lines of the log say why. After a
  change of the settings, look for a slip in `/etc/default/cave-home` first.
