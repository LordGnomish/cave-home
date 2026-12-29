# ADR-045 — A home is described in `configuration.yaml` and `automations.yaml`

## Status

**Accepted** — 2026-12-24, autopilot, pending founder ratification.

Created: 2026-12-24
Amends: —
Superseded by: —

## Context

Lamps with Tasmota sign in at the home, and a Hue bridge is paired. Everything
else that is in a home has to be said by somebody: an address of a KNX
interface, who is followed, which rules there are. Since #50 (rules) and #93
(everything else) a household writes that into two files in the data folder, in
the form of Home Assistant. No record says so, and none says what these files
are for the home: whether it changes them, and what happens after a slip.

ADR-007 has the other end of it. The page and the app of a home never show
YAML, and a family sets up its home without it. The page cannot add a device or
a rule yet, so today the files are the only way.

## Decision

1. **Two files, both of which can be missing.** `configuration.yaml` says what
   is in the home, one section for each part. `automations.yaml` has the rules;
   `automation: !include automations.yaml` is what the home assumes when nobody
   writes it. A home without either works with what signs in by itself or is
   paired.
2. **Names and fields are those of Home Assistant wherever it has them**,
   release 2026.5.2 today, with `!include` and its relatives, `!secret`,
   `!env_var` and anchors. What Home Assistant asks for in a dialogue has a
   section here, with the names that its other sections use (`host`,
   `username`, `password`). Of our own are `calendar` in this form, `energy`,
   `esphome`, `evcc`, `finder`, `freeathome`, `opendtu`, `opengarage`,
   `opensprinkler`, `solar_forecast`, `somfy`, `sunspec`, `valetudo`, `zigbee`,
   and the field `followed` of a person.
3. **They belong to the household, and the home only reads them.** It reads
   them once, at its start. What it learns by itself, names, rooms and
   pairings, is in files of its own (ADR-041). When the page can add a device
   or a rule one day, that goes into a file of the home as well and not into
   these.
4. **A mistake never stops the home and takes nothing away that worked.** The
   section with the mistake, or all of the rules, are as they were when they
   were last in order; the home keeps a copy of that text for itself. The other
   sections count as they stand.
5. **Everything a person has to change is one line**: the file, the line in it,
   what is wrong and what to write instead. All of them are told at once.
6. **What the home does not know, it says.** In `configuration.yaml` a section
   or a field that it does nothing with yet is named and does no harm. In a
   rule it is a mistake, because a rule without one of its parts is another
   rule. A name that nearly is one the home knows is a mistake in both: "did
   you mean …?". Nothing is left out without a word.
7. **What is secret stays out of sight.** A password can stand in
   `secrets.yaml`. Then it is in no message, in no line of the log, and in no
   copy that the home keeps for itself.
8. **Both can be checked while the home runs**, with `cave-home check-config`
   and `cave-home check-automations`. They read as a start does, say the same,
   and change nothing.

`notifications.yaml` stands next to them: who gets messages and by which way.
It is a file of its own because the section `notify` of Home Assistant is about
something else.

### The devices that the page adds

Added 2026-12-28, with the first button that adds a device. It is what decision 3 has
announced, and changes none of the others.

1. **`added-devices.yaml` is a file of the home**, next to the two of the household. It
   has the sections of `configuration.yaml`, a line for each device, and only those
   sections that the page can write: `wled` today. Any other section in it does not
   count, and the home says so. What a home does, and who may come in, stands in the
   files of the household.
2. **What is written by hand counts.** The same device in both files, by its name or its
   address, is the one in `configuration.yaml`, and the log names the other one. A
   person can move a line from one file to the other, or take it out.
3. **A mistake in one file leaves the other as it is.** The copy of when all was in order
   is of `configuration.yaml` alone: a device that somebody has taken out would come back
   with it. The page does not write into a file with a mistake in it.
4. **It is only added what a person has asked for**, by pressing the button for this one
   device. The part of the home that it belongs to starts again, and the others go on.
5. **Only its owner can read it**, although no password can stand in it yet. When the
   page adds a device that has one, the home also has to say when others can read the
   file, as it does for `secrets.yaml`.

A Hue bridge is no line in it. It has a file of its own since it can be paired
(ADR-041), and the page leaves the same one as the command does.

## What was considered

- **A form of our own**, TOML for example. It would be shorter to read for a
  program. Whoever comes from Home Assistant would have to write the home anew,
  and none of the examples that people give one another would work.
- **Only the page**, as ADR-007 wants it for a family. It needs a page for
  every part of a home, and those are not there. Files can be compared, kept in
  a repository and shown to somebody who helps, so they stay also when the page
  can do it.
- **Changing the files from the page**, as Home Assistant does with
  `automations.yaml`. Whoever writes by hand then finds the comments gone.
- **Using what is right in a section, or in the rules, and leaving out the
  rest.** That is what Home Assistant does with rules. ADR-040 has the reason
  for the difference, and also that it should be looked at again.

## Consequences

- A rule or a section can be taken over from Home Assistant as it is, as far as
  the home knows the parts. ADR-040 has what is different then.
- A change counts after a restart. Reading the files again while the home runs
  is a later piece of work.
- A new part of the home comes with its section, its line in
  docs/devices/README.md, and the sentences for its mistakes.
- The page needs a way of its own to say what is in a home. It has one for light
  strips and Hue bridges. For everything else a family still needs somebody who can
  edit a file, which is not what ADR-007 asks for.
- `notifications.yaml` gets a copy of when it was last in order, like the other
  two. Today there are no messages until a mistake in it is corrected.
