# A copy of your home

The hub keeps your home on one small disk, often an SD card. Cards like that
break after some years, usually without a warning. With a copy on a USB stick
you put in a new card, and an hour later your home is as it was.

## What you need

- A USB stick with some gigabytes of room, or a folder on another computer that
  the hub can open like one of its own. A folder on the hub itself is no help:
  it breaks together with the home. The command tells you if you choose one.
- A pen and a sheet of paper.

## The first copy

Plug the stick into the hub, find out in which folder it appears, and say:

```sh
sudo cave-home backup /media/stick
```

The command shows a **key**, once. Write it down, letter by letter, and the day
with it; the blanks do not matter. If nobody can see what the command says, in a
script for example, it makes up no key and changes nothing. Then it makes the first copy, reads it again from the stick, and
says that it is whole.

Your home keeps running all the time.

## The key

Each copy is locked, because it holds the keys of your house: who may sign in,
and what your lamps and locks trust. Whoever finds the stick can do nothing with
it.

You cannot open a copy without the key either, and nobody can help you then. So:

- Keep the paper where you keep your passport, **not next to the hub** and not
  with the stick. A second sheet with somebody you trust is a good idea.
- The hub does not keep the key. It cannot show it again. `sudo cave-home backup
  status` says of which day it is, so that you find the right paper.
- Have you lost the paper, or did somebody see it? `sudo cave-home backup
  new-key` makes up another one for all copies from then on. The older copies
  still need the older key.

## Every night

A home can make a copy every night by itself, between ten past three and ten to
five. **The program does not start that part yet** when you say `cave-home run`.
Until it does, make a copy yourself now and then, and always before you install
a new version:

```sh
sudo cave-home backup
```

Whoever looks after the hub can have it do that every night, with this line in
the file `/etc/cron.d/cave-home-backup` (and the place where the program is
installed, which `which cave-home` shows):

```text
17 3 * * * root /usr/bin/cave-home backup
```

`sudo cave-home backup status` says when the last good copy was made, how large
it is and what went wrong since.

Old copies are removed by themselves. What stays is the last one of each of seven
days, four weeks and twelve months, everything of the last two days, and always
the last one that has everything in it. If the stick is too small for that, have
fewer kept, of three days, two weeks and one month for example:

```sh
sudo cave-home backup keep 3 2 1
```

A new copy counts only after it was read again and found whole. If the stick is
full, or somebody pulls it out in the middle, the copies that were there stay as
they are.

## What is in a copy

Everything in the folder of your home, `/var/lib/cave-home`: rooms and names,
your rules, the sign-ins, the bridges and devices you have paired, the history,
and where the copies go. The options your home starts with, in the file
`/etc/default/cave-home`, are in it too, and count again when you put the home
back. What else you have written into that file is not taken over.

Not in it are the program itself, what can be made again, and whatever you keep
in other places on the hub.

A link in that folder is followed: the copy has what it leads to, and after you
put the home back it is an ordinary folder. If a link leads to a disk that is not
connected, the copy is made without it, and the command, the status and your home
say what is missing. A copy has what the home itself can read: if a link leads to
a file that only root may read, the command says so and makes no copy. Only a
link to the copies themselves is passed over.

## The day the card breaks

1. Put in a new card with its system, and install cave-home, the same version or
   a newer one. A copy from a newer version than the installed one is refused before
   anything is changed. If you want to go back to an older version, take a copy
   from before the update.
2. If the home has started already, stop it (`sudo systemctl stop cave-home`).
3. Plug in the stick, and look for the newest file on it. The time in its name is
   that of Greenwich, so it may be some hours off yours.
4. Say

   ```sh
   sudo cave-home restore /media/stick/cave-home-2027-01-31-021700Z.age
   ```

   and type the key from your paper.
5. Start your home the way you always do.

The new card may have a home on it already, because it has started once. The
command then says so and changes nothing. Add `--replace` to put the copy in its
place; the other one is kept next to it, in a folder like
`/var/lib/cave-home.before-2027-01-31`. It has all the passwords of that home.
Delete it yourself when everything works: apart from you, only `apt purge` does
that, which deletes everything of the home on this computer.

All of the home comes back, or nothing: if the power fails in the middle, say the
same command again. What the first attempt has left is cleared up then, or when
you make the next copy, and the command says so.

On a few disks, those of some other computers among them, the copy cannot be put
in the place of a home that is there. The command says so, and how to move that
home away first.

If the folder of your home is a disk of its own, the home cannot be put in its
place. The command says so and names a folder in it that works.

## If only one file is damaged

A card that gets old may lose one file and keep the others. Your home starts all
the same, and its log says which file it was. It keeps that file next to its old
place, under a name with `damaged` in it.

- **The names and rooms.** Your lamps can be switched, but the names you gave
  them are gone, and your home does nothing by itself: a rule could switch
  another device than before. Put your home back from a copy, as above and with
  `--replace`. Without a copy, give your devices their names again, compare your
  rules with what `sudo cave-home devices` says, delete the file
  `/var/lib/cave-home/names-and-rooms.damaged.json`, and start your home again.
- **A sign-in.** Your home has made a new one, in the place of the old one. Your
  devices or your family need that now, or you put the old one back.

Other files may be next. This is the moment for a new card.

## Try it once a year

A copy nobody has ever opened is a hope. Once a year, on the day you change the
clocks for example:

1. `sudo cave-home backup status`: is the last good copy a recent one, and is it
   still there?
2. Take the paper, and type the key:

   ```sh
   sudo cave-home backup check /media/stick/cave-home-2027-01-31-021700Z.age
   ```

   All of the copy is read, and nothing is changed. If it says that the copy is
   whole and that your key opens it, both are good.
3. For those who want to be quite sure: put the home back into an empty folder,
   and look at what is in it.

   ```sh
   sudo cave-home restore <the copy> --data-dir /var/lib/my-home
   ```

   Do not start it while your real home runs: your devices would have two. Delete
   the folder afterwards. It is not locked.

## Without cave-home

A copy is an ordinary archive (tar) in a file of the format
[age](https://age-encryption.org/v1). You can open it on any computer with the
tools [`age`](https://github.com/FiloSottile/age) and `tar`. Write the key into a
file `key.txt`, on one line, without blanks and in capital letters, and say:

```sh
age --decrypt -i key.txt cave-home-2027-01-31-021700Z.age | tar -x
```

The folder `home` is then your home, and `contents.json` the list of what belongs
to it, with sizes and SHA-256 sums. Delete all of it, and `key.txt`, when you are
done.
