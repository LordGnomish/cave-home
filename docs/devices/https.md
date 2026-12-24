# Encrypted connections

Your home shows its page with `http://` and with `https://` at the same port, 8123,
and takes devices on port 1883 and, encrypted, on 8883. With `http://` and 1883
anybody in your network can read along: a guest, or a cheap camera with a hole in it.

There are three ways to encrypted connections. Without one of them everything works
as before.

| You have | Way | What it costs |
| -------- | --- | ------------- |
| nothing but your home | [your home signs for itself](#your-home-signs-for-itself) | a few steps on each phone, once |
| a domain name | [a certificate from the internet](#a-certificate-from-the-internet) | a program that renews it |
| a proxy already | [the proxy does it](#a-proxy-in-front) | two lines |

## Your home signs for itself

At its first start your home makes an authority of its own, and a certificate for its
addresses and names. A phone that has the file of this authority shows the page
without a warning. This says how to do that on an iPhone, with Android, Windows and a
Mac, and in Firefox:

```sh
sudo cave-home certificate
```

Your phones see the same steps on the page `http://192.0.2.7:8123/certificate`, with
the address of your own home. Compare the letters and digits as it says there: the file
comes over a connection that is not protected yet.

What you should know:

- The certificate is made anew when your home has another address, and a month before
  its end. Nobody has to do anything on the phones then.
- The authority can only speak for names and addresses inside a home. Systems that
  look at that take nothing else from it. Do not rely on it, and keep its key,
  `certificates/authority.key` in the data folder, to yourself: whoever has it can pass
  for any page inside any home on the phones that trust it, until 2056.
- Apps other than the browser may not go by what you install.
- With a copy of the data folder a new computer is the same home for your phones.
  Without `authority.key` each phone has to be set up again, and until your home has
  one it offers no file: the log says what to do.

When all of your phones and computers are done, this ends the page without
encryption. Whoever opens `http://` is led to `https://`:

```yaml
http:
  https_only: true
```

Somebody may have read the password of your family before that, and the one of your
devices too. So make a new one for the page now. These lines do it, and show it: the
name stays the same, and each phone signs in once more.

```sh
sudo systemctl stop cave-home
sudo rm /var/lib/cave-home/portal-sign-in.txt
sudo systemctl start cave-home
sleep 5; sudo cat /var/lib/cave-home/portal-sign-in.txt
```

When your devices connect encrypted only (see [Devices](#devices)), the same goes for
`device-sign-in.txt`. Every device then needs the new password.

### When somebody else may have the key

You have given the computer away, or its old memory card, or a copy of the data folder
is with somebody else. Then your home needs a new authority, and your phones have to
forget the old one: a new one alone does not help them.

1. Note what the old one is called, `cave-home` with eight letters and digits. The steps
   for each system name it: `sudo cave-home certificate`. Without the old computer, look
   for it in the lists below.
2. Have your home make a new one, and a new key of its own, `home.key`, with it: both are
   in this folder. If you have given the computer away, the new one has made its own
   already, unless you brought the old data folder.

   ```sh
   sudo systemctl stop cave-home
   sudo rm -r /var/lib/cave-home/certificates
   sudo systemctl start cave-home
   ```

3. Take the old one off every phone, tablet and computer:

   | Where | How |
   | ----- | --- |
   | iPhone, iPad | *Settings*, *General*, *VPN & Device Management*, the old name, *Remove Profile* |
   | Android | look for *Trusted credentials* in the settings, *User*, the old name, *Remove* or *Uninstall* |
   | Windows | press the Windows key and R, enter `certmgr.msc`; *Trusted Root Certification Authorities*, *Certificates*, the old name, *Delete* |
   | Mac | *Keychain Access*, look for the old name, delete it |
   | Firefox | its settings, *View Certificates*, *Authorities*, the old name, *Delete or Distrust* |

4. Install the new one as before. Devices that have the text of the old one need the new
   one too, and those that go by a fingerprint the new fingerprint.

The passwords of your family and of your devices are in the same folder. Make new ones
as well, as it says above.

## A certificate from the internet

With a domain name every phone trusts your home by itself. A program such as
[Certbot](https://certbot.eff.org/) or [lego](https://go-acme.github.io/lego/) gets a
certificate for it. Let it prove that the domain is yours with an entry in its DNS
(`DNS-01`): then nothing of your home has to be reachable from the internet. In the
DNS, or in your router, the name leads to the address of your home, 192.0.2.7 for
example.

```yaml
http:
  ssl_certificate: tls/fullchain.pem
  ssl_key: tls/privkey.pem
homeassistant:
  external_url: https://home.example.org:8123
```

- A name of a file without `/` in front is one in the data folder. Your home runs as a
  user of its own and cannot read those of others. So have your program copy both files
  whenever it has a new certificate, with these commands as its hook:

  ```sh
  install -d -o cave-home -g cave-home -m 700 /var/lib/cave-home/tls
  install -o cave-home -g cave-home -m 600 /etc/letsencrypt/live/home.example.org/fullchain.pem /etc/letsencrypt/live/home.example.org/privkey.pem /var/lib/cave-home/tls/
  ```

- Your home looks at the files every ten seconds and takes a new certificate without a
  restart. The log says until when it lasts.
- The page is there with `https://` only, as in Home Assistant, from the first start at
  which the file is there. `https_only: false` keeps the other one as well.
- The certificate is shown to whoever opens its name. Whoever opens the address of your home, or a
  name such as `raspberrypi.local`, is shown the one your home makes for itself. So
  devices and phones that were set up with that one go on.
- A device, or a proxy that checks the certificate, is to use the name in it as well,
  and not the address of your home. A proxy may have a setting of its own for that:
  in nginx it is `proxy_ssl_server_name on`.
- **When the certificate has ended or cannot be read**, your home goes on with the one
  it had, or with its own. The browser then warns, and the log says which file it is.
  Your home never goes back to an open connection because of that.
- `strict_transport_security: true` has browsers remember for a month that there is
  only `https://`. They then let nobody past a warning, so write it only when renewing
  has worked for a while. `false` has them forget it.

## A proxy in front

A proxy that has a certificate already can stand in front of your home. Name it, and
your home believes it when it says for whom it asks:

```yaml
http:
  use_x_forwarded_for: true
  trusted_proxies:
    - 192.0.2.9
homeassistant:
  external_url: https://home.example.org
```

- Name the address of the proxy alone, and not your whole network: every device in it
  would be believed. If your home is in that network itself, the log says so.
- The proxy has to send `X-Forwarded-For`, `X-Forwarded-Proto` and, if it changes
  `Host`, `X-Forwarded-Host`. Then the pauses after wrong passwords are for the one who
  was wrong, and not for everybody.
- Your home does not read these headers from anybody else. It answers all the same, and
  the log says it.
- Between the proxy and your home the connection is open, unless the proxy uses
  `https://` there too. On the same computer nobody sees it.

## Under which names

Your home knows its addresses, its name, names that only exist inside a home such as
`raspberrypi.local`, those in your certificate, and what you write after
`internal_url` and `external_url`. As soon as you have written one from the internet,
such as `home.example.org`, or brought a certificate, it shows its page under no other name in the internet. Its address always
works. Before that it answers, and the log says under which name.

## Another port

```yaml
http:
  server_port: 8443
```

The options in `/etc/default/cave-home` come first. A port below 1024 is not possible
for the service: your home then stays at 8123 and the log says so.

## Devices

A device finds the encrypted port at 8883, and signs in with the same name and
password. What it has to know of the certificate depends on the device. After changes,
nobody can connect without encryption, or only some old devices can:

```yaml
mqtt:
  server:
    unencrypted: false
```

```yaml
mqtt:
  server:
    encrypted_port: 8883
    unencrypted:
      - 192.0.2.30
      - 192.0.2.64/28
```

If the port after `encrypted_port` is taken, by the page of your home for example, your
home starts all the same, and the log says it.

**Tasmota.** Of the ready-made firmware only that for the ESP32 can encrypt
([documentation](https://tasmota.github.io/docs/TLS/)); for the ESP8266 it has to be
built for that. By default it takes certificates from a few authorities in the
internet, so for the certificate of your home choose the check by fingerprint,
`SetOption132 1` in its console. It is made of the key, which stays the same when your
home makes its certificate anew. This also holds for a certificate from the internet
only if your program keeps its key.

**ESPHome** ([documentation](https://esphome.io/components/mqtt/)). An ESP32 takes the
authority of your home after `certificate_authority`, as the text in
`/var/lib/cave-home/certificates/authority.crt`, and the address of your home as
`broker`. An ESP8266 takes a fingerprint of the certificate itself after
`ssl_fingerprints`; it needs a new one whenever your home has another address, and once
a year. This shows it:

```sh
sudo openssl x509 -noout -fingerprint -sha1 -in /var/lib/cave-home/certificates/home.crt
```

Neither has been tried with a real device yet.

## If this computer has a firewall

Let 8123, 1883 and 8883 in from the network of your home, and nothing from the
internet. Without unencrypted devices 1883 can stay closed.
