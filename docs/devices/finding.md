# Looking for new devices

Your hub looks around at home by itself, and `sudo cave-home found` shows what it
has noticed ([more about that](../finding-devices.md)). It needs no line in
`configuration.yaml`.

If it is to look in some networks only, write the names that the system has for
them. `ip link` shows them:

```yaml
finder:
  interfaces: [eth0]
```

To end the looking around altogether:

```yaml
finder: false
```

A home whose page only opens on the hub itself (`--portal-bind 127.0.0.1`) looks
nowhere, unless `interfaces` says where.

Home Assistant has the sections `zeroconf:` and `ssdp:` for the same thing. They do
nothing here, and your home says so.
