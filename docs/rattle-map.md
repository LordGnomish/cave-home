<!-- Written by scripts/rattle-map.py --write. Do not change it by hand. -->
# The map to Rattle

**11.9 % of our code is Rattle**: 46,815 of 393,750 lines.

|  | Crates | Lines | Share |
| --- | --- | --- | --- |
| (a) over: the lane compiles it | 36 | 46,815 | 11.9 % |
| (b) no library of others, not in the lane yet | 4 | 20,504 | 5.2 % |
| (c) the cuts: files that can move word for word | 45 | 43,584 | 11.1 % |
| (d) the edge: tied to libraries of others | 63 | 282,847 | 71.8 % |

Counted at commit `e7a839f617195c9e932e194eae7381f3a0eb7289`. [ADR-051](adr/ADR-051-everything-goes-over.md)
says what counts as Rattle. The order is a proposal until its review has answered. No crate is written here with its
`cave-home-`.

**(a) What is over.** 36 crates. They have 44,338 more lines behind a feature. The lane builds without
features, so those lines do not count. They stand under (c) and (d).

**(b) What goes over as it is.** Built like that, these crates need no library of others. The lane says why it cannot
take them yet:

- `apiserver-rs`, 8,121 lines: uses include! and include_bytes!, which Rattle does not know
- `pool`, 4 lines: is empty
- `portal`, 12,374 lines: takes files into the program that lie outside src
- `wearable`, 5 lines: is empty

**(c) The cuts, best first.** A cut moves the free files of a crate into a core that the lane compiles. Each one is
chosen after those above it are done. "Elsewhere" are free lines of other crates that waited for this cut alone, and
need one of their own. A crate that is not in the program is not the most urgent one.

|  | Crate | Lines | Elsewhere | Rattle then | In the program | Stays in the edge |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | orchestration | 4,313 | 0 | 18.2 % | yes | aes-gcm, hkdf, ml-kem, rand, sha2, zeroize |
| 2 | coredns-rs | 4,029 | 0 | 19.2 % | no | serde, serde_json, tokio |
| 3 | cni-flannel | 3,676 | 0 | 20.1 % | no | nix |
| 4 | zwave | 3,315 | 0 | 21.0 % | no | tokio |
| 5 | kubelet-rs | 2,006 | 0 | 21.5 % | yes | async-trait, hyper-util, parking_lot, thiserror, tokio, tonic, tower |
| 6 | calendar | 1,714 | 0 | 21.9 % | yes | jiff, parking_lot, percent-encoding, reqwest, serde, serde_json, sha2, thiserror, time, tokio, tracing, uuid |
| 7 | binary | 1,600 | 0 | 22.3 % | yes | futures, hyper, hyper-util, rustls, serde_json, sha2, socket2, subtle, time, tokio, tokio-rustls, tracing |
| 8 | lighting-wled | 1,494 | 0 | 22.7 % | yes | futures, http-body-util, hyper, hyper-util, parking_lot, serde, serde_json, thiserror, tokio, tokio-tungstenite, tracing |
| 9 | alarm | 1,342 | 0 | 23.1 % | yes | futures, parking_lot, serde, serde_json, thiserror, time, tokio, tracing |
| 10 | history | 1,337 | 0 | 23.4 % | yes | crc32fast, jiff, parking_lot, rustix, serde, serde_json, thiserror, tokio, tracing |
| 11 | configuration | 1,198 | 0 | 23.7 % | yes | granit-parser |
| 12 | mqtt | 1,105 | 0 | 24.0 % | yes | bytes, futures-util, rustix, socket2, subtle, thiserror, tokio, tokio-rustls, tokio-tungstenite, tracing |
| 13 | free-home | 851 | 247 | 24.2 % | yes | serde_json |
| 14 | vacuum | 1,098 | 0 | 24.5 % | yes | flate2, futures, parking_lot, reqwest, serde, serde_json, thiserror, time, tokio, tracing |
| 15 | zigbee-stick | 1,080 | 0 | 24.8 % | no | tokio |

30 smaller cuts bring 13,426 more lines, see the last table.

**(d) The edge, last.** What is tied to libraries of others becomes thin. Most of it stands in `automation` 22,271, `binary` 22,147, `matter` 15,699, `mqtt-discovery` 14,129, `mqtt` 13,870, `zigbee` 13,655.

