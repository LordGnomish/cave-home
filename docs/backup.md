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

If it appears in none, [a line for the stick](#when-your-home-may-not-write-there)
gives it one.

The command shows a **key**, once. Write it down, letter by letter, and the day
with it; the blanks do not matter. If nobody can see what the command says, in a
script for example, it makes up no key and changes nothing. Then it makes the first copy, reads it again from the stick, and
says that it is whole.

Your home keeps running all the time. From now on it makes a copy there every
night by itself. If it cannot write there, the command says so.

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

Once a folder is chosen, your home makes a copy there every night, at a minute
between ten past three and ten to five. If it was off then, it makes one ten
minutes after it has started. One that fails is tried again every hour.

The page of your home says at its end when the last copy was made. If something
is wrong with them, the reason and what to do stand there as well. A home without
copies has nothing to say about that on its first evening. When a night has gone
by, the page says how to begin.

Before you install a new version, make one yourself:

```sh
sudo cave-home backup
```

`sudo cave-home backup status` says when the last good copy was made, how large
it is and what went wrong since.

Earlier versions did not make copies by themselves, and this page had a line for
the file `/etc/cron.d/cave-home-backup` instead. You can delete that file as soon as
your home makes its own. If it stays, a copy too many does no harm.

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

### A message to your phones

If your home [writes to your phones](../crates/cave-home-notify/src/lib.rs), this
rule in `configuration.yaml` has it do so at nine in the morning, every day on
which something is wrong with the copies. `family` is the name of whoever gets
the message:

```yaml
automation:
  - alias: Something is wrong with the copies of our home
    triggers:
      - trigger: time
        at: "09:00:00"
    conditions:
      - condition: state
        entity_id: binary_sensor.backup_problem
        state: "on"
    actions:
      - action: notify.family
        data:
          message: "{{ state_attr('binary_sensor.backup_problem', 'reason') }}"
```

Other rules can go by `sensor.last_backup`, which is the time of the last good
copy, and by the events `backup_made` and `backup_failed`.

## When your home may not write there

You make a copy as the administrator, who may write everywhere. Your home makes
those of the night as a user of its own, `cave-home`. It can write below
`/media`, `/mnt` and `/run/media`, where a system puts sticks and drives, and only
to a folder that is its own. The command sees to that where it can: a folder there
that belongs to nobody but the administrator goes to your home. At its end it says
if your home cannot write there all the same. There are three reasons for that.

**The desktop has opened the stick for you.** It is in a folder with your name
then, `/media/anna/STICK` for example, and open for you alone. The command shows
three lines for such a stick. Type them: from the next start of the hub on, the
system opens the stick for your home, in the folder `/media/stick`. Then say
`sudo cave-home backup /media/stick` once.

On a hub without a desktop the stick is in no folder at all, and you write that
line yourself. This shows what the system calls the stick:

```sh
lsblk -o NAME,SIZE,FSTYPE,UUID
```

Make a folder with `sudo mkdir -p /media/stick`, open the list with
`sudo nano /etc/fstab`, and add one line at its end, with what stands below UUID
for your stick. If FSTYPE is `exfat` or `vfat`, write that word in the third place:

```text
UUID=5E4F-1A2B  /media/stick  exfat  uid=cave-home,gid=cave-home,umask=077,nofail  0 0
```

If it is `ext4`:

```text
UUID=6f1d2c3b-4a59-4e68-8777-9685a4b3c2d1  /media/stick  ext4  nofail  0 2
```

`nofail` has the hub start without the stick as well. Start the hub again. If you
have pulled the stick out later, `sudo mount /media/stick` opens it again.

**The folder belongs to somebody else**, because the drive has other things on it
as well. Make one on it for the copies alone:

```sh
sudo mkdir /media/drive/copies
sudo cave-home backup /media/drive/copies
```

**The folder is somewhere else**, below `/srv` for example. The system keeps your
home from writing there. `sudo systemctl edit cave-home` opens a file in which you
allow it, with the folder that is yours:

```text
[Service]
ReadWritePaths=-/srv/copies
```

`sudo chown cave-home: /srv/copies` gives it to your home, and
`sudo systemctl restart cave-home` has your home know about it. Below `/home` it
never can.

## What is in a copy

Everything in the folder of your home, `/var/lib/cave-home`: rooms and names,
your rules, the sign-ins, the bridges and devices you have paired, the history,
and where the copies go.

Not in it are the program itself, what can be made again, and whatever you keep
in other places on the hub. One of these is `/etc/default/cave-home`, with the
options your home starts with: if you have changed that file, write down what is
in it.

A link in that folder is followed: the copy has what it leads to, and after you
put the home back it is an ordinary folder. If a link leads to a disk that is not
connected, the copy is made without it, and the command, the status and your home
say what is missing. A copy has what the home itself can read: if a link leads to
a file that only root may read, the command says so and makes no copy. Only a
link to the copies themselves is passed over.

## The day the card breaks

1. Put in a new card with its system, and install cave-home, the same version or
   a newer one. A copy from a newer version than the installed one is refused.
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
same command again.

On a few disks, those of some other computers among them, the copy cannot be put
in the place of a home that is there. The command says so, and how to move that
home away first.

If the folder of your home is a disk of its own, the home cannot be put in its
place. The command says so and names a folder in it that works.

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
