# ADR-047 — How a permissive upstream is taken over: by the line, or by its behaviour

## Status

**Proposed** — 2026-12-24, autopilot, for the founder to decide.

Created: 2026-12-24
Amends: if accepted, ADR-002 (the classes of port methods) and Charter §6. The
Charter is not changed by this record
Superseded by: —

## Context

Charter §6: when cave-home takes over an upstream, it does so "with
line-by-line parity to that upstream's current stable, verified by strict TDD".
ADR-002 knows three ways to work: line by line for Apache-2.0, MIT and BSD,
clean room for GPL and EPL, and a mix of the two for mixed files.

That is not how most of the project was made. Counted on main at `0d40697f6`,
in all `*.rs` files below `src`:

| | Crates | Lines |
|---|---|---|
| all | 86 | 465,717 |
| written and declared as line by line: `automation`, `hue` | 2 | |
| **decided as line by line, built another way, and no record says so** | **39** | **163,546** |
| of these: written anew after reading the source | 17 | 115,622 |
| of these: written from public documentation alone | 22 | 47,924 |

For K3s (ADR-034), water (013), vacuum (017), history (023), Grocy (026) and
ESPHome (032) a record has the change. The clean-room crates are not in
question here.

- **The seventeen**: `configuration`, `core`, `cover`, `devices`, `energy`,
  `freeathome`, `groups`, `helpers`, `hub`, `hvac`, `knx`, `matter`,
  `mqtt-discovery`, `notify`, `presence`, `shelly`, `weather`. Ten of them are
  new since December, and `matter` and `cover` changed their way then (#78,
  #125). Their manifests say "behavioural reimplementation" and name the
  release that was read.
- **The twenty-two**: `air-quality`, `alarm`, `audio-mass`, `audio-mopidy`,
  `camera`, `display`, `dns-unbound`, `doorbell`, `free-home`, `garden`,
  `integrations`, `jarvis`, `lock`, `solar-evcc`, `unifi`, `unifi-access`,
  `unifi-network`, `unifi-protect`, `unifi-talk`, `voice`, `wellness`, `zwave`.
  They are from before November. Most of them decide something and have no way
  to a device yet.

What has proved itself in December is a third thing: **asking the original.**
Programs in the repository give the same questions to Home Assistant and keep
its answers as the expectation of our tests
(`cave-home-automation/tests/tools/`, `cave-home-calendar/tests/tools/`,
`cave-home-helpers/tools/compare.py`, `cave-home-groups/tools/compare.py`,
`cave-home-mqtt-discovery/tests/data/ask_home_assistant.py`). Colours, ids and
the course of the sun were compared the same way. Not every crate of the
seventeen has that.

## The two ways, and what they cost here

### A. By the line, as the Charter says

- Every file of an upstream has its counterpart. A new release is followed by
  its diff.
- The 39 crates are written once more. In this project 55 pull requests with
  more than 3,000 changed lines were merged since 10 November, and the median
  from the first commit to the merge was three hours. If a port by the line is
  as fast, which nobody has measured, that is **about five days of one worker
  without a break**, and then the second reading of all of it.
- What a diff shows is also what does not matter here. Between 2026.5.2 and
  2026.12.3 Home Assistant has moved most of three components into other files:
  `climate/__init__.py` went from 840 lines to 213, `light` from 1,066 to 370,
  `automation` from 1,305 to 233. A port by the line has to move with it.
- Python that builds its objects while it runs has no line-by-line form in
  Rust. `automation`, the crate that declares it, follows its original step by
  step in some places and is built another way in others.

### B. By the behaviour, compared

- The source is read, and the program is written in the form that fits it. What
  has to be the same is what a person, a rule or a device can see.
- A new release is followed by asking it the same questions. What is answered
  differently is what has to change, and what is new is found in its release
  notes and its diff.
- What it costs is the comparison: a program that asks the original, for each
  crate that has none. How long one takes has not been measured either. There
  are five of them to begin from.
- What it does not give: nobody can lay two files side by side and see that
  nothing is missing. The list under `[[unmapped]]` has to say it, and it is as
  good as whoever wrote it.

## Recommendation

**B, as a class of its own next to "line-by-line"**, and with conditions,
because "the same behaviour" without a proof is the self-reported parity that
Charter §6 forbids:

1. The manifest names the release and the files that were read, and the crate
   carries the notice that the licence asks for.
2. The answers of the running original are recorded by a program in the
   repository, and are what the tests expect. The cases of its own tests are
   among the questions. Where the original cannot be asked, the manifest says
   so and says what the tests stand on.
3. A difference that is meant has a row in ADR-040. One that is not meant is a
   fault.
4. What is missing stands under `[[unmapped]]`.
5. A new release is followed by asking it the same questions again.
6. **Line by line stays** for what is calculation and tables (colours,
   templates, datapoints, dates), and for the two crates that have it.
7. **"From public documentation" becomes a class too**, for what has a
   specification and nothing to read (SunSpec, RFC 5545), and for the
   twenty-two. One of these gets its comparison when it gets its way to a
   device, and not before.
8. Clean room stays what it is: for GPL and EPL no source is read, whatever
   this record becomes.

If the founder accepts it, ADR-002 gets the two classes, and in Charter §6
"with line-by-line parity" becomes "line by line, or with the same behaviour as
shown by comparison (ADR-047)". If not, way A begins with the seventeen.

## What has to be put right either way

- docs/upstream/REFERENCES.md is dated 2026-05-14. Ten integrations in its
  table do not exist in Home Assistant, some licences are no longer right, and
  the column "Port method" says "line-by-line" for crates that are not.
- `crates/cave-home-scheduler-rs/src/lib.rs` and
  crates/cave-home-orchestration/README.md still speak of a port by the line,
  which ADR-034 has changed.
- `air-quality`, `audio-mopidy`, `display`, `doorbell`, `garden` and `wellness`
  announce a port by the line for adapters that are not written.
- `cave-home-hue` has two methods, one for its older part and one for the home.
  Its manifest says which is which, its `Cargo.toml` does not.

## What was considered

- **Leaving it as it is.** The code runs and has tests. But whoever reads the
  Charter believes something about the project that is not so, and every new
  crate has to choose between the rule and the example.
- **Calling the 39 crates line-by-line all the same.** Their manifests say
  otherwise, and they are right.
- **Only ever writing from documentation**, also for permissive upstreams. The
  documentation of Home Assistant does not say what happens at the edges, and
  that is where rules of a household break.

## Consequences

- Nothing changes in the code by this record.
- Until the founder has decided, new crates go on as those of December did:
  read, written anew, compared, with the differences in ADR-040.
