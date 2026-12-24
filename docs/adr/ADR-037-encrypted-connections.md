# ADR-037 — Encrypted connections, also for a home without a domain name

## Status

**Proposed** — 2026-12-23, autopilot, for the founder to decide.

Created: 2026-12-23
Amends: —
Superseded by: —

## Context

The page of the home and the port for its devices are not encrypted. Whoever is
in the same network can read the password of the family while somebody types it,
the cookie that keeps a phone signed in, and the password of the devices.

A browser opens an encrypted page without a warning only if somebody it trusts
has signed the certificate. The authorities that every phone trusts sign for
names in the internet, and not for `192.168.1.20` or `raspberrypi`. Most homes
have nothing else. So somebody in the home has to do something, and the question
is what, and what happens until then.

Two things are given. An update locks nobody out of their home. And the first
start stays as easy as it is: nothing to decide, nothing to install.

## What there is to choose from

| Way | What a person does | Protects against | Does not protect against |
| --- | ------------------ | ---------------- | ------------------------ |
| Plain, as today | nothing | whoever is not in the network of the home | anybody in it: a guest, a device that was taken over, an open Wi-Fi |
| **An authority of the home itself** | installs one file on each phone, tablet and computer, once | listening and changing on the way, from the moment the file is installed | somebody who changes the file while it is loaded for the first time, unless its fingerprint is compared; somebody who has the data folder |
| **A certificate the household brings** | has a domain name and gets a certificate for it, and has the home's address known under that name | the same, on every phone, without installing anything | whoever controls the domain name |
| A certificate by ACME, fetched by the home | the same, and gives the home the key to the DNS of the domain | the same | the same, and the home then has a key with which its whole domain can be changed |
| **A proxy in front** | runs one | listening up to the proxy | anybody between the proxy and the home |

### What installing the authority means, honestly

