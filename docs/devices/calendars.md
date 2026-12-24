# Calendars in your home

Your home can read calendars: the days on which the bins are collected, the one
that your family shares, the holidays of the school. It shows what comes next,
and your rules can go by it. It reads them and never changes them.

Calendars stand in `configuration.yaml`, in the data folder of your home. Nobody
on the internet is asked before you write an address there.

```yaml
calendar:
  - name: Family
    file: family.ics
  - name: Bins
    url: !secret bins_calendar
```

`Family` is `calendar.family` in your rules, and `Bins` is `calendar.bins`. The
state is `on` while something in the calendar goes on, and `off` otherwise.

## A file

`file` is a calendar that you have saved, in the data folder. Such files end in
`.ics`, and nearly every calendar program can save one. When you put a new one in
its place, your home reads it within a minute.

## A calendar on the internet

`url` is the address that a calendar gives to other programs. Look for words like
*iCal*, *ICS*, *subscribe* or *secret address* in its settings. The address
begins with `https://` or `webcal://`.

**Whoever has the address can read the calendar.** So keep it in `secrets.yaml`,
next to `configuration.yaml`, and not in a picture that you show to somebody:

```yaml
# secrets.yaml
bins_calendar: "https://example.org/bins.ics?key=1234"
```

Your home never says it, not in its log either. What it tells the server is the
address, that it is a cave-home, and which version of the calendar it has
already, so that the server only sends a new one.

| Field | |
| ----- | --- |
| `minutes` | how long your home waits before it asks again, 15 at least. Without it, your home does as the calendar wants, or asks every hour. |
| `username`, `password` | for a server that asks who you are |

If the server does not answer, your home goes by what it has read last, also
after a restart, and tries again later. A calendar in your own network can have
an address with `http://`. Such an address is not protected on its way.

## Several calendars as one

A group has the events of all calendars in it, so that one rule can go by all of
them:

```yaml
calendar:
  - name: Family
    file: family.ics
  - name: Bins
    url: !secret bins_calendar
  - platform: group
    name: Everything
    entities: [calendar.family, calendar.bins]
```

`calendar.everything` shows what goes on or comes next in any of them. A group
can have other groups in it.

## Rules

On the evening before the bins are collected, at seven:

```yaml
automation:
  - alias: Put out the bins
    triggers:
      - trigger: calendar
        entity_id: calendar.bins
        event: start
        offset: "-05:00:00"
    actions:
      - action: light.turn_on
        target:
          entity_id: light.hallway
```

In a file of its own, `automations.yaml`, the rule stands without the first
line.

A day begins at midnight, and `offset` is five hours before that. In a rule,
`{{ trigger.calendar_event.summary }}` is the name of what comes, and
`location`, `description`, `start` and `end` are there as well. `status` is
`confirmed` or `tentative` when the calendar says how certain it is. The action
`calendar.get_events` answers with everything in the next hours or days.

A rule does not start later for a moment that your home has missed. If it was
off at seven in the evening, the rule above says nothing about the bins, also when
your home is on again at eight.

## If something is missing

- `sudo cave-home check-config` says what is wrong in `configuration.yaml`.
- The log of your home says, with the line, what in a calendar it cannot read:
  `sudo journalctl -u cave-home`. The rest of the calendar counts.
- A calendar that is `unavailable` has not been read yet. The log says why.
- What is cancelled in a calendar is not there.
