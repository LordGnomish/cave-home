# ADR-042 — Which ports a home opens, and who signs in where

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: —
Superseded by: —

## Context

Since December `cave-home run` opens ports and asks for sign-ins. Which ones
was decided in the texts of pull requests (#38, #39, #58, #68, #70, #92, #93,
#114) and stands in no record. Both are hard to take back once a household has
the package: a number and a password are typed into every lamp, and the address
of the page is on every phone.

### What is open

| Port | Reachable from | For whom | What is spoken | Another one |
|---|---|---|---|---|
| 8123 | the network of the home | people | the page of the home, HTTP | `--portal-port`, `--portal-bind` |
| 1883 | the network of the home | devices | MQTT 3.1.1 and 5.0 | `--device-port`, `--device-bind` |
| 6443 | this computer, 127.0.0.1 | programs on this computer, `kubectl` for example | the interface of the control plane, HTTP | `--port`, `--bind` |
| 2586 | the network of the home | the ntfy app on the phones; only with a `notifications.yaml` | the interface of ntfy, HTTP | the port in its `address` |
| UDP 5353 and 1900 | the network of the home, multicast | devices that announce themselves (docs/finding-devices.md) | mDNS, SSDP | `finder: false` ends it |

### Who signs in

| Where | Name | Password | A person finds it in |
|---|---|---|---|
| the page | `family` | 12 characters | `portal-sign-in.txt` |
| the port of the devices | `home` | 24 characters | `device-sign-in.txt` |
| the same, for a device that has its own | the name of the device | 24 characters | shown once by `cave-home device-sign-in add` |
| messages | one for each person and each program in `notifications.yaml` | a password and a token | `notifications-sign-in.txt`, told once |

A browser stays signed in until it was not used for 90 days, over restarts as
well.

## Decision

1. **Three ports for three kinds of visitors**: people, devices, and programs
   on this computer. Each has an address and a number of its own, and no two
   can be the same. All three are opened before the first file is read or
   written, so a home never runs in part.
2. **The numbers are those that people and programs know.** 8123 is that of
   Home Assistant's page, 1883 is registered for MQTT, 6443 is that of K3s, and
   2586 is what the documentation of ntfy has for a server at home. From the
   first release with a package on, an update does not change them. A household
   can.
3. **The page and the port of the devices are for the network of the home, the
   home's own port is for this computer.** The first two ask for a sign-in. The
   third is for programs, so it listens on 127.0.0.1. Whoever opens it to other
   computers with `--bind` is told in the log what that means.
4. **The home makes the passwords up at its first start.** They come from the
   random source of the system and stand in a file for its owner only. There is
   no password that all homes have, none is printed, and a file that is there
   is never written over.
5. **One sign-in for the family, and one for all devices.** That is what the
   first evening needs: one password for five phones, one name for every lamp.
   An account for each person with a role, as docs/ui-language.md has it
   ("Yönetici / Üye / Misafir / Çocuk"), and a sign-in for each device are
   records to come. Both have to leave everybody signed in who is.
6. **Messages have an account for each person**, because a message is for
   somebody, and a button that is pressed says by whom.
7. **The home opens no way in from outside.** It asks no router for one and
   goes through no service of somebody else (Charter §9).
8. **A new port needs a row here**, in the pull request that opens it, and a
   reason why none of the others will do.

9. **Whoever is wrong waits, and nobody else.** After five wrong passwords from
   one address the next one from there is looked at after a second, then after
   twice as long each time, up to ten. It is one rule for the page and for the
   port of the devices. On the page all addresses together have two tries a
   second as well. For devices they do not: after a power cut all of them come at
   the same moment. Behind a bridge or a proxy they have one address: there each
   has one place in line, and one that was right does not stand in it again. A
   restart forgets who was wrong.
   With IPv6 a device has as many addresses as it likes, so at the port of the
   devices those of one network (/64) count as one. On the page wrong passwords
   count for each address, because the whole family is in one network.

10. **A device can have a sign-in of its own, and then speaks for itself alone.** Its
    name is also what it is called in its topics (`garage/…`, `cmnd/garage/…`,
    `homeassistant/<kind>/garage/…`), so there are no rights that somebody has to write
    down. Nobody else says anything there from the moment on that it has used its own,
    takes over its connection, or is taken for it: a device with Tasmota keeps the
    hardware address by which the home knows it. What others have left there before, a
    last will or a message that is kept, is forgotten then.
    An announcement counts for topics that belong to whoever made it. The list in the
    data folder has the SHA-256 of each password: they are made here, 24 characters
    long, and nobody chooses them. The one that all share stays (5): what is set up
    goes on, and a bridge that speaks for many devices has nothing else. One for each
    person is still to come.

Encrypted connections are the subject of ADR-037 (#122).

### 2026-12-24: an address for devices that only send

Autopilot, pending founder ratification. A weather station cannot be asked, cannot
sign in and speaks no HTTPS: it sends a form to an address that somebody has typed
into it. No port is opened for it. It uses that of the page:

- `POST /api/webhook/<word>`, as in Home Assistant, is taken without a sign-in. The
  word is 128 random bits that the home makes at the first start with the section
  (`weather-station.txt`, for its owner only). With another word, and in a home
  without the section, the answer is the one for any page that does not exist.
- A message has at most 16 KiB and ten seconds, and each device that sends can do so
  60 times in a minute. A home has at most eight stations. One that is silent for three
  days gives its place to a new one that needs it.
- It stays plain HTTP also with `https_only: true`, and under any name. Whoever reads
  along in the network of the home learns the word, and can then tell the home a wrong
  weather, and nothing else.
- Whoever leads the page out of the home through a proxy leads this path out as well.

## What was considered

- **One port for everything.** The page and the interface for programs could
  share one, and MQTT could go over it as WebSocket. The lamps of today cannot:
  they know a host, a port and plain MQTT. And what is for this computer only
  could not be told from what is for the family by its address.
- **Port 80 for the page.** The address would need no number. A service without
  special rights cannot open a port below 1024, and the package has none.
- **A password that the household chooses at the first start.** Until somebody
  has done so, the first one who opens the page would be the owner.
- **An account for everybody from the beginning.** Five people would have to be
  set up before the first lamp is on the page.
- **The home's own port open in the network**, as that of K3s is. Nobody needs
  it from another computer today. A second node of a home will (ADR-005), and
  brings a sign-in for it along.

## Consequences

- A household can close what it does not need with one option each, and the
  README and docs/install.md name what is open.
- A number that has to change one day needs a time in which both are open.
- Two programs that want the same number cannot run on one computer: cave-home
  next to Home Assistant needs `--portal-port`, and next to K3s `--port`. The
  start names the port that is taken and the option for another one.
- With #122 a port for encrypted MQTT (8883) comes with a row of its own.