- **iPhone and iPad.** Load the file in Safari, install the profile in
  *Settings*, and then switch on full trust for it on a third page, *General →
  About → Certificate Trust Settings*
  ([Apple](https://support.apple.com/en-us/102390),
  [Apple](https://support.apple.com/en-us/102400)). Without the third step the
  warning stays. A profile that is not installed within eight minutes is gone.
- **Android.** Load the file, and then install it in the settings; a browser
  cannot do that. The phone needs a screen lock, and the names of the menus differ
  from maker to maker ([Google](https://support.google.com/android/answer/2844832)).
  Other apps do not trust such a certificate unless they say so
  ([Android](https://developer.android.com/privacy-and-security/security-config)):
  an app of ours has to.
- **A computer.** Windows and macOS have a store for it that Chrome, Edge and
  Safari read ([Chrome](https://chromium.googlesource.com/chromium/src/+/main/net/data/ssl/chrome_root_store/faq.md)).
  Firefox has a list of its own and can read the one of Windows and macOS.

That is a quarter of an hour for a family with six devices, and nothing that a
grandmother does alone. So it cannot be the condition for using the home.

A phone that trusts an authority trusts it for every page. Whoever gets hold of
its key could pretend to be a bank. That is the price of this way, and decision 3
makes it smaller.

## Decision

1. **Both on one port.** The page answers plain and encrypted connections on 8123.
   The first byte tells them apart. After an update everything is as it was, and
   `https://` works as well. A household that wants no plain connections any more
   writes `https_only: true`; a plain request is then led to the encrypted page,
   but for the page that explains how to install the authority.
2. **The home makes an authority once**, in `certificates/` in its data folder, for
   its owner only, and signs a certificate for the names and addresses of the hub.
   That one lasts 397 days (Apple takes up to
   [825](https://support.apple.com/en-us/103769) from an authority somebody has
   installed), and is made anew a month before its end and when an address changes.
   Its key stays the same, for devices that remember it. The authority lasts until
   2056; its dates do not depend on the clock of the hub, which may start in 1970.
3. **The authority is for homes only.** Its certificate says which names and
   networks it may speak for (RFC 5280, section 4.2.1.10): those that only exist
   inside a home, and the ones the hub had when it was made. The standard asks for
   this part to be marked as critical. It is not, because [Mbed
   TLS](https://github.com/Mbed-TLS/mbedtls/blob/development/library/x509_crt.c),
   which the ESP32 has, then refuses the whole certificate. The verifier of rustls
   and OpenSSL go by it in either case; for the systems of phones we found no
   document that promises it, so it is a second line and not the first.
4. **A certificate of the household comes first**: `ssl_certificate` and `ssl_key`
   in the section `http:`, as in Home Assistant. With one there are no plain
   connections, as there, unless somebody writes `https_only: false`. A file that has
   never been on this computer does not count: the settings have come along from
   another one, and an update locks nobody out. The certificate is shown to
   whoever asks for one of its names. Whoever asks for a name of the home, or opens its
   address and so asks for none (RFC 6066, section 3), is shown the home's own: a device
   that was set up with that one does not have to be set up again. The files are
   looked at every ten seconds, and a new certificate is taken without a restart.
5. **When that certificate cannot be used**, the home starts. It goes on with the
   one it had, if it runs and that one has not ended; otherwise it shows the one it
   has made itself. The browser then warns, the log says in one sentence which file
   is wrong, and nothing goes over an open line that did not before. To go back to
   plain connections would be quieter and worse: a password would be readable, and
   nobody would notice.
6. **No ACME in the home for now.** Everybody who has a domain can have a
   certificate fetched by one of the programs that exist for it, and give the files
   to the home (`docs/devices/https.md`). The home does not have to hold a key to
   somebody's domain for that. It can be built on top of this later.
7. **A proxy** is believed when the household has named it: `use_x_forwarded_for`
   with `trusted_proxies`. Home Assistant refuses a request with such a header from
   anybody else (`forwarded.py`, release 2026.12.3). This home answers it, leaves the
   header unread and says so in the log: a refusal after an update would lock out
   whoever has had a proxy so far.
8. **Under which name.** The hub knows its addresses, its name, the names in the
   certificate, and those in `internal_url` and `external_url`. A page of somebody
   else can have its own name lead to the hub; it is a name the hub does not know.
   As soon as the household has written down a name in the internet, or brought a
   certificate, a request for an
   unknown one is refused, with a page that says what to do. Until then it is
   answered, and the log says it: a home behind a proxy would be locked out by the
   update otherwise. An address of numbers is always fine, because no page can have
   it lead elsewhere.
9. **HSTS only when a household asks for it**, with `strict_transport_security:
   true`, and only with its own certificate or behind its proxy. A browser that has
   been told so once does not let anybody past a warning any more, and it counts
   for every port of that name.
10. **The devices** get the same certificates on 8883, next to 1883. The section
    `mqtt:` can close 1883, or keep it to some addresses.
11. **One place names the cryptography** (`cave-home-tls-provider`), part by part. It is *ring*, as everywhere in the program. rustls would choose by
    itself, and panics as soon as an update brings a second one into the program.

## Consequences

- A phone that signs in on the encrypted page has another cookie there. Somebody
  who was signed in on the plain page signs in once more: a cookie that anybody
  could have read on the way is not carried over.
- The folder `certificates/` belongs into every copy of the home. With
  `authority.key` the phones go on trusting a hub that was set up anew from it;
  whoever has that file can pass for the home, and for any other one on the same
  phones. A new authority does not end that: each phone has to forget the old one
  (`docs/devices/https.md`).
- An authority is offered only while its files are there. One that is made for a single
  run would have to be installed again after every start.
- Chosen for making certificates: `rcgen`, of the rustls project, MIT or
  Apache-2.0, and already in the tests of three crates here. `x509-parser`, MIT or
  Apache-2.0, reads names and dates, which rustls does not tell. No C library.
- What the founder should decide: whether to keep point 8 as gentle as it is, and
  whether the next step is an app that installs the authority or ACME.

## Sources

RFC 5280, 6265, 6797, 6761, 6762, 8375, 9110 and 9112; the pages linked above; the
[section `http` of Home Assistant](https://www.home-assistant.io/integrations/http/)
and its schema (`homeassistant/components/http/`, release 2026.12.3, Apache-2.0).
Nothing was copied from them.
