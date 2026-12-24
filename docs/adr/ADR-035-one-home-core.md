# ADR-035 — One home core: the bus, states, services and engine of `cave-home-automation`, the registries of `cave-home-core`

## Status

**Accepted** — 2026-12-23, autopilot, pending founder ratification.

Created: 2026-12-23
Amends: Charter §5, if ratified: its sentence on the heart of cave-home names
the state machine and the event bus of `cave-home-core` next to
`cave-home-automation`
Superseded by: —

## Context

`cave-home run` starts the control plane and the message broker for the
household's devices, and nothing of the home itself. Milestone M1 (ROADMAP.md)
needs it: a lamp that is known, a state that changes, an automation that hears
of it and switches the lamp.

Two crates port that part of Home Assistant core, and Charter §5 names both.
Nothing in the program uses either. What is in them, read in the code on
2026-12-23 (main at `12b4dd3`):

| | `cave-home-automation` | `cave-home-core` |
|---|---|---|
| event bus | a trait and an implementation in memory; listeners are called when the event is fired (`src/event_bus.rs`) | unbounded channels, one for each listener (`src/event_bus.rs`) |
| states | `state_changed` for a change and for a state that is removed, `state_reported` for a state that is reported again (`src/state.rs`) | `state_changed` for a change; nothing for one that is removed or reported again (`src/state_machine.rs`) |
| services | a handler, a schema, a call that runs the handler and returns its result (`src/service.rs`) | a list of names; a service has no handler, and nothing calls one (`src/service.rs`) |
| automations | runs the actions of a rule, each run as a task of its own: services, delays, waiting, repeat, choose, if (`src/automation/engine.rs`, `src/script.rs`) | returns the calls a rule would make, for somebody else to make (`src/automation.rs`, `handle_event`) |
| devices, entities, areas | — | three registries (`src/device_registry.rs`, `src/entity_registry.rs`, `src/area_registry.rs`) |
| used by | no other crate | `cave-home-freeathome` |

So each of them has something the other has not: the first one runs, the
second one knows what there is. Both have a `Context`, an `Event`, a `State`,
an event bus, a state machine and a service registry, and these are different
types with the same names.

## Decision

1. **A running home has exactly one event bus, one state machine, one service
   registry and one automation engine: those of `cave-home-automation`.**
   Everything in the program that hears of a state, changes one or calls a
   service does so there.
2. **`cave-home-core` provides the registries of devices, entities and
   areas**, and with them `DeviceInfo` and the way an entity id is made.
3. **A new crate, `cave-home-hub`, is the only place that puts them
   together.** Its `Home` is the running home: started and stopped once,
   handed to the parts that need it. An adapter of a device family adds its
   entities to it and reports their states; it creates no bus and no state
   machine of its own. The crate has no network code.
4. **Where a person or an automation meets the home, it behaves as Home
   Assistant does** (Charter §5: "When in doubt about behaviour, HA core's
   behaviour wins"). The release is the one in `parity.manifest.toml` of the
   crate.

## What was considered

- **The bus and the states of `cave-home-core`.** Charter §5 names them, and
  they would sit next to the registries. But a service there has no handler
  and an automation no way to run: what is missing is the larger part, and it
  exists in the other crate, with tests. The automation engine cannot be put
  on top of it either, because it is written against its own types.
- **Merging the two crates now.** It is the right end: two types called
  `State` are one too many. But it changes the public interface of both and
  `cave-home-freeathome` with them, before anything has run in a home, and it
  decides what becomes of the part of `cave-home-core` that Charter §5 names.
  That is the founder's decision, and nothing in M1 waits for it.
- **An adapter that keeps the two state machines the same.** Two truths about
  one lamp: a change that is copied comes back as a change, the order of
  events is another one on each side, and the context that says what caused
  what is lost on the way.

## Consequences

- **What has to move to `Home` before it can run in the program:**
  `src/core_bridge.rs` of `cave-home-freeathome`, whose `register` writes the
  states of free@home devices to the state machine of `cave-home-core` and
  gives them their entity ids itself. It is the only code outside
  `cave-home-core` that uses that state machine. The seam for integrations in
  `cave-home-core` (`Integration::setup` with its `CoreContext`, in
  `src/loader.rs`) hands out the same state machine; no crate implements it.
- **The other half of `cave-home-core` stays as it is** — its bus, states,
  services, automations, scenes, persons, templates and the loader — until the
  founder decides whether it is merged, moved or removed. No new code uses it.
- **The registries were not made to be stored.** They do not say when
  something changes, and only that of the areas can put an entry back under
  its id (`restore`). `Home` therefore keeps them to itself, hands out views
  that go through it, and puts entities back by way of their names. For a
  device there is no such way: its id in the registry is a new one after each
  start, and what it is known by for ever are its identifiers. A `restore` in
  the other two registries would remove that, and most of the code for it.
- **The engine starts its actions as tasks and keeps no hold of them.** So
  that a stop can end them, a home has a runtime of its own, on which every
  task runs that a listener of its bus starts. An engine that ends its own
  tasks would make that unnecessary.
- **A scene of `cave-home-automation` writes states instead of asking
  devices** (`Scene::activate`, `src/scene.rs`), which decision 1 does not
  allow: a lamp would be on in the home and off in the room. `Home` offers no
  scenes until that is changed.
- **One home, one process.** A second node with the same features
  (Charter §5, active-passive) has a home of its own that knows nothing of the
  first. Handing it over is part of the work on several nodes (ADR-005), not
  of this one.