## What would bring many over at once

So many lines come over when Rattle gets one of these libraries, or we do without it:

| Library | Lines that wait for it alone | More lines, after those above |
| --- | --- | --- |
| `thiserror` | 9,126 | 9,126 |
| `serde_json` | 4,714 | 6,771 |
| `serde` | 3,989 | 10,977 |
| `bytes` | 444 | 6,354 |
| `granit-parser` | 4,797 | 5,196 |
| `tokio` | 2,863 | 4,492 |
| `async-trait` | 0 | 3,813 |
| `parking_lot` | 873 | 10,759 |

## What this page cannot see

- It is an estimate from the text. No compiler has been asked about a line that is not over.
- A file is the smallest part. One derive ties a whole file, and a cut through a file can bring more.
- An `impl` in another file than its type. Both have to move together, or the `impl` changes.
- What a macro of ours names when it is used, build scripts, and what `include!` takes in.

## All crates

"Free" lines can move, in the step beside them. "Libraries" are those of others in a build with the default features,
"through" the crates of ours that bring "more" of them. "Apart" is how many others only tests, a build script or a
feature that is off need.

| Crate | Lines | Over | Free | Edge | Step | In the program | Libraries | Through | More | Apart |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| air-quality | 1,251 | 0 | 388 | 863 | 29 | yes | serde_json, thiserror, tokio, tracing | energy, hub | 20 | 0 |
| alarm | 2,692 | 0 | 1,342 | 1,350 | 9 | yes | parking_lot, serde, serde_json, thiserror, time, tokio, tracing | configuration, core, hub | 13 | 0 |
| apiserver-rs | 8,335 | 0 | 8,121 | 214 | as it is | yes | - | kine-rs | 1 | 2 |
| audio-mass | 1,270 | 1,270 | 0 | 0 | - | no | - | - | 0 | 0 |
| audio-mopidy | 1,198 | 1,198 | 0 | 0 | - | no | - | - | 0 | 0 |
| audio-snapcast | 1,799 | 1,799 | 0 | 0 | - | no | - | - | 0 | 0 |
| automation | 23,235 | 0 | 964 | 22,271 | 18 | yes | async-trait, fancy-regex, futures, granit-parser, jiff, minijinja, parking_lot, serde, serde_json, thiserror, time, tokio, tracing, ulid | - | 0 | 1 |
| backup | 4,421 | 0 | 0 | 4,421 | - | yes | age, jiff, rustix, serde, serde_json, sha2, tar, thiserror, tokio, tracing | hub | 14 | 1 |
| binary | 23,747 | 0 | 1,600 | 22,147 | 7 | yes | hyper, hyper-util, serde_json, sha2, socket2, subtle, time, tokio, tokio-rustls, tracing | air-quality, alarm, apiserver-rs, automation, backup, calendar, configuration, core, cover, devices, energy, esphome, finder, freeathome, garden, groups, helpers, history, household, hub, hue, hvac, kine-rs, knx, kubelet-rs, lighting-wled, lock, matter, mqtt, mqtt-discovery, notify, orchestration, portal-server, presence, solar-evcc, solar-forecast, solar-hoymiles, solar-sunspec, tls, unifi, vacuum, water, zigbee | 57 | 0 |
| calendar | 6,369 | 0 | 1,714 | 4,655 | 6 | yes | jiff, parking_lot, percent-encoding, reqwest, serde, serde_json, sha2, thiserror, time, tokio, tracing, uuid | automation, hub | 11 | 1 |
| camera | 1,167 | 1,167 | 0 | 0 | - | no | - | - | 0 | 0 |
| cluster | 1,169 | 1,169 | 0 | 0 | - | no | - | - | 0 | 0 |
| cni-flannel | 4,055 | 0 | 3,676 | 379 | 3 | no | nix | kine-rs | 1 | 0 |
| configuration | 3,190 | 0 | 1,198 | 1,992 | 11 | yes | granit-parser | - | 0 | 0 |
| containerd-rs | 1,611 | 1,611 | 0 | 0 | - | no | - | - | 0 | 0 |
| controller-manager-rs | 4,673 | 4,673 | 0 | 0 | - | yes | - | - | 0 | 0 |
| core | 3,396 | 0 | 0 | 3,396 | - | yes | deunicode, minijinja, parking_lot, serde, serde_json, serde_yaml, thiserror, time, tokio, unicode-normalization, uuid | - | 0 | 0 |
| coredns-rs | 5,177 | 0 | 4,029 | 1,148 | 2 | no | serde, serde_json, tokio | - | 0 | 0 |
| cover | 5,516 | 0 | 887 | 4,629 | 20 | yes | parking_lot, reqwest, rustls, serde, serde_json, thiserror, time, tokio, tracing | core, freeathome, hub | 19 | 3 |
| devices | 1,601 | 0 | 0 | 1,601 | - | yes | serde_json, tokio, tracing | hub, mqtt, tasmota | 28 | 0 |
| display | 888 | 888 | 0 | 0 | - | no | - | - | 0 | 0 |
| dns-adguard | 806 | 806 | 0 | 0 | - | no | - | - | 0 | 0 |
| dns-unbound | 1,249 | 1,249 | 0 | 0 | - | no | - | - | 0 | 0 |
| doorbell | 981 | 981 | 0 | 0 | - | no | - | - | 0 | 0 |
| energy | 3,047 | 0 | 227 | 2,820 | 34 | yes | base64, http-body-util, hyper, hyper-util, jiff, serde, serde_json, thiserror, time, tokio, tracing | hub | 13 | 0 |
| esphome | 6,968 | 0 | 785 | 6,183 | 21 | yes | base64, chrono, parking_lot, prost, serde_json, sha2, snow, thiserror, tokio, tracing | hub | 15 | 0 |
| files | 81 | 81 | 0 | 0 | - | yes | - | - | 0 | 0 |
| finder | 6,226 | 0 | 164 | 6,062 | 36 | yes | fastrand, http-body-util, hyper, hyper-util, if-addrs, parking_lot, quick-xml, serde, serde_json, socket2, thiserror, tokio, tracing | - | 0 | 0 |
| free-home | 1,561 | 0 | 851 | 710 | 13 | yes | serde_json | - | 0 | 0 |
| freeathome | 4,146 | 0 | 380 | 3,766 | 30 | yes | base64, futures-util, parking_lot, reqwest, ring, rustls, serde, serde_json, thiserror, time, tokio, tokio-tungstenite, tracing | core, free-home, hub, tls-provider | 15 | 3 |
| garden | 2,429 | 0 | 782 | 1,647 | 22 | yes | parking_lot, serde_json, time, tokio, tracing | hub | 15 | 0 |
| groups | 3,163 | 0 | 0 | 3,163 | - | yes | futures, parking_lot, serde_json, time, tracing | automation, configuration, core, hub | 15 | 0 |
| helm-controller-rs | 857 | 857 | 0 | 0 | - | no | - | - | 0 | 0 |
| helpers | 6,313 | 0 | 134 | 6,179 | 40 | yes | fancy-regex, futures, granit-parser, jiff, parking_lot, serde, serde_json, thiserror, time, tokio, tracing | automation, core, hub | 9 | 0 |
| history | 8,327 | 1,230 | 1,337 | 5,760 | 10 | yes | crc32fast, jiff, parking_lot, rustix, serde, serde_json, thiserror, tokio, tracing | hub | 13 | 0 |
| household | 2,022 | 0 | 934 | 1,088 | 19 | yes | parking_lot, serde, serde_json, thiserror, time, tokio, tracing, uuid | hub | 12 | 0 |
| hub | 9,911 | 0 | 1,025 | 8,886 | 16 | yes | futures, nix, parking_lot, regex, serde, serde_json, thiserror, time, tokio, tracing | automation, core | 10 | 0 |
| hue | 9,431 | 0 | 301 | 9,130 | 32 | yes | async-trait, parking_lot, reqwest, ring, rustls, serde, serde_json, thiserror, time, tokio, tracing | core, hub, tls-provider | 14 | 2 |
| hue-bridge-emu | 2,265 | 0 | 135 | 2,130 | 39 | no | parking_lot, rand, serde, serde_json, thiserror, tokio, uuid | - | 0 | 0 |
| hvac | 8,499 | 906 | 65 | 7,528 | 43 | yes | base64, reqwest, ring, serde, serde_json, thiserror, tokio, tracing | hub, mqtt | 25 | 0 |
| integrations | 1,169 | 1,169 | 0 | 0 | - | no | - | - | 0 | 0 |
| jarvis | 2,975 | 0 | 0 | 2,975 | - | no | async-trait, parking_lot, serde, serde_json, thiserror, tokio | - | 0 | 0 |
| kine-rs | 5,719 | 2,549 | 105 | 3,065 | 41 | yes | rusqlite | - | 0 | 9 |
| klipper-lb-rs | 1,153 | 1,153 | 0 | 0 | - | no | - | - | 0 | 0 |
| knx | 11,851 | 3,391 | 0 | 8,460 | - | yes | futures, granit-parser, serde_json, socket2, time, tokio, tracing | automation, hub | 14 | 0 |
| kube-proxy-rs | 2,310 | 0 | 1,005 | 1,305 | 17 | no | async-trait, base32, nix, parking_lot, sha2, thiserror, tokio | - | 0 | 0 |
| kubelet-rs | 5,809 | 0 | 2,006 | 3,803 | 5 | yes | async-trait, parking_lot, thiserror, tokio | - | 0 | 8 |
| lighting-wled | 4,745 | 0 | 1,494 | 3,251 | 8 | yes | futures, http-body-util, hyper, hyper-util, parking_lot, serde, serde_json, thiserror, tokio, tokio-tungstenite, tracing | hub | 13 | 0 |
| lock | 4,170 | 420 | 442 | 3,308 | 28 | yes | http-body-util, hyper, hyper-util, parking_lot, serde_json, sha2, thiserror, time, tokio, tracing | hub, mqtt | 25 | 0 |
| matter | 15,855 | 0 | 156 | 15,699 | 38 | yes | aes, async-trait, ccm, hkdf, hmac, mdns-sd, p256, parking_lot, pbkdf2, rand, serde, serde_json, sha2, thiserror, time, tokio, tracing | hub | 12 | 1 |
| mobile | 30 | 30 | 0 | 0 | - | no | - | - | 0 | 0 |
| mqtt | 14,975 | 0 | 1,105 | 13,870 | 12 | yes | bytes, rustix, subtle, thiserror | - | 0 | 8 |
| mqtt-discovery | 14,830 | 0 | 701 | 14,129 | 25 | yes | minijinja, regex, serde, serde_json, thiserror, time, tokio, tracing | hub, mqtt | 23 | 0 |
| node-discovery | 1,445 | 1,445 | 0 | 0 | - | no | - | - | 0 | 0 |
| notify | 8,397 | 1,081 | 45 | 7,271 | 45 | yes | argon2, base64, form_urlencoded, futures-util, getrandom, granit-parser, http-body-util, hyper, hyper-util, lettre, parking_lot, reqwest, serde, serde_json, sha2, socket2, thiserror, time, tokio, tokio-tungstenite, tracing | automation, core, hub | 12 | 2 |
| orchestration | 5,605 | 0 | 4,313 | 1,292 | 1 | yes | aes-gcm, hkdf, ml-kem, rand, sha2, zeroize | - | 0 | 0 |
| pool | 4 | 0 | 4 | 0 | as it is | no | - | - | 0 | 0 |
| portal | 12,374 | 0 | 12,374 | 0 | as it is | yes | - | - | 0 | 0 |
| portal-server | 6,966 | 0 | 157 | 6,809 | 37 | yes | hyper, hyper-util, parking_lot, serde, serde_json, sha2, socket2, subtle, thiserror, time, tokio, tokio-rustls | hub, sign-in, tls | 20 | 0 |
| presence | 2,013 | 0 | 0 | 2,013 | - | yes | parking_lot, serde_json, thiserror, time, tokio, tracing | automation, hub | 14 | 0 |
| scheduler-rs | 4,041 | 0 | 782 | 3,259 | 23 | no | async-trait, parking_lot, thiserror, tokio | - | 0 | 0 |
| shelly | 8,386 | 0 | 495 | 7,891 | 27 | no | base64, futures, http-body-util, hyper, hyper-util, parking_lot, serde, serde_json, sha2, thiserror, time, tokio, tokio-tungstenite, tracing | hub | 12 | 0 |
| sign-in | 975 | 580 | 0 | 395 | - | yes | - | - | 0 | 2 |
| solar-evcc | 1,817 | 943 | 0 | 874 | - | yes | futures, serde_json, thiserror, tokio, tokio-tungstenite, tracing | energy, hub | 19 | 0 |
| solar-forecast | 1,913 | 1,017 | 0 | 896 | - | yes | granit-parser, serde, serde_json, thiserror, time, tokio, tracing | energy, hub | 17 | 0 |
| solar-hoymiles | 1,632 | 873 | 0 | 759 | - | yes | serde_json, thiserror, tokio, tracing | energy, hub | 20 | 0 |
| solar-sunspec | 3,063 | 1,460 | 0 | 1,603 | - | yes | parking_lot, serde_json, thiserror, tokio, tracing | energy, hub | 19 | 0 |
| stick-port | 227 | 0 | 0 | 227 | - | yes | rustix, tokio | - | 0 | 0 |
| tasmota | 1,866 | 0 | 202 | 1,664 | 35 | yes | serde_json, thiserror | - | 0 | 1 |
| tesla | 2,664 | 0 | 373 | 2,291 | 31 | no | async-trait, parking_lot, serde, serde_json, thiserror, tokio | - | 0 | 0 |
| tls | 1,529 | 0 | 0 | 1,529 | - | yes | parking_lot, rcgen, ring, rustls, thiserror, time, tokio-rustls, x509-parser | tls-provider | 2 | 1 |
| tls-provider | 112 | 0 | 0 | 112 | - | yes | ring, rustls, rustls-webpki, zeroize | - | 0 | 0 |
| tracker | 2,304 | 0 | 0 | 2,304 | - | no | chrono, clap, serde, serde_json, serde_yaml, thiserror | - | 0 | 1 |
| traefik-rs | 4,550 | 2,125 | 642 | 1,783 | 26 | no | base64, bytes, flate2, futures-util, http, http-body-util, hyper, hyper-util, percent-encoding, prometheus-client, rcgen, ring, rustls, rustls-pki-types, serde, serde_json, sha1, sha2, subtle, tokio, tokio-rustls | tls-provider | 2 | 0 |
| tries | 443 | 443 | 0 | 0 | - | yes | - | - | 0 | 0 |
| unifi | 10,160 | 0 | 0 | 10,160 | - | yes | async-trait, base64, flate2, futures-util, parking_lot, reqwest, ring, rustls, serde, serde_json, thiserror, time, tokio, tokio-tungstenite, tracing, url | hub, tls-provider | 14 | 3 |
| unifi-access | 1,537 | 1,537 | 0 | 0 | - | yes | - | - | 0 | 0 |
| unifi-network | 1,272 | 1,272 | 0 | 0 | - | yes | - | - | 0 | 0 |
| unifi-protect | 1,400 | 1,400 | 0 | 0 | - | yes | - | - | 0 | 0 |
| unifi-talk | 1,275 | 1,275 | 0 | 0 | - | no | - | - | 0 | 0 |
| vacuum | 6,810 | 0 | 1,098 | 5,712 | 14 | yes | flate2, parking_lot, reqwest, serde, serde_json, thiserror, tokio, tracing | core, hub, mqtt | 25 | 0 |
| voice | 1,958 | 1,958 | 0 | 0 | - | no | - | - | 0 | 0 |
| water | 3,442 | 0 | 774 | 2,668 | 24 | yes | http-body-util, hyper, hyper-util, md-5, parking_lot, serde, serde_json, thiserror, time, tokio, tracing | hub | 13 | 0 |
| wearable | 5 | 0 | 5 | 0 | as it is | no | - | - | 0 | 0 |
| weather | 1,537 | 0 | 48 | 1,489 | 44 | no | flate2, parking_lot, reqwest, serde, serde_json, thiserror, time, tokio, tracing | automation, hub | 13 | 1 |
| wellness | 809 | 809 | 0 | 0 | - | no | - | - | 0 | 0 |
| zigbee | 13,915 | 0 | 260 | 13,655 | 33 | yes | aes, async-trait, bytes, getrandom, parking_lot, serde, serde_json, thiserror, time, tokio, tracing | hub, stick-port | 13 | 0 |
| zigbee-stick | 1,933 | 0 | 1,080 | 853 | 15 | no | tokio | - | 0 | 0 |
| zwave | 4,217 | 0 | 3,315 | 902 | 4 | no | tokio | stick-port | 1 | 1 |
| zwave-stick | 521 | 0 | 68 | 453 | 42 | no | tokio | - | 0 | 0 |
