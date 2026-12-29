# How your hub finds your devices

You do not have to know the address of a lamp, a doorbell or a speaker. Your
hub looks around at home, by itself, and makes a list of what is there. It only
looks: it does not sign in anywhere, and it changes nothing at a device.

This page is for the day when something is missing in that list.

## Seeing what was found

```sh
sudo cave-home found
```

There is a line for each new device, with what it is, where it is and what to do
to take it in: a command to type, a line to write into `configuration.yaml`, or
something to enter at the device. Some kinds of device your hub notices and
cannot take in yet; it says that as well. The log has a line for a new device
too, once.

The first word of a line is the name of the device in this list. With it you can
say that you do not want the device, and take that back:

```sh
sudo cave-home found --ignore shelly:02005eaa0004
sudo cave-home found --notice shelly:02005eaa0004
```

Your home need not be started again for that. `sudo cave-home found --json` has
everything that was found, for programs.

How to have it look in one network only, or not at all, stands in
[a page of its own](devices/finding.md).

## On the page of your home

At the end of the page of your home, "New devices" shows the same without technical
words, for everybody who can sign in there. A light strip with WLED and a Hue bridge
have an "Add" button; for the bridge, press the big button on it first. Nothing is added
before somebody has pressed "Add". A device that has your hub in its own settings comes
by itself, and for the others somebody still needs the command above.

What was added there stands in a file of its own, `added-devices.yaml`, next to
`configuration.yaml`, which your home never changes. It has a line for each device:

- To take a device out again, delete its line, and start your home again. A Hue bridge
  has no line: `sudo cave-home hue forget` is for it.
- You can move a line into `configuration.yaml`. If a device stands in both files, the
  one in `configuration.yaml` counts, and the log says so.
- `sudo cave-home check-config` reads both, and says in which of them something is
  wrong. A mistake in one of them leaves the other as it is.

## What it can find

| At home | How it is noticed |
| ------- | ----------------- |
| Hue bridge, WLED strips, ESPHome, Shelly, new Matter devices, accessories for Apple Home, robot vacuums with Valetudo, inverters of SolarEdge, monitors of AirGradient | They introduce themselves in the network. |
| Tasmota | Only if this is switched on in the device. |
| KNX and free@home, UniFi consoles, cameras and doorbells | They answer when your hub asks who is there. A [UniFi](devices/unifi.md) console brings its cameras and its doorbell with it. |
| Sticks for Zigbee, Thread and Z-Wave | Your hub sees them at its USB ports. [Zigbee](devices/zigbee.md) says what to do with one. |
| Sonos, Chromecast, AirPlay, printers, the router | They are noticed, and your hub does nothing with them. |

Your home can take in more than it finds, such as the inverters of other makers and
the watering of the garden: [this table](devices/README.md) says what to write for them.

A device that is switched on introduces itself, and is in the list a few
seconds later. If you unplug one, it stays in the list for up to 75 minutes,
because it could not say goodbye.

## If a device is missing

Try these in this order.

1. **Does it have power, and is it in your Wi-Fi?** Its own app should show it.
   If the app only works on the way over the internet, that is not a sign.
2. **Are the hub and the device in the same network?** This is the reason most
   of the time. Look at the next part.
3. **Switch the device off and on again.** It introduces itself once more.
4. **Restart your hub**, and give it two minutes.

## The same network

Devices introduce themselves like somebody who calls "I am here!" into a room.
Whoever is in the same room hears it. A wall in between is enough, and nobody
hears anything. These are the walls:

**The guest Wi-Fi.** It is there to keep guests away from your devices, so a
device in it cannot be heard from outside. Put your devices and your hub into
the normal Wi-Fi, or all of them into the same one.

**"Isolation" in the Wi-Fi.** Many routers have a switch with a name like *AP
isolation*, *client isolation* or *wireless isolation*. It keeps the devices in
one Wi-Fi away from each other. Switch it off for the Wi-Fi of your devices.

**Two routers.** If the box of your internet company makes a Wi-Fi and a router
behind it makes another one, you have two networks. Set the second one to
*access point* or *bridge*, or use only one of the two.

**Repeaters.** They are no wall if they belong to the same network. Some have a
network of their own; set those to *access point* as well.

**Wi-Fi with 2.4 and 5 GHz, and the cable** are the same room, as long as they
belong to the same router. Your hub is best at the cable.

**A VPN on the hub** makes no difference. Your hub looks around at home and not
at the other end of it.

## If you have set up your network yourself

This part is for whoever looks after the network, and has the words that go
with it.

**VLANs.** What your hub listens to does not pass a router: mDNS never does,
SSDP and the search for KNX hardly ever. There are two good ways:

- Give the hub a leg in the network of the devices: a second interface or a
  VLAN interface such as `eth0.20`. Your hub looks around in every network it is
  in. This finds everything.
- Let the router repeat mDNS between the networks (often called *mDNS
  reflector*, *Bonjour gateway* or *mDNS*). This finds what introduces itself
  over mDNS, that is most of the table above. KNX, UniFi devices and the
  descriptions over SSDP stay behind the router. The firewall has to let the hub
  reach the devices, or it will find them and not be able to talk to them.

**IGMP snooping.** A switch that does this sends multicast only to where
somebody has asked for it. It needs somebody in the network who keeps asking,
an *IGMP querier*; without one the switch forgets after a few minutes, and your
hub finds everything at the start and nothing later. Switch the querier on (the
router can often be it), or switch the snooping off. The same goes for *multicast
enhancement* and *multicast to unicast* in an access point: if devices are only
found sometimes, try without it.

**A firewall on the hub.** Let these in from the home network:

| Port | For |
| ---- | --- |
| UDP 5353, to 224.0.0.251 and ff02::fb | devices that introduce themselves (mDNS) |
| UDP 1900, to 239.255.255.250 | devices that announce themselves (SSDP) |

The searches for SSDP, KNX (to 224.0.23.12, port 3671) and UniFi (to
233.89.188.1 and 255.255.255.255, port 10001) begin at a port that is another
one every time. The answers come back to that one from an address the hub has
not written to, so a firewall does not see that they belong together. Let UDP in
from the addresses of the home network if you use these.

**Another program with mDNS on the same computer**, such as avahi or
systemd-resolved, is no problem: they share the port. A program that keeps the
port for itself is one, and your hub says so in its log.

**Containers.** In a network of its own, a container hears nothing of your
home. Run cave-home with the network of the computer (`--network host` with
Docker and Podman). A *macvlan* network works as well. On macOS and Windows,
containers run inside a virtual machine, and the network of the computer is not
that of your home: run cave-home without a container there. For a stick, the
container needs its file, for example `--device /dev/ttyUSB0`, and to know which
stick it is, `/sys` as the computer has it.

**Virtual machines.** Give the machine a *bridged* network, not *NAT*.

## Trying it out

This prints what is found, without a hub and without changing anything:

```text
cargo run -p cave-home-finder --example look_around
```

With the name of a network behind it, as in `-- eth0`, it looks only there.
