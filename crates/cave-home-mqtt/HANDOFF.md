# cave-home-mqtt — MQTT 5.0 broker handoff

Clean-room MQTT 5.0 broker built on `feature/mqtt-clean-room` (worktree
`../cave-home-mqtt-broker`, based on the honest-uplift HEAD `ae73672`,
which already carried the complete MQTT 3.1.1 wire codec).

## Licensing / clean-room posture

Upstream Eclipse Mosquitto is **EPL-2.0 / EDL-1.0** — incompatible with
the Apache-2.0 unified binary. **No Mosquitto source was read.** Every
type and test was derived from the published OASIS specs:

- *OASIS MQTT Version 3.1.1 (Plus Errata 01)*
- *OASIS MQTT Version 5.0*

Clean-room evidence is the git history itself: strict TDD, where a
`test(...)` commit with a failing/non-compiling test precedes every
`feat(...)` implementation commit, and each test names the spec section
it was designed from. See **TDD log** below and `parity.manifest.toml`
(`[[spec_section]]` / `[[spec_test]]` map code ↔ cited spec, never to
Mosquitto's EPL test suite).

## What shipped

| Layer | Module | Notes |
|-------|--------|-------|
| 3.1.1 codec | `codec.rs`, `packet.rs` | all 14 control packets (pre-existing base) |
| 3.1.1 server side | `v311/inbound.rs`, `v311/outbound.rs` | whole CONNECT (§3.1), the checks a server owes a client's packets, mapping to and from the broker's 5.0 packets — see **MQTT 3.1.1 clients** |
| 5.0 properties | `v5/property.rs` | §2.2.2 — 27 identifiers, dup detection, each property only in the packets Table 2-4 lists it for |
| limits | `limits.rs` | properties in one block, topic filters in one packet — see **Network connections**; what a session keeps and how many are stored — see **Sessions**; how many retained messages are kept — see **Retained messages**; how many connections there are — see **Network connections** |
| 5.0 reason codes | `v5/reason.rs` | §2.4 full table + error classification |
| 5.0 wire types | `v5/wire.rs` | §1.5 cursor primitives |
| 5.0 packets | `v5/packet.rs`, `v5/codec.rs` | all 15 incl. AUTH; sub options; compact acks |
| topic matching | `broker/topic.rs` | §4.7 +/#, §4.7.2 $-shield, §4.8.2 shared subs |
| retained | `broker/retain.rs` | §3.3.1.3 store + zero-length clear, Message Expiry Interval, a limit — see **Retained messages** |
| auth/ACL | `broker/auth.rs` | §3.1.3.5/6 creds + ordered topic ACL — see **Topic rules** |
| sessions | `broker/session.rs`, `broker/outgoing.rs`, `broker/away.rs`, `backlog.rs` | §4.1/§4.3 QoS state, flow control, what waits and for how long — see **Sessions** |
| router | `broker/mod.rs` | full QoS 0/1/2 both ways, LWT, takeover, No Local |
| hooks | `broker/hooks.rs` | automation seam: observe + veto publish |
| metrics | `metrics.rs` | counters/gauges + Prometheus exposition |
| place on disk | `broker/kept.rs`, `storage/*`, `runtime/saving.rs` (feature) | what is there after a restart, and what a power cut costs — see **After a restart** |
| bridge | `bridge.rs` | Mosquitto `topic` directive parse + prefix mapping |
| runtime | `runtime/*` (feature) | TCP + TLS (rustls/ring) + WebSocket (§6); MQTT 5.0 and 3.1.1 clients side by side |
| client inside the process | `runtime/local.rs`, `runtime/mailbox.rs` (feature); `Broker::{connect_local,publish_local}` | how the hub hears its devices and speaks to them — see **Clients inside the process** |

The broker decision core is **I/O-free**: `Broker::{connect,handle,
network_disconnect}` take packets and return `Action::{Send,Drop}` for
the transport to apply. It has no clock: `Broker::advance` tells it the
time, and `Broker::next_due` says when it wants to be told next. This is
what makes QoS 1/2 handshakes, retained delivery, persistent sessions, LWT
and everything that takes time unit-testable without sockets.

## Acceptance criteria

- ✅ `cargo test -p cave-home-mqtt` — **539** unit/integration tests pass, 119
  of them on sessions, Wills and topic rules (`tests/sessions/`) and 37 on what
  is there after a restart (`tests/storage/`).
- ✅ `cargo test -p cave-home-mqtt --features runtime` — **+371** runtime
  tests (framing, and e2e over sockets: TCP, TLS handshake, WebSocket,
  QoS 1 round-trip, persistent session over the wire; 31 of them drive
  the listeners with MQTT 3.1.1 bytes; 30 cover refused CONNECT, session
  takeover and the maximum packet size for both versions on every
  listener; 22 a property in the wrong packet, the limits on one packet
  and the wait for CONNECT; 4 the memory a decoded packet takes; 46 what
  waits for a connection, the time closing takes and a WebSocket message
  of many packets, 3 of them by the memory it takes; 7 a connection that
  stalls, 6 of them for both versions on every listener; 12 the Will of a
  connection whose session is taken over; 2 a session that the takeover
  ends; 17 Keep Alive: 6 over sockets for both versions on every
  listener, 2 over a stream in memory, 8 the period and the registry
  without sockets or a clock, 1 a wait that begins after the end of the
  period; 9 the stop of a server: 6 over sockets on every listener, 3 the
  registry; 11 what a listener does after an error of `accept`; 47 the
  client inside the process: 30 next to devices of both versions over TCP,
  13 its mailbox, 3 the lock of the registry and the length of a packet, 1
  the memory it holds; 42 the sessions and the retained messages: 34 over TCP
  for devices of both versions, 3 the timer, 1 a line of the log, 4 the memory
  of what is kept; 7 a call that is begun and left, a hook that panics, and turns
  for everybody; 13 the time that wrong passwords take; 28 what is there after a
  restart of the server, 16 of them
  with real files, slow and broken disks and a program that is killed, and the
  limits on connections, subscriptions and unreleased messages, a hook that
  panics on a packet). 910 total; the
  tests of the wait for
  CONNECT take about 17 seconds, those of `tests/runtime_backlog.rs` about 20,
  those of a connection that stalls about 25,
  those of Keep Alive about 9, those of the client inside the process about 3,
  those of the sessions about 6, those of the stop about 1. CI's workspace
  build enables `runtime` since `cave-home-binary` runs the broker (feature
  unification), so its `check`, `clippy` and `test` jobs build and run the
  listeners twice: in the workspace step, and in a second step that names the
  feature for this crate.
- ✅ MQTT 5.0 conformance-style codec tests (every packet round-trips;
  level-4 / reserved-bit / unknown-property / malformed-frame rejections).
- ✅ QoS 0/1/2 round-trip tests (both the in-core router and over real
  TCP).
- ✅ TLS connection test (rcgen self-signed cert → rustls acceptor →
  tokio-rustls client handshake → CONNECT/CONNACK).
- ✅ Persistent session test (core + over-the-wire resume delivery).
- ✅ `cargo clippy -p cave-home-mqtt --features runtime --all-targets` —
  no errors (pedantic/nursery warnings match the crate baseline).

## Clean-room LOC report (spec-referenced, no Mosquitto source)

Production Rust, by area (inline `#[cfg(test)]` mods included per file):

```
 src/codec.rs           714   3.1.1 wire codec        (base)
 src/v5/codec.rs        730   5.0 packet codec        §3.1-§3.15
 src/broker/mod.rs      996   broker router           §3.x/§4
 src/v5/property.rs     300   properties              §2.2.2
 src/packet.rs          244   3.1.1 packet types      (base)
 src/runtime/mod.rs     239   hub + listeners         §6/§2.1.4
 src/bridge.rs          228   bridge mapping          (Mosquitto cfg compat)
 src/v5/packet.rs       228   5.0 packet types        §3
 src/broker/topic.rs    186   wildcard matcher        §4.7/§4.8.2
 src/v5/reason.rs       173   reason codes            §2.4
 src/broker/auth.rs     170   auth + ACL              §3.1.3.5/6
 src/broker/hooks.rs    203   automation seam         (cave-home)
 src/metrics.rs         145   metrics + prometheus    -
 src/v5/wire.rs         138   wire primitives         §1.5
 src/broker/retain.rs   106   retained store          §3.3.1.3
 src/runtime/ws.rs       85   websocket adapter       §6
 src/broker/session.rs   84   session state           §4.1/§4.3
 src/runtime/frame.rs    71   async framing           §2.1.4
 src/runtime/tls.rs      32   rustls acceptor         -
 tests/runtime.rs       231   e2e socket tests        -
```

Added with MQTT 3.1.1 client support (`wc -l` on 2026-12-09, tests
included; the figures above are older and were not re-measured):

```
 src/v311/inbound.rs   1113   3.1.1 CONNECT + client packets   §3.1-§3.14
 src/v311/outbound.rs   458   5.0 packets in 3.1.1 form        §3.2-§3.13
 src/v311/mod.rs         43   module overview
 src/runtime/v311.rs    205   3.1.1 connections on the listeners
 tests/runtime_v311.rs 1181   e2e socket tests, 3.1.1 bytes
 tests/v311_flow.rs     292   3.1.1 bytes through the broker, no sockets
```

`parity.manifest.toml`: `test_port_ratio = 0.0` — **zero** tests ported;
all designed from spec. `fill_ratio = 0.78` against the target slice of a
usable embedded MQTT 5.0 broker, `fill_ratio_full_spec = 0.55` against
the whole Mosquitto feature surface.

## MQTT 3.1.1 clients

A client whose CONNECT names protocol "MQTT" at level 4 is served next to
MQTT 5.0 clients on every listener. Nothing of Mosquitto was read for
it; the reference is the OASIS Standard *MQTT Version 3.1.1* (29 October
2014), and *MQTT Version 5.0* where the two meet.

**How it is built.** The broker core still speaks 5.0 packets only.
`v311::inbound` checks each frame of a 3.1.1 client and returns the 5.0
packet for the broker; `v311::outbound` turns the broker's 5.0 packets
into 3.1.1 packets. Both are I/O-free and part of the default build. The
runtime reads the first frame of a connection raw
(`runtime::frame::read_frame`), lets `v311::opening` classify it, and
serves a 3.1.1 connection in `runtime/v311.rs`. The lenient 3.1.1 codec
(`codec.rs`, pinned by `tests/wire_v311.rs`) is unchanged and used for the
packet bodies and for encoding.

**Protocol name and level** (§3.1.2.1, §3.1.2.2):

| first frame | answer |
|---|---|
| CONNECT, "MQTT", level 4 | served as MQTT 3.1.1 |
| CONNECT, "MQTT", level 5 | served as MQTT 5.0, as before |
| CONNECT, "MQTT", any other level | CONNACK return code 0x01, then closed `[MQTT-3.1.2-2]` |
| CONNECT, another protocol name (`MQIsdp`, …) | closed without a CONNACK `[MQTT-3.1.2-1]` |
| anything else | closed without a reply `[MQTT-3.1.0-1]` |

**Clean Session on the 5.0 session model.** Clean Session 1 → Clean
Start 1 without a Session Expiry Interval (the session ends with the
connection, `[MQTT-3.1.2-6]`). Clean Session 0 → Clean Start 0 with
Session Expiry Interval 0xFFFFFFFF, "the Session does not expire" (5.0
§3.1.2.11.2), because the broker drops a session with interval 0 at
disconnect and `[MQTT-3.1.2-4]` wants it stored. (The non-normative
comment in 5.0 §3.1.2.11.2 equates Clean Session 0 with "no Session
Expiry Interval"; taken literally that would lose the session.) Such a
session has no end of its own. It ends when the client begins a new one, or
when too much is stored (see **Sessions**). Sessions are keyed by client
identifier only, so a client can resume or take over a session with the
other protocol version.

**CONNACK return codes** (§3.2.2.3) from the broker's Reason Codes:
0x00 → 0x00; 0x84 → 0x01; 0x85 → 0x02; 0x88, 0x89 → 0x03; 0x86 → 0x04;
0x87, 0x8A, 0x8C → 0x05; any other Reason Code → closed without a
CONNACK `[MQTT-3.2.2-6]`. 0x01, and 0x02 for a zero-length client
identifier with Clean Session 0 (`[MQTT-3.1.3-8]`), are decided before the
broker is asked. The broker itself answers 0x00, 0x86, 0x85 for an
identifier that belongs to the clients inside the process
(`[MQTT-3.1.3-9]`), or 0x87 for a Will where the client may not publish, so
0x03 exists in the table but cannot be observed today.

**SUBACK return codes** (§3.9.3): 0x00, 0x01, 0x02 as granted; every
other Reason Code (not authorized, …) → 0x80.

**What 3.1.1 cannot carry.** Properties are dropped from every packet
sent to a 3.1.1 client (Payload Format Indicator, Message Expiry
Interval, Content Type, Response Topic, Correlation Data, User
Properties, Subscription Identifiers, Topic Alias, Reason String,
Assigned Client Identifier). Reason Codes of PUBACK / PUBREC / PUBREL /
PUBCOMP / UNSUBACK are dropped, so a refused PUBLISH is acknowledged like
an accepted one (`[MQTT-3.3.5-2]`). A PUBLISH without a topic name — a
5.0 Topic Alias the broker did not resolve; today the broker refuses such
a PUBLISH before routing it — a server-sent DISCONNECT and AUTH close the
3.1.1 connection without a packet. A 3.1.1 subscription gets No Local 0,
Retain As Published 0, Retain Handling 0. A message from a 3.1.1 client
reaches 5.0 subscribers with an empty property block.

**Protocol violations** close the Network Connection (`[MQTT-4.8.0-1]`),
and the Will is published (§3.1.2.5): reserved fixed-header flags, a
second CONNECT, packets only a server sends, acknowledgements that are
not exactly a packet identifier, both QoS bits, DUP at QoS 0, packet
identifier 0, invalid Topic Names and Topic Filters (a misplaced
wildcard in SUBSCRIBE closes the connection rather than earning 0x80),
ill-formed UTF-8, U+0000. A CONNECT that breaks §3.1 is closed without a
CONNACK (`[MQTT-3.1.4-1]`). Over WebSocket a text frame closes a 3.1.1
connection (`[MQTT-6.0.0-1]`); the 5.0 path still reads text frames as
bytes.

**Keep Alive** is kept for 3.1.1 clients as for 5.0 clients
(`[MQTT-3.1.2-24]`; see **Network connections**): a client that lets one
and a half times its Keep Alive pass without a control packet is closed,
without a packet, and its Will is published.

**Not done.** The protocol name `MQIsdp` (MQTT 3.1). Whatever the broker
core does not do for 5.0 clients it does not do for 3.1.1 clients either.

## Network connections (runtime)

What the listeners do with a network connection as such, the same for 5.0
and 3.1.1 clients on TCP, TLS and WebSocket (`runtime/mod.rs`, pinned by
`tests/runtime_connections.rs`, `tests/runtime_backlog.rs`,
`tests/runtime_keep_alive.rs` and the `tests/runtime_memory*.rs`).

**Errors of `accept`.** A `serve_*` call ends when the server is stopped, or
with an error of `accept` that says that the listening socket itself cannot
be used. Every other error passes, and the listener goes on
(`runtime/accept.rs`; the sorting is after accept(2)):

| the error is about | errors | the listener |
|---|---|---|
| one connection, and is gone together with it | ECONNABORTED, EINTR and the network errors of a new TCP/IP connection: ENETDOWN, EPROTO, ENOPROTOOPT, EHOSTDOWN, ENONET, EHOSTUNREACH, ENETUNREACH, ECONNRESET, ETIMEDOUT | accepts again at once |
| the listening socket | EBADF, EFAULT, EINVAL, ENOTSOCK, EOPNOTSUPP; an error without a number, which is Tokio's when the runtime of the listener is gone | ends with the error |
| something else: no file descriptor (EMFILE, ENFILE), buffer or memory (ENOBUFS, ENOMEM) at the moment, a firewall rule (EPERM), whatever is not known | accepts again after a pause |

The pause is 10 ms at first, twice as long each time up to a second, and 10
ms again after a connection. In the meantime the open connections are served
and new ones wait in the queue of the listening socket; a stop ends the pause
at once. What was decided:

- *The closed list is that of the errors that end a listener.* accept(2)
  leaves the list of what passes open ("Various Linux kernels can return
  other errors"). An error that is wrongly taken to pass costs an attempt a
  second; one that is wrongly taken to be the end costs the listener.
- *What is not known to belong to one connection is waited out,* so that an
  error that stays does not keep the listener busy.
- *Nobody is told that a listener waits.* The log of the server has two kinds
  of lines, about something else (see **Sessions** and **Retained messages**).
  The hub program has a line in its log for its own port only.

The pins are the tests in `runtime/accept.rs`, and
`crates/cave-home-binary/tests/program.rs` with the hub program as a process.

**One connection speaks for a client.** The broker core knows clients by
client identifier. The runtime keeps the broker and the registry of
connections under one lock, and every call into the broker names the
connection it comes from. A packet from a connection that is not the
registered one any more does not reach the broker; the end of such a
connection has no consequences.

**The lock is not awaited** (`Hub::enter`). What is done with the broker is
done at once, and nothing is awaited under the lock, so everybody has it for a
moment only. A lock that is awaited belongs to whoever has waited for it
longest, also when that is a call nobody polls any more. A program may well
begin a `publish` next to `next` in a `select!` and turn to something else; it
would hold up every device until it comes back to it. So a call either has been
carried out or has not touched the lock.

- *Turns.* A connection with a great many packets and a program that publishes in
  a loop first give the other tasks their turn (`consume_budget`), the writers of
  the connections above all.
- *`Server::stop` has stopped the server when it is polled for the first time.*
  What it waits for afterwards is the end of the tasks. A stop whose future is
  dropped has closed everything all the same.
- *A hook runs under this lock* (`BrokerHook`). It must not call the broker, the
  server or a client inside the process: the call would wait for the hook, and
  the hook for the call. It leaves word in a channel, and whoever reads that
  publishes.
- *A hook that panics* costs what it was asked about and nothing else. The
  message of a device is refused with 0x83 (Implementation specific error, 5.0
  §3.4.2.1; a 3.1.1 client is answered as always), and the device is served as
  before. `publish` of a client inside the process panics. What a hook is only
  told of (a client connects, subscribes, leaves) has happened whatever the hook
  does with it.

The pins are `tests/runtime_turns.rs` and the tests in `runtime/local.rs`.

**A refused CONNECT** is answered (CONNACK) and closed on the connection
it arrived on (5.0 `[MQTT-3.2.2-7]`, 3.1.1 `[MQTT-3.2.2-5]`). A connected
client with the same client identifier is not touched. What a CONNECT can be
refused for is looked at in this order: the sign-in, a client identifier that
belongs to the clients inside the process, a Receive Maximum or Maximum Packet
Size of 0, the Will (see **Sessions**).

**Session takeover** (an accepted CONNECT for a connected client
identifier): the existing connection leaves the registry at once and is
closed — a 5.0 client is sent DISCONNECT with Reason Code 0x8E first (5.0
`[MQTT-3.1.4-3]`), a 3.1.1 client gets no packet (3.1.1
`[MQTT-3.1.4-2]`). The old connection is not read from that moment on,
and its socket is given up as a whole (see **Closing** below).

**The Will of the connection that is taken over** is published at the
takeover, once (5.0 `[MQTT-3.1.4-3]`, 3.1.1 `[MQTT-3.1.2-8]`). The broker
core decides (`Broker::connect` → `take_over`) and returns it after the
Drop and the CONNACK:

| the takeover | the Will of the existing connection |
|---|---|
| ends the session: Clean Start 1 on the new CONNECT, or Session Expiry Interval 0 or absent on the existing connection | published, whatever its Will Delay Interval (5.0 §3.1.4) |
| session continues, Will Delay Interval 0 or absent (every 3.1.1 Will) | published: the network connection is closed |
| session continues, Will Delay Interval above 0 | not published, discarded (5.0 `[MQTT-3.1.3-9]`) |

A session that continues and is subscribed to the Will topic is sent the
Will on the new connection, after its CONNACK (5.0 `[MQTT-3.2.0-1]`). The
registry queues the Will to the connections of the other subscribers once
the new connection is registered; the end of the old connection publishes
nothing more, and the Will of the new CONNECT is published when the new
connection ends. The same table holds for a Will that is still held back
when its client connects again, and for a client that sends DISCONNECT with
its Will (0x04) and is back before the broker has heard of the end of the
old connection. What becomes of the Will when a connection is lost is in
**Sessions**.

**The session of the connection that is taken over** ends at the
takeover when the new CONNECT has Clean Start 1, or when the existing
connection has a Session Expiry Interval of 0 or none: such a session
"ends when the Network Connection is closed" (5.0 §3.1.2.11.2), and the
takeover closes it (5.0 §3.1.4). A 3.1.1 session started with Clean
Session 1 is one of these (3.1.1 `[MQTT-3.1.2-6]`; the adapter maps it
onto Clean Start 1 without a Session Expiry Interval). `take_over`
removes the session with everything in it: subscriptions, the messages
sent to the client and not acknowledged, the QoS 2 messages received from
it and not released, the packet identifiers in use. The new CONNECT
starts a new session; with Clean Start 0 or Clean Session 0 its CONNACK
has Session Present 0 (5.0 `[MQTT-3.2.2-3]`, 3.1.1 `[MQTT-3.2.2-3]`), and
the new connection is sent nothing of the old session.

| the existing connection | the new CONNECT | the session |
|---|---|---|
| any | Clean Start 1 / Clean Session 1 | ends; Session Present 0 |
| Session Expiry Interval 0 or absent / Clean Session 1 | Clean Start 0 / Clean Session 0 | ends; Session Present 0 |
| Session Expiry Interval above 0 / Clean Session 0 | Clean Start 0 / Clean Session 0 | continues; Session Present 1, subscriptions kept |

The interval that counts is the one of the existing connection, that is
of the latest CONNECT of the session: a stored session that was resumed
without a Session Expiry Interval ends at the next takeover, and the
interval the new CONNECT asks for applies to the session that follows.
The session that ends is removed without a disconnect being counted or
reported to the hook: a takeover still counts as one more connected
client, and the hook sees it as a second connect
(`tests/broker_flow.rs::a_takeover_currently_counts_as_one_more_connected_client`,
`::the_hook_sees_a_takeover_as_a_second_connect`).

**Maximum packet size.** `Server::with_max_packet_size(bytes)`, default
`DEFAULT_MAX_PACKET_SIZE` = 8 MiB (the protocol allows 268 435 460 bytes;
8 MiB leaves room for camera snapshots in the low megabytes). The size of
a packet, fixed header included (5.0 §2.1.4, §3.2.2.3.6), is known from
its fixed header. A packet that is announced larger is not read:

| who announces it | answer |
|---|---|
| a connection before CONNECT | closed without a reply |
| a 5.0 client | DISCONNECT with Reason Code 0x95 (Packet too large), closed; Will published |
| a 3.1.1 client | closed (`[MQTT-4.8.0-1]`); Will published |

5.0 clients are told the limit in the CONNACK property Maximum Packet
Size (0x27); a refusing CONNACK carries no properties. On the WebSocket
listener the same number is the WebSocket library's limit for a frame and
for a message. The limit is for what the server receives. What it sends
keeps to the Maximum Packet Size of a 5.0 client (§3.1.2.11.4): a message
whose packet would be larger is left out, "as if it had completed sending"
it (`[MQTT-3.1.2-25]`), and the metrics count it. 0 is a Protocol Error.

**Memory before the bytes arrive.** The buffer of a frame grows with the
bytes received (`runtime/frame.rs`: steps of 16 KiB, capacity at most
twice what has arrived and never more than the packet). The WebSocket
buffer holds received bytes only: at most one incomplete packet and one
message. Before a CONNECT has been accepted, nothing but a CONNECT is
decoded.

**A property in its packet.** 5.0 §2.2.2.2: a packet with a property
identifier that is not valid for its packet type is a Malformed Packet.
`v5::PropertyBlock` names the 14 places of a property block (13 packets
and the Will Properties) with the properties of each, from §3.1.2.11 …
§3.15.2.2; `decode_v5` refuses a block at the first identifier that is
not of its place and decodes nothing behind it. `tests/property_table_v5.rs`
holds Table 2-4 typed in on its own and checks all 27 × 14 cells. Only
User Property repeats everywhere; Subscription Identifier repeats in a
PUBLISH and appears once in a SUBSCRIBE. The listeners treat such a
packet like every packet they cannot decode: a CONNECT is closed without
a CONNACK, a later packet closes the connection without a DISCONNECT and
the Will is published. (§4.13.1 allows a CONNACK and says SHOULD for a
DISCONNECT with Reason Code 0x81; neither is sent for any malformed
packet yet.)

**Limits on one packet.** What may repeat in one packet as often as it
has room is counted while it is decoded, and nothing behind a limit is
decoded (`limits::DecodeLimits`, the `_within` decoders):

| limit | default | set with |
|---|---|---|
| properties in one property block (CONNECT and Will Properties are two) | 256 | `Server::with_max_properties` |
| topic filters in one SUBSCRIBE or UNSUBSCRIBE, 5.0 and 3.1.1 | 1024 | `Server::with_max_topic_filters` |

Neither standard has such limits, so a packet above one is not
malformed; 5.0 has Reason Code 0x97 (Quota exceeded) for a limit of the
implementation:

| who sends it | answer |
|---|---|
| a 5.0 CONNECT | CONNACK 0x97 without properties, closed; the broker has not seen it |
| a 5.0 client | DISCONNECT 0x97, closed; Will published |
| a 3.1.1 client | closed (3.1.1 §4.8); Will published |

A client with more topic filters sends them in several packets. With
these limits a packet of the maximum packet size made of the smallest
thing it can repeat takes memory for its frame and little else; four
tests measure that (`tests/runtime_memory_*.rs`, one binary each because
the peak resident memory of a process never goes down; `tests/memory/mod.rs`).

**How many connections there are** (`runtime/seats.rs`; pinned by
`tests/runtime_sessions/connections.rs`).

| limit | default | set with | why |
|---|---|---|---|
| altogether | 512 | `Server::with_max_connections` | two hundred devices, each once more while the server has not noticed that a connection is lost, and a hundred for apps; a program has 1024 file descriptors unless it asks for more |
| from one address | 256 | `Server::with_max_connections_per_address` | half of all: whatever one device does, the others have room, and a home that has one address altogether (a second router, a container) still fits |

A connection counts from `accept` until its socket is closed. The client of one
that is too many is heard out up to its CONNECT and told:

| | altogether | from this address |
|---|---|---|
| 5.0 (§3.2.2.2) | CONNACK 0x89, Server busy | CONNACK 0x97, Quota exceeded |
| 3.1.1 (§3.2.2.3) | CONNACK 0x03, Server unavailable | the same |

- *A client identifier that is connected takes the place of its connection,* also
  above the limits. A device whose connection was cut does not have to wait until
  the server has noticed.
- *Who cannot sign in is told that,* 0x86 as always, and not whether there is room
  or whether a client identifier is connected.
- *32 of these are heard out at a time.* A device that has its place back is not one
  of them any more, so a whole home can come back at once. With the connections
  that are being closed there are never more than twice the limit and 32. Any
  others are closed at once without a
  packet.
- *The log has one line* for each of the two limits when it is reached, and the
  next one when half of the places have been free.
- An IPv6 address counts as it is, and not its network: all devices of a home
  have the same one.

**The wait for CONNECT.** `Server::with_connect_timeout(duration)`,
default `DEFAULT_CONNECT_TIMEOUT` = 10 seconds (5.0 §3.1.4 and 3.1.1
§3.1.4: "a reasonable amount of time"). One deadline for each network
connection, from the moment the listener accepts it until a whole CONNECT
has been read: it covers the TLS handshake, the WebSocket upgrade and a
CONNECT that arrives in pieces, and bytes that arrive do not move it.
When it passes the connection is closed without a packet. After the
CONNECT it no longer applies; from then on the Keep Alive of the CONNECT
does.

**Keep Alive.** There is nothing to set: every connection is held to the
Keep Alive of its own CONNECT (5.0 §3.1.2.10, 3.1.1 §3.1.2.10). A client
that named a Keep Alive of k seconds and lets 1.5 × k seconds pass
without a control packet is closed "as if the network had failed" (5.0
`[MQTT-3.1.2-22]`, 3.1.1 `[MQTT-3.1.2-24]`). With Keep Alive 0 there is
no limit and no timer.

| who lets the period pass | what happens |
|---|---|
| a 5.0 client | DISCONNECT with Reason Code 0x8D (Keep Alive timeout, 5.0 §3.14.2.1), closed |
| a 3.1.1 client | closed without a packet (3.1.1 §3.14: only a client sends DISCONNECT) |
| either | the connection leaves the registry at once, and the broker hears of a lost connection: Will published (5.0 §3.1.2.5, 3.1.1 §3.1.2.5: "The Client fails to communicate within the Keep Alive time"), session kept or discarded as usual; the client identifier can connect again |

What was decided where the standards leave room:

- *Where the time is kept.* The broker core is I/O-free and has no clock.
  The registration of a connection holds the Keep Alive of its CONNECT
  (`KeepAlive`), and the reader of the connection ends every wait for
  the next frame, or the next WebSocket message, at the end of the
  period (`before`). What then happens is decided under the lock of the
  registry (`State::keep_alive_timeout`): the connection is closed as
  the broker has one closed (`Registered::close`) and reported lost
  (`State::lost` → `Broker::network_disconnect`).
- *What starts the period again.* A whole control packet of any type,
  the CONNECT first. The period is counted from the moment the listener
  has brought the packet to the broker until the next packet is
  complete; that moment is never earlier than the arrival of the packet,
  so no connection is closed before 1.5 × k. The bytes of a packet that
  is not complete do not start it again, and neither does a WebSocket
  Ping or a message without content: both standards speak of control
  packets, and the wait for CONNECT is not moved by bytes either. A
  packet therefore has to arrive in full within 1.5 × k; a client that
  sends large packets over a slow link names a larger Keep Alive.
- *The DISCONNECT, the queue and the close timeout.* The DISCONNECT
  0x8D is queued like every packet for the client: behind what already
  waits, and left out when it does not fit (5.0 `[MQTT-4.13.2-1]`:
  closed "whether or not the CONNACK or DISCONNECT is sent"). The writer
  has the close timeout for it (see **Closing**), so the socket of a
  client that does not read either is held for 1.5 × k and the close
  timeout at most.
- *Session takeover.* The Keep Alive is that of the network connection:
  a connection that takes a session over is held to the Keep Alive of
  its own CONNECT. A connection that is being taken over, or closed for
  any other reason, is not read any more, and its period ends with its
  reader. Should the period end at the very moment of a takeover, the
  one that takes the lock of the registry first decides and the other
  finds the connection no longer registered: one DISCONNECT (0x8E or
  0x8D, 5.0 `[MQTT-3.14.4-1]`) and one Will, never two.

Not done: the listeners do not assign a Keep Alive of their own (CONNACK
property Server Keep Alive, 5.0 §3.2.2.3.14), so the value of the client
applies (5.0 `[MQTT-3.2.2-22]`), up to 65 535 seconds — a period of 27
hours, 18 minutes and 22.5 seconds.

**A connection that stalls.** `Server::with_delivery_timeout(duration)`,
default `DEFAULT_DELIVERY_TIMEOUT` = 20 seconds (`runtime/line.rs`). What the
writer of a connection has written is the system's, and nobody can take it back.
By itself the system tries for about a quarter of an hour to get it to the device
(tcp(7), `tcp_retries2`). It is told to give up earlier, so that a lock that is
back in the Wi-Fi after five minutes does not hear "unlock" then. The Keep Alive
ends such a connection as well, but after one and a half times what the client has
named.

| the device | the connection |
|---|---|
| is out of reach for a moment, or does not read for one | goes on; the device hears everything |
| acknowledges nothing for 20 seconds, or has no room for what is there | has ended with what was on its way in it. The broker hears of a lost connection as always: Will published, session kept or discarded, the client identifier can connect again |
| says nothing, and there is nothing for it | goes on, for as long as the Keep Alive allows |

What was decided where the standards leave room:

- *A server may end it earlier than the Keep Alive does.* 3.1.1 §3.1.2.10 lets
  it do that at any time with a client that does not respond, and 5.0 §3.1.2.10
  leaves it reasons of its own.
- *The system keeps the time* (`TCP_USER_TIMEOUT`), which alone knows what the
  device has acknowledged. The option is on the socket, so it is the same for TCP,
  TLS and WebSocket. It can take a second more to notice. Where the system is
  not Linux, it has a time of its own.
- *20 seconds* are six attempts for a device that changes to another access
  point, and less than the half minute the home gives a lock to answer.
- *It is no promise that something arrives, and none that it does not.* A message
  at QoS 0 arrives once or not at all (§4.3.1 in both). One at QoS 1 or 2 that has
  not been acknowledged has to come again on the next connection of its session,
  however late that is (§4.4 `[MQTT-4.4.0-1]` in both). What opens something is
  therefore sent at QoS 0.

The pins are `tests/runtime_stalled/`: devices of both versions on every
listener, whose connections stall for real, out of reach or without reading.

**What waits for a connection.** Every packet the broker addresses to a
client waits in a queue until the connection's writer has written it: the
messages of its subscriptions and the answers to its own packets
(`runtime/outbox.rs`). A client that reads keeps the queue short; for one
that does not read, or reads more slowly than packets arrive for it, the
queue grows up to a limit. `Server::with_max_queued_bytes(bytes)`, default
`DEFAULT_MAX_QUEUED_BYTES` = 16 MiB, twice the default maximum packet
size; 0 is taken as 1.

The limit is on memory, not on bytes on the wire (`outbox::memory_of`):

| what is counted | bytes (64-bit target) |
|---|---|
| the place of the packet in the queue | 40 |
| the packet, which is allocated on its own | 200 + 32 |
| a topic name, another string, a list (properties, reason codes, topic filters) | its capacity + 32 |
| a payload, other binary data | its length + 64 |

A PINGRESP or an acknowledgement without properties therefore counts as
272 bytes, not as its 2 or 4 bytes on the wire. The 32 bytes for each
allocation are an upper estimate of what the allocator adds. A payload
that goes to several subscribers is one buffer in memory and is counted in
full for each of them. A packet stays counted until it has been written.
Not counted: the encoded form of the one packet a writer is writing, and what the
system has. It takes no more than 16 KiB that it has not sent
(`TCP_NOTSENT_LOWAT`). By itself Linux takes megabytes for a client that does not
read, 2.8 MB on the loopback interface, and what the system has cannot be left out
any more.

| a packet for a connection | what happens |
|---|---|
| fits | queued; the hub does not wait for anything |
| nothing waits for the connection | queued whatever its size, so a packet of the maximum packet size is delivered under any limit |
| does not fit | not queued, and nothing after it; the connection is closed without a DISCONNECT (the client is not reading; 5.0 `[MQTT-4.13.2-1]` leaves the packet optional, 3.1.1 has none); the broker hears of it as of every connection that ends without a DISCONNECT from the client: Will published (5.0 §3.1.2.5, 3.1.1 `[MQTT-3.1.2-8]`), session kept or discarded as usual |

Other connections are not held up and get their messages in order (5.0
`[MQTT-4.6.0-5]`, 3.1.1 `[MQTT-4.6.0-6]`); the Will of the closed
connection comes after what was already on its way to them. What is sent
to a client at once has to fit as a whole, such as the retained messages at
QoS 0 a new subscription matches. Messages at QoS 1 and 2 come as the client
acknowledges them, and those under way take no more than half of the queue
(see **Sessions**). What a session sends again when its client comes back is
queued whatever its size (`Outbox::send_again`): the session limits how much
it is, and a device whose connection is closed for it could not connect any
more. The retained messages fit together, as many as are kept by default (see
**Retained messages**). `tests/runtime_backlog.rs` pins
both sides: 64 MiB of messages close a subscriber that does not read on
every listener for both versions, and 14 MiB wait until it reads them.

**Closing.** `Server::with_close_timeout(duration)`, default
`DEFAULT_CLOSE_TIMEOUT` = 5 seconds. Whatever closes a connection — its
client (DISCONNECT, the end of the stream), a packet the listeners do not
take, a session takeover, the broker, a packet that does not fit into the
queue, a Keep Alive that has run out, the stop of the server — the broker
hears of it at once and the connection is not read any more. The writer then has this long to
write what is queued, a refusing CONNACK or the DISCONNECT with the
reason at the end, and to close the connection. A writer that is not done
by then is stopped where it is (its client does not read), and the socket
is closed in any case. The client identifier can connect again from the
moment the connection is to be closed.

**Stopping.** `Server::stop()` ends what the `serve_*` calls began. It
closes the listeners and every connection and returns when that is done: the
ports are free, each `serve_*` call returns `Ok(())`, and no task of the
server is left. A stopped server stays stopped. A `serve_*` call that ends
without a stop, because its listening socket cannot be used, leaves its
connections open.

| the connection | what it is sent |
|---|---|
| of a 5.0 client | what is queued, then DISCONNECT with Reason Code 0x8B (Server shutting down, 5.0 §3.14.2.1), if that fits into the queue |
| of a 3.1.1 client | what is queued (3.1.1 §3.14: only a client sends DISCONNECT) |
| without an accepted CONNECT: silent, in the TLS handshake, in the WebSocket upgrade, half a CONNECT | nothing (5.0 `[MQTT-3.14.0-1]`: no DISCONNECT before a CONNACK that accepts); it is closed at once, whatever is left of the wait for CONNECT |

A client inside the process keeps what waits for it and then ends; the stop
does not wait for it (see **Clients inside the process**).

All connections are closed at the same time, and each has the close timeout
as always, so clients that do not read hold the stop up for one close
timeout together.

What was decided where the standards leave room:

- *The Wills are published, after all connections have been closed.* The
  Will is published when "The Server closes the Network Connection without
  first receiving a DISCONNECT packet with a Reason Code 0x00" (5.0
  §3.1.2.5), and 3.1.1 `[MQTT-3.1.2-8]` excepts only a DISCONNECT from the
  client. Both allow a server that shuts down to defer that "until a
  subsequent restart" (§3.1.2.5). It does not defer, with or without a place on disk. It
  hears of the lost connections when the registry is empty: a Will goes to
  the retained messages and the sessions, and to no client. The other order
  would send every subscriber the Will of every device of the home, for a
  moment in which none of them is broken, and a client that has been sent
  its DISCONNECT may not be sent a packet after it (5.0
  `[MQTT-3.14.4-1]`). A client learns about the stop from its own connection,
  and with a place on disk it finds the Wills among the retained messages of the
  next server. A Will that waits for its Will Delay Interval is kept there too,
  and goes with the server where there is no such place.
- *How it is built.* The hub has a flag that is set under the lock of the
  registry, after the registered connections have been closed: a CONNECT
  that comes later does not reach the broker. The accept loops, the
  handshakes and the connections wait for the flag next to what they wait
  for anyway. Each of them holds a `Running` until its listener or socket is
  closed, and the stop waits until none is left.
- *What the caller owes.* A `serve_*` future has to be able to finish: run
  it in a task, or poll it together with the stop.

The pins are `tests/runtime_stop.rs` and the tests of the registry in
`runtime/mod.rs`.

**One WebSocket message, many packets.** A binary message holds any
number of packets (5.0 `[MQTT-6.0.0-2]`, 3.1.1 `[MQTT-6.0.0-2]`). Both
WebSocket paths take them from the buffer one at a time, as the TCP and
TLS listeners take them from the stream: a packet is decoded and brought
to the broker before the next one is looked at. A message of the maximum
size that is full of two-byte packets is never decoded as a whole; the
packets in front of one that is not taken have been served (a PUBLISH in
front of a malformed packet reaches its subscribers); and the answers
count against the limit above like everything else that waits for the
client. What has been served is removed from the buffer once for a
message. `frame::drain_packets`, which returns all packets of a buffer as
one list, stays in the public API for callers with small buffers; the
listeners do not use it.

Three tests measure the peak resident memory, one binary each
(`tests/runtime_memory_unread_*.rs`, `tests/unread/mod.rs`): 64 MiB of
messages for a subscriber that does not read (allowed growth 24 MiB),
8 MiB of PINGREQ whose answers are not read on TCP (24 MiB), and the same
in one WebSocket message (40 MiB: the limit and the message three times).

What a broker writes for a client that does not read is held by the
system first — in the send buffer of the broker's socket and the receive
buffer of the client's — and waits at the listeners only when the two are
full. How much they hold differs from machine to machine and reaches
megabytes on a loopback interface, which is millions of two-byte
PINGRESP. The tests of answers that are not read (the four PINGREQ tests
of `tests/runtime_backlog.rs` and the three memory tests) therefore ask
for 4 KiB for each of the two buffers: the send buffer on the listening
socket, from which its connections get it, and the receive buffer on the
client's socket before it connects. The answers then wait at the
listeners after a few kilobytes of them, and 1 MiB of PINGREQ is enough
to reach the limit.

## Sessions

What the broker keeps for a client, and until when (`broker/outgoing.rs`,
`broker/away.rs`, `backlog.rs`, `runtime/timer.rs`; pinned by
`tests/sessions/` with a time that is handed in, and by
`tests/runtime_sessions/` over TCP for both versions).

**The limits.** All of them are settings with a default. `SessionLimits` has
them for the core, `Server` for the listeners; the reasons for the numbers are
with the constants in `limits.rs`.

| limit | default | set with | above it |
|---|---|---|---|
| messages at QoS 1 and 2 under way to a client | 100, or its Receive Maximum if that is smaller | `Server::with_max_in_flight` | the next ones wait |
| their memory | 8 MiB, and no more than half of the queue of the connection | `SessionLimits::max_in_flight_bytes` | the next ones wait; one alone is under way whatever its size |
| messages that wait for a client | 10 000 | `Server::with_max_waiting_messages` | some are dropped |
| their memory | 16 MiB | `Server::with_max_waiting_bytes` | some are dropped; the newest waits whatever its size |
| sessions stored for clients that are away | 1000 | `Server::with_max_stored_sessions` | the one ends whose client has been away longest |
| the memory of the messages in them, together | 256 MiB | `Server::with_max_stored_bytes` | the one ends that takes the most |
| subscriptions of a client | 4096 | `Server::with_max_subscriptions` | the one more is refused: SUBACK 0x97, Quota exceeded (5.0 §3.9.3), 0x80 for a 3.1.1 client; a filter it has already is not one more |
| their memory | 1 MiB | `SessionLimits::max_subscription_bytes` | the same |
| messages at QoS 2 a client leaves unreleased | 65 535, all the packet identifiers there are; a lower number holds for one connection, and twice that with those of earlier ones | `Server::with_receive_maximum` | its connection ends: DISCONNECT 0x93, Receive Maximum exceeded (5.0 §3.3.4), nothing for a 3.1.1 client; the message has reached nobody |

The last limit is off by default, and the identifiers take 128 KiB at most. 5.0
clients have to be told a lower number, which the CONNACK does (Receive Maximum,
5.0 §3.2.2.3.3), and the tests of the hub program have the CONNACK of today byte
by byte (`crates/cave-home-binary/tests/milestone_m1.rs`). Whoever changes these
can lower the default; 1000 is well above what a client has under way in a round
trip. A client that comes back releases what it had left before it sends
anything new (§4.6), so it does not end like that again and again. The clients
inside the process have none of the last three limits
(`tests/sessions/quota.rs`).

A message that waits counts as 552 bytes, its topic twice, its payload and its
properties, one that is under way as 432 bytes and its buffers
(`outgoing::memory_waiting`, `memory_under_way`; 32 bytes on top for each
allocation). That is what it takes or more. Three tests measure it: 64
messages of 1 MiB for a device that neither reads nor acknowledges let the
process grow by 21 MiB of the 24 that may be kept, 200 000 small messages for
one that is away by 8 MiB of 16, and 2000 for each of a hundred that are away
by 16 MiB of 32 (`tests/runtime_memory_session*.rs`, `tests/kept/mod.rs`).

**Flow control** (5.0 §3.3.4, §4.9; 3.1.1 has none, so the broker's own limit
applies). A message has its place from the PUBLISH to the PUBACK, the PUBCOMP
or a PUBREC of 0x80 or greater. As no message is sent without a place, and
there are never more places than packet identifiers, there is always an
identifier; `Outgoing::next_id` returns an `Option` all the same and looks at
each once. QoS 0 and all other packets are not held back. A Receive Maximum of
0 is refused with CONNACK 0x82 (Protocol Error).

**The exchanges at QoS 1 and 2, step by step** (§4.3, §4.4, §4.6 of both
standards; the numbers are those of 5.0):

| step | |
|---|---|
| *to a client* | |
| an unused packet identifier for a new message `[MQTT-4.3.2-1]`, `[MQTT-4.3.3-1]` | yes |
| DUP 0 the first time `[MQTT-4.3.2-2]`, `[MQTT-4.3.3-2]`, DUP 1 when it is sent again `[MQTT-3.3.1-1]` | yes |
| unacknowledged until the PUBACK or PUBREC `[MQTT-4.3.2-3]`, `[MQTT-4.3.3-3]`; one of 0x80 or greater ends it as well `[MQTT-4.4.0-2]` | yes |
| PUBREL for a PUBREC below 0x80 `[MQTT-4.3.3-4]`, and none for another | yes, for every identifier |
| unacknowledged until the PUBCOMP `[MQTT-4.3.3-5]`; the PUBLISH is not sent again after the PUBREL `[MQTT-4.3.3-6]` | yes |
| when a session continues, both are sent again with their identifiers, and at no other time `[MQTT-4.4.0-1]` | yes: the PUBREL packets first, then the PUBLISH packets as there are places, then what has waited |
| in the original order (§4.6) | yes |
| no expiry once it has been sent `[MQTT-4.3.3-7]` | yes |
| *from a client* | |
| PUBACK or PUBREC for a PUBLISH `[MQTT-4.3.2-4]`, `[MQTT-4.3.3-8]` | yes, once the message is with its subscribers |
| the same identifier again before the PUBREL: a PUBREC and nothing else `[MQTT-4.3.3-10]` | yes; the hook does not see it and the metrics do not count it, also on the next connection |
| the same identifier after a PUBREC of 0x80 or greater `[MQTT-4.3.3-9]`, or after the PUBCOMP `[MQTT-4.3.3-12]`: a new message | yes |
| PUBCOMP for a PUBREL `[MQTT-4.3.3-11]` | yes, for every identifier |
| *either way* | |
| Reason Codes 0x91 (Packet Identifier in use) and 0x92 (not found) | not used: an identifier that is not known is answered with 0x00 |

Places are kept until the PUBCOMP over all connections, although a client
with a new connection is allowed a full Receive Maximum of PUBLISH packets
(5.0 §4.9). That is on the safe side, and it is why identifiers cannot run out
over many connections either.

**What waits, and what is dropped.** Messages wait while the client is away,
and while it is there and every place is taken. At the limit those go first
for which a newer one on the same topic waits, the oldest first, and only then
the oldest of all. A lamp that comes back after an hour is told its last
brightness, and also the scene that was set just once. What is left arrives in
order. `mqtt_deliveries_dropped_total` counts every message that is dropped on
its way to a client. The log has one line for each time a session reaches the
limit, not one for each message; the next one can come when everything that
waited has been sent:

```text
WARN too many messages wait for this client, which is away or slow: older ones are dropped client=DVES_A1B2C3
```

There is no topic, payload or user name in it. The client identifier is
escaped and cut off after 64 characters. The line is written with `tracing`,
as the other crates of the workspace do it, once the lock of the registry is
open again. The core writes nothing: `Broker::take_full_sessions` says which
sessions it is about.

**When a session ends** (5.0 §3.1.2.11.2, §4.1; 3.1.1 §3.1.2.4). It lasts as
long as the connection and then for the Session Expiry Interval of the CONNECT,
or of the DISCONNECT if that has one; 0 in the CONNECT and more in the
DISCONNECT is a Protocol Error (DISCONNECT 0x82, the Will is published).
0xFFFFFFFF, and Clean Session 0 of a 3.1.1 client, have no end. A session that
has to go because too much is stored goes as if its time were over: the client
finds Session Present 0 and subscribes anew.

*Which one goes.* When there are too many, the one whose client has been away
longest: nobody comes back to the client identifiers an app has made up for one
connection each. When they take too much memory together, the one that takes the
most: that is a client that is subscribed to everything and stays away, and
not the lamp for which three messages wait.

**A Will is checked when it is given to the broker,** with the CONNECT: when it
is published nobody is there who could be told. A Will Topic that is no Topic
Name (5.0 §4.7.1 `[MQTT-4.7.0-1]`, §4.7.3), which no client could be sent, is
refused with CONNACK 0x90, and one where the client may not publish with 0x87,
the Reason Codes a PUBLISH is answered with. For a 3.1.1 client the second one
is 0x05; the first one breaks 3.1.1 §3.1.3.2, and the connection is closed
without a CONNACK. The hook is not asked about a Will.

**The Will of a client that is gone** (5.0 §3.1.2.5, §3.1.3.2.2). With a Will
Delay Interval it is held back as long as the session is stored, until the
interval has passed or the session ends. A client that is back before was never
gone. The published message has the Will Properties without the Will Delay
Interval, which is not a property of a PUBLISH.

**Messages that expire** (5.0 §3.3.2.3.3, §3.3.1.3). When its Message Expiry
Interval has passed, a message is not sent to a client for which it still
waits, and is not stored any more as a retained message. One that is sent has
the received value minus the whole seconds it has waited. At the limit on what
waits, what has expired takes nobody's room, and it is not counted as dropped.

| where a message waits | when its time is over |
|---|---|
| in the session: its client is away, or has enough under way (QoS 1, 2) | it is not sent (`broker/outgoing.rs`) |
| as the retained message of its topic | nobody gets it any more (`broker/retain.rs`) |
| for the connection, behind something else, at QoS 0 | it is not written (`runtime/outbox.rs`) |
| the same at QoS 1, 2 | it is written, with 0 as what is left. It is under way for the session since it is there, and comes again if it is not acknowledged |
| on its way in the network | it cannot be taken back; the connection ends after 20 seconds (see **A connection that stalls**) |

**The time.** `Hub::enter`, through which everything goes that is done with the
broker, tells it the time first. So a session whose end has come is never found
again, whatever the timer is doing. The timer is for the case that nothing else
happens: it waits for the one next moment (`Broker::next_due`, handed over in a
`watch`) and for that to change. It is no task. Every `serve_*` call would keep
it next to accepting connections, one at a time does (`Hub::keep_time`), and it
ends with them. In the core nothing expires before it has been told the time.

Whether the sessions end with the server is a matter of **After a restart**.

Not done: a
QoS 0 message is not kept for a client that is away, which the standards leave
open (§4.1).

## Retained messages

The retained message of a topic is the last one that was published on it with
RETAIN 1 (5.0 and 3.1.1 §3.3.1.3). It belongs to no session. It is there for
whoever subscribes later, also when its publisher is gone for good, and goes
when an empty one is published on its topic or its Message Expiry Interval has
passed. How many topics there are is up to everybody who publishes, so there is
a limit (`broker/retain.rs`; pinned by the tests there, by `tests/retained.rs`,
and over TCP by `tests/runtime_sessions/retained.rs`).

| limit | default | set with |
|---|---|---|
| messages, and so topics that have one | 10 000 | `Server::with_max_retained_messages` |
| their memory, all of them together | 16 MiB | `Server::with_max_retained_bytes` |

The defaults are what waits for one client (see **Sessions**) and what the
queue of one connection takes. So whoever subscribes to `#` is sent all of it, at
every QoS. Whoever
raises them raises those, too. `RetainedLimits` has both for the core
(`Broker::set_retained_limits`).

A connection is not closed because too much is retained. At QoS 1 and 2 the
messages wait in the session. At QoS 0 they come all at once and have a queue of
their own (`Outbox::offer`), as long as the other one. What does not fit is left
out and counted in `mqtt_deliveries_dropped_total`, and nothing else has less
room for it. That can happen where filters overlap, as each brings a message once
(5.0 §3.8.4): `#` and `home/#`, in one SUBSCRIBE or in two. The answer to a
SUBSCRIBE has the first copy of every message in front of the second ones, so
these are what is left out. A client that subscribes several times without
reading can miss a message for which there was no room at all; at QoS 0 it
cannot count on any (§4.3.1).

| at the limit | |
|---|---|
| a message on a topic that has none | goes to the subscribers, and is not kept |
| a message on a topic that has one | takes its place |
| one that is so much longer that it does not fit | goes to the subscribers; the topic has none any more, as the last one is not the last word any more |
| an empty message | removes one, and there is room for another topic |

What was decided:

- *The topics that are there stay.* A receiver that reports every sensor it
  hears, those of passing cars among them, thinks up new topics without end. The
  others keep their last word next to it.
- *A sixteenth of the memory is not for new topics.* A thermometer that says 9.9
  and then 10.0 would lose its place otherwise as soon as somebody else waits
  for every free byte.
- *The publisher is not told.* 0x97 (Quota exceeded) would be the Reason Code,
  and it is a refusal: the message has reached its subscribers. Who sent it is
  answered with 0x00 or 0x10 as always.
- *Somebody is told.* `mqtt_retained_dropped_total` counts every message that is
  not kept, and the log has one line for the first one, and for the next first
  one after half of the room has been free. It names the client, as above, and no
  topic:

```text
WARN too many retained messages are kept: there was no room for one of this client, and there is none for new topics until others are removed client=radio
```

A message counts as it does while it waits for a client: 552 bytes, its topic
twice, its payload and its properties. In the store it takes a little less.
`tests/runtime_memory_retained.rs` measures it: of 64 pictures of 1 MiB 14 are
kept, and the process grows by 14 MiB.

## After a restart

An update, or the power fails: afterwards the last word of every topic is there
again, and a device that slept is sent what it has missed, if the server has a
place on disk. Without one everything is as it was before there was one, and ends
with the server.

```rust
let folder = Folder::at("/var/lib/cave-home/messaging");
let server = Server::new(broker).with_storage(folder)?;   // after the limits, before anything else
```

**Who does what.** The core has no files. It remembers what has changed and hands
it out (`broker/kept.rs`, `Broker::{restore,take_changes,take_pressing}`): keys
without their history, so a topic with sixty messages since the last time is one
change. `storage/journal.rs` writes that down and `storage/record.rs` says in what
form. A `Disk` is where: twelve calls, five of them optional, `Folder` has real files, and the tests have
one that fails, is slow or stops in the middle. `runtime/saving.rs` does it at the
right moment, in a thread of its own.

**What is kept.** Retained messages with their properties and what is left of
their time. The sessions that outlast their connection: user, subscriptions, what
waits, what is under way with its packet identifiers (it comes again with DUP 1),
the identifiers of messages at QoS 2 from the client, who is away since when.
Wills that are held back, and those of the clients that are connected. Not kept:
sessions that end with their connection, clients inside the process, the metrics.

**The file.** One file, `messages`, that only the user of the program may read.
Changes are appended, each with a checksum, and what belongs together ends with a
mark. What has no mark behind it does not count.

| the power fails | afterwards |
|---|---|
| at any byte that is being written | the state before or the one after |
| while a new file is written or takes the place of the old one | one of the two, whole |

When more than half of the file and 4 MiB is not needed any more, all of it is
written into a new file (`messages.new`), which takes the place of the old one
once it is on disk. A value that is said again is not written again.

`Folder` asks how much room there is (statvfs). A new file is begun earlier when
there would soon be none for it. If there is none, the old file goes on: what has
changed is written behind it, and what is gone by then is removed, as long as
there is room for that. A disk that is really full is an error like any other.

| at the start | |
|---|---|
| the end is damaged, as a power cut leaves it | it is cut off, with a line in the log |
| it is damaged somewhere else (a whole change stands behind that) | what stands in front of it is there; the file stays as `messages.unreadable`, with a line in the log |
| the disk does not give it | it is asked once more, and then as in the next line |
| nothing can be read | the file is put aside as `messages.unreadable`, with a line in the log, and the home starts with nothing |
| the file is from a newer version | it is left alone, and the start ends with a sentence that names it (`StorageError::Newer`) |

**What a power cut costs.** No acknowledgement waits for the disk. Whoever kills
the program or pulls the plug loses what has been said since the last write, also
what has been acknowledged at QoS 1 and 2:

| what | at most | in a quiet home |
|---|---|---|
| what is said once: the first retained message of a topic, a removal, a subscription, a session, a message for a client that is away | the last minute | the last second |
| what is soon said again: the next retained message of a topic, what is under way to a client that is there, who is connected, Wills | the last five minutes | the same |

Why not before the acknowledgement: then every message at QoS 1 is a write, and a
home has sensors that send one every second. A stop costs nothing.
`Server::with_save_times` sets the three times. (Mosquitto, by its manual, saves
every half hour unless told otherwise.)

The broker can therefore be a little behind its clients after a power cut, and
goes on like this:

- *Packet identifiers begin 40 503 further on* (of 65 536, by the golden ratio, so
  that ten starts in a row are all far from each other). A client may still
  have one that was given to it after the last write, and would take a new message
  under it for the old one.
- *A message at QoS 2 under an identifier that was not released* is taken for the
  old one only if it has DUP 1. Without it the client has used the identifier
  anew.
- *A message at QoS 2 can come twice, or be lost,* if its exchange fell into the
  time that is lost. That is the one promise of the standard (§4.3.3) a power cut
  breaks.
- The first two hold after every start, also after a stop: another server may have
  gone on in between that could not write anything, and the file does not know.
  (Two starts between which nothing could be written begin at the same
  identifiers.)
- *The Wills of the clients that were connected are published at the start* (5.0
  and 3.1.1 §3.1.2.5). A device that comes back says so itself, and one that does
  not is not taken for present. One that said goodbye in the minutes that are lost
  is reported as gone, too.
- *A client that was connected has left now:* its session lasts for its whole
  interval from the start.

**The calendar.** Moments are kept by the calendar, and what has ended while the
hub was off has ended. If the calendar has been set back, or the hub has no clock
of its own and begins somewhere in the past, no time is taken off: things last
longer rather than shorter. If it was wrong when the file was written and is right
afterwards, what is limited may end too early. When the calendar is set while the
server runs, by more than ten seconds, everything is written anew.

**The disk is slow, full or broken.** Devices do not notice it. The broker is asked
for a thousand changes at a time, and nothing is written under its lock. After
sixteen portions each next one may be twice as large, so that there is an end to
it also when changes come faster than they are written. A disk
that fails has one line in the log, and one more when it works again. It is tried
again after a minute, then after two, up to an hour, each time with everything
there is; the old file stays good meanwhile. `Server::stop` gives the disk 20
seconds.

**How much is written** (`tests/storage/day.rs`): a hundred devices, a meter that
speaks every second, 20 plugs every ten seconds, 60 sensors every minute, 9 lamps
and 10 valves that sleep and are sent a command every hour. That is 350 000
messages in a day, all of them retained but the commands.

| | writes | bytes in the file | on 4 KiB pages |
|---|---|---|---|
| a day | 486 | 5.2 MB | 8.0 MB |
| an hour with one more client that wants everything at QoS 1 and stays away | 60 | 2.8 MB | 3.1 MB |

As many writes of that size, each synced, were 7.2 MB from the program for the
kernel (`/proc/self/io`) and 9.2 MB on the device on ext4, whatever else ran at
that time included. A card inside erases larger blocks than that; how much it
wears was not measured.

**For `cave-home run`** (`crates/cave-home-binary/src/messaging.rs`) three lines
are needed, and `Messaging::start` returns a `Result`:

```rust
use cave_home_mqtt::storage::Folder;
let folder = Folder::at(data_dir.join("messaging"));
let server = Server::new(broker).with_storage(folder).map_err(io::Error::other)?;
```

**One program, one folder.** The server has a lock (flock) on `messages.lock` in
the folder. A second one does not start and says which process has it
(`StorageError::InUse`). The system takes the lock away when the program ends,
also when it is killed. A disk or a file system that has no locks does not keep a
home from starting.

Not done: there is no way to
have an acknowledgement wait for the disk. The file is not encrypted.

## Topic rules

`Authenticator::{allow,deny,allow_any}` say who may publish where and who may
hear what. The first rule that fits decides, and the default when none does.

A rule about subscribing is about the messages, not about how a client asks for
them. It is looked at twice: for a SUBSCRIBE with the filter in the place of a
topic, and for every message with its own topic, whether it is published now,
retained or a Will (`Broker::may`).

| the rules for `guest` | a SUBSCRIBE | what it brings |
|---|---|---|
| all allowed but `home/safe/#` | `home/safe/code` | refused, 0x87 |
| | `home/#` | everything but what is below `home/safe` |
| nothing allowed but `home/+` | `home/#` | `home/door`, and not `home/door/battery` |

Who may not hear a message does not count among those it is for. If there is
nobody else, its publisher is told so (0x10, No matching subscribers).

The rules are asked with the user name of the connection that is there now. A
session that is continued under another one keeps its subscriptions, and what has
waited in it or was under way is sent only as far as that user may hear it (5.0
§5.4.2). The rules are not for the clients inside the process.

The pins are the tests in `broker/auth.rs`, `tests/topic_tables.rs` and
`tests/sessions/topic_rules.rs`.

## Clients inside the process

The hub runs the broker in its own process. `Server::local_client(name)`
gives it a client there: it hears what devices publish, what topics said
last before it subscribed, and the Wills of devices that are gone, and it
sends them messages. It needs no listener, no connection to its own port,
no sign-in and no open access for anybody else.

```rust
let mut hub = server.local_client("hub").await?;
hub.subscribe("tele/+/LWT").await?;
hub.subscribe("stat/#").await?;
let commands = hub.publisher();                 // cheap to clone, for other tasks
commands.publish("cmnd/lamp/POWER", "TOGGLE", QoS::AtLeastOnce).await?;
let orders = commands.expiring_after(ORDER_LIFETIME);          // now, or not at all
orders.publish("cmnd/gate/POWER", "ON", QoS::AtMostOnce).await?;
while let Some(message) = hub.next().await {    // topic, payload, qos, retained, missed
    // …
}                                               // None after Server::stop or close()
```

**How it is built.** To the broker core it is a session like every other
one, started by `Broker::connect_local` instead of a CONNECT. The session
knows that its client is local, and that decides two things: the topic rules
are not asked (`Broker::may`), and messages to it get no packet identifier
(`Broker::deliver`), so nothing is kept for an acknowledgement. The
automation hook sees it, and its veto holds; it counts in the metrics. In
the registry it stands where a connection would (`Destination`): a mailbox
in the place of a writer. A request of it is dealt with under the lock of the
registry in the call that makes it. There is no task, and nothing is waited for
but a turn (see **Network connections**).

What the standards say of a client holds for it: retained messages with
each subscription, also a repeated one (5.0 `[MQTT-3.8.4-4]`, 3.1.1
`[MQTT-3.8.4-3]`); a live message once however many filters match (5.0
`[MQTT-3.3.4-2]`, 3.1.1 `[MQTT-3.3.5-1]`); its own messages only if it
subscribed to them; the Will of a device whose connection is lost, whose
Keep Alive runs out or whose session is taken over, and none after a normal
DISCONNECT (§3.1.2.5 in both); messages in the order of each publisher (5.0
`[MQTT-4.6.0-5]`, 3.1.1 `[MQTT-4.6.0-6]`).

What was decided where they leave room:

- *Its client identifier is `$local/<name>`,* and a CONNECT from the network
  that names an identifier that begins like this is refused: Reason Code
  0x85, Client Identifier not valid (5.0 `[MQTT-3.1.3-8]`), return code 0x02
  for a 3.1.1 client (3.1.1 `[MQTT-3.1.3-9]`), then the connection is closed.
  The sign-in is checked first. It is refused whether or not there is such a
  client, so that it does not matter who comes first. The name alone would
  not do as the identifier: a server has to take 1 to 23 letters and digits
  from everybody (`[MQTT-3.1.3-5]` in both), and a device that is called
  `hub` would be locked out. Two local clients cannot have one name
  (`LocalClientError::NameInUse`).
- *A client that is too slow misses messages; it is not closed.* What waits
  is limited like what waits for a connection
  (`Server::with_max_queued_bytes`, 16 MiB), and neither the broker nor
  another client waits for it. A connection that does not keep up is closed,
  its client notices and comes back; the home would be deaf from then on.
  When a message does not fit, those go first for which a newer one on the
  same topic waits, the oldest first: of a state the last message counts.
  When none of these is left, the oldest goes. It is the rule for what waits
  in a session, and the same code (`backlog.rs`). `Message::missed` says how
  many are missing in front of a message, so nothing is dropped in silence.
  Who follows states catches up by subscribing again: the retained messages fit
  into an empty mailbox, as many as are kept by default.
- *A message counts as its place, 384 bytes on a 64-bit target, its topic
  twice, and its payload,* each buffer with what the allocator adds
  (`mailbox::memory_of`). That is more than it takes: 200 000 messages of a
  few bytes, for a client that takes none, let the process grow by about 9
  MiB (`tests/runtime_memory_local_client.rs`).
- *`publish` returns when the broker has the message.* It says whether it is on
  its way to some client or waits for one (`Accepted`), at every QoS, and not
  that anybody has received it. A client that is away and whose session is kept
  counts at QoS 1 and 2 only: at QoS 0 nothing waits for it, and whoever has
  given an order has to know that nobody hears it. (A PUBACK says whether there
  is a subscription, 0x00 or 0x10, 5.0 §3.4.2.1.) A topic that is not valid, a
  message above the maximum packet size, a veto of the hook, and a client
  that is closed are errors. The size is that of the packet a 5.0 device
  would have sent: what is too large from a device is too large from the
  home. Above 268 435 460 bytes there is no packet for a message at all, and
  the attempt to write it would end the connection of every subscriber.
- *`publish_retained` is a method of its own,* not a flag: a command that is
  retained by mistake is carried out each time the lamp connects.
  `forget_retained` removes one and tells nobody: the empty message that removes one
  as well goes to the devices too.
- *An order can count for a moment only* (`Publisher::expiring_after`, the
  Message Expiry Interval of 5.0). What opens something, or sets it in motion, is
  published with `ORDER_LIFETIME`, ten seconds, and at QoS 0: a device that was
  away or behind does not hear it later (see **Messages that expire** and **A
  connection that stalls**). It is a publisher of its own: whoever is given one
  for a lock need not think of it with each order.
- *`subscribe` has no QoS.* A QoS is about a message on its way over a
  network, and there is none between the broker and this client. The
  subscription is made at QoS 2, "at the QoS with which they were published"
  (§3.8.4 in both), so `Message::qos` is the publisher's.
- *Dropped, it is gone at once.* A `drop` cannot wait for the lock of the
  registry. If somebody else has it, the client is written on a list, and
  whoever takes the lock next ends the session before doing anything else
  (`Hub::enter`, `Hub::leave`).
- *After `close()` and `Server::stop()` it hands out what waits, then `None`.*
  At a stop it is not sent the Wills of the devices, as no client is: they
  are well, it is the home that goes.

Not done: the properties of an MQTT 5.0 message are not handed on
(`Message` has no place for them), and one whose time is over while it waits
for a client inside the process is handed out all the same. No Local cannot be
asked for (5.0 §3.8.3.1), and as for every client a filter `$share/…` is an
ordinary one.

The pins are `tests/broker_local.rs` (the core, without the feature),
`tests/runtime_local.rs` (next to devices of both versions over TCP) and the
tests in `runtime/mailbox.rs` and `runtime/local.rs`.

## TDD log (10 test→feat pairs)

```
test → feat: 5.0 reason codes + property codec      (§2.2.2/§2.4)
test → feat: 5.0 control-packet codec               (§3.1-§3.15)
test → feat: topic matcher + shared subs            (§4.7/§4.8.2)
test → feat: retained store + auth/ACL              (§3.3.1.3/§3.1.3.5)
test → feat: broker router                          (QoS 0/1/2, LWT, ACL…)
test → feat: async TCP/TLS/WebSocket runtime
test → feat: metrics + Prometheus exposition
test → feat: plugin hooks + metrics broker wiring
test → feat: Mosquitto-compat bridge mapping
test → feat: MQTT 3.1.1 clients on the runtime      (3.1.1 §3.1-§3.14)
```

## How to run

```bash
# core (no async deps)
cargo test -p cave-home-mqtt
# + real TCP/TLS/WebSocket listeners and e2e tests
cargo test -p cave-home-mqtt --features runtime
```

Embedding the broker:

```rust
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::runtime::Server;            // feature = "runtime"
use tokio::net::TcpListener;

let mut auth = Authenticator::default();
auth.set_anonymous(false);
auth.add_user("admin", b"secret");

let server = Server::new(Broker::new(BrokerConfig::default(), auth));
let tcp = TcpListener::bind("0.0.0.0:1883").await?;
// Also serve_tls / serve_ws. Runs until server.stop() is called, from
// another task or polled next to it, or the listening socket cannot be used.
server.serve_tcp(tcp).await?;
```

`crates/cave-home-binary/src/messaging.rs` is this in the hub program, with a
sign-in of the home's own instead of the one above.

## What's next (see `[[unmapped]]` in the manifest)

1. **Bridge runtime pump** — the mapping core is done; add the remote
   client loop (connect, subscribe `remote_subscriptions()`, forward
   mapped messages, reconnect/backoff). Wire it as a `BrokerHook` for the
   outbound direction.
2. **Topic Alias** — per-connection tables (§3.3.2.3.4). The broker announces
   no Topic Alias Maximum, so no client may send one.
3. **Server Keep Alive and AUTH** — the listeners keep the Keep Alive a
   client names (see **Network connections**); assigning one from the
   server side (CONNACK property Server Keep Alive, §3.2.2.3.14) is
   open, and so is the server-side AUTH exchange (§4.12).
4. **portal / automation wiring** — the hub program
   (`cave-home server`, crate `cave-home-binary`) runs the broker on plain
   TCP and stops it. Nothing inside the hub listens to it yet.
   `Server::local_client` is there for that (see **Clients inside the
   process**); `Broker::prometheus()` and the `BrokerHook` seam are the
   other integration points.

## Branch / merge status

- Branch `feature/mqtt-clean-room`, worktree `../cave-home-mqtt-broker`,
  based on `ae73672`.
- Merged `--no-ff` into a local integration branch; **not pushed**.
