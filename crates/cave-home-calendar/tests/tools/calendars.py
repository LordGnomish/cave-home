# SPDX-License-Identifier: Apache-2.0
"""Asks the `ical` package, which Home Assistant reads calendars with, what is
in random calendars.

    pip install ical==14.4.0
    python3 tests/tools/calendars.py 200 1 > tests/feed/calendars.txt
    python3 tests/tools/calendars.py 200 1 newer > tests/feed/newer.txt

The first number is how many calendars there are, the second begins the row of
random numbers. With `newer` there is also what the package reads since 14.0:
`BYWEEKNO`, `BYYEARDAY`, `BYHOUR`, rules by the hour and the minute, the zone of
a whole calendar, a day at one end and a time at the other, a length without its
`T`, and a day with a time behind it. After the lines of a calendar comes one with the zone of the
home and the time asked for, then the events in it, then an empty one.

Many events are on the days on which clocks are turned. Left out is what is
meant to be another answer here: events without an end, those that are
cancelled, and the change of one whose time is that of Greenwich. `ical` does
not find that one in its series and shows it twice. An event with an `RDATE`
that falls twice on one moment, in a night in which clocks are put forward, is
there once here and twice in `ical`. A `DURATION` in hours is time that passes
here, as RFC 5545 says, and `ical` counts it by the clock on the wall, which is
another end when clocks are turned in between. With `newer` 29 of 15,000 differ,
all of them in one of these two.
"""

import datetime as dt
import random
import sys
import zoneinfo

from ical.calendar_stream import IcsCalendarStream
from ical.compat import enable_compat_mode

HOMES = ["Europe/Berlin", "Europe/Istanbul", "America/New_York", "Asia/Tokyo"]
ZONES = ["Europe/Berlin", "America/New_York", "Asia/Tokyo", "Australia/Sydney"]
# The nights in which clocks are turned in Berlin, New York and Sydney.
TURNS = ["20260329", "20261025", "20260308", "20261101", "20260405", "20261004"]
DAYS = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]


def day_of(row):
    if row.random() < 0.5:
        day = dt.datetime.strptime(row.choice(TURNS), "%Y%m%d")
        return day + dt.timedelta(days=row.randint(-9, 2))
    return dt.datetime(2026, 1, 1) + dt.timedelta(days=row.randint(0, 364))


def rule(row, newer):
    kind = row.randint(0, 9 if newer else 4)
    if kind == 5:
        text = f"FREQ=YEARLY;BYWEEKNO={row.choice([1, 2, 20, 52, 53, -1])}"
    elif kind == 6:
        text = f"FREQ=YEARLY;BYYEARDAY={row.choice([1, 60, 87, 200, 366, -1])}"
    elif kind == 7:
        text = f"FREQ=DAILY;BYHOUR={row.choice(['2,3', '0,12', '9'])}"
    elif kind == 8:
        text = f"FREQ=HOURLY;BYHOUR={row.choice(['1,2,3', '8,20'])}"
    elif kind == 9:
        text = f"FREQ=MINUTELY;BYHOUR=3;BYMINUTE={row.choice(['0,30', '15'])}"
    elif kind == 0:
        text = "FREQ=DAILY"
    elif kind == 1:
        text = f"FREQ=WEEKLY;BYDAY={','.join(row.sample(DAYS, row.randint(1, 3)))}"
    elif kind == 2:
        text = f"FREQ=MONTHLY;BYDAY={row.choice([1, 2, 3, -1])}{row.choice(DAYS)}"
    elif kind == 3:
        text = f"FREQ=MONTHLY;BYMONTHDAY={row.choice([1, 15, 29, 31, -1])}"
    else:
        text = "FREQ=YEARLY"
    if row.random() < 0.4:
        text += f";INTERVAL={row.randint(2, 3)}"
    if row.random() < 0.4:
        text += f";COUNT={row.randint(1, 12)}"
    return text


def newer_end(row, shown, kind, start, length):
    """The end of an event in one of the forms that only some calendars have."""
    end = start + length
    form = row.randint(0, 2)
    if form == 0:
        return shown("DTEND", end)
    if kind == "day":
        if form == 1:
            return f"DTEND;VALUE=DATE:{end:%Y%m%d}T000000"
        time = row.choice(["000000", "090000", "235959"])
        return f"DTEND:{end - dt.timedelta(days=1):%Y%m%d}T{time}"
    if form == 1:
        return f"DTEND;VALUE=DATE:{end:%Y%m%d}"
    hours, minutes = divmod(length // dt.timedelta(minutes=1), 60)
    return f"DURATION:P{hours}H{minutes}M"


def event(row, number, newer):
    """The lines of an event, and of one that changes a day of it."""
    lines = ["BEGIN:VEVENT", "DTSTAMP:20260101T000000Z", f"UID:{number}"]
    start = day_of(row)
    kind = row.choice(["day", "home", "utc", "zone", "zone", "zone"])
    if kind != "day":
        hours = [0, 1, 2, 3, 9, 23] if row.random() < 0.7 else list(range(24))
        start += dt.timedelta(hours=row.choice(hours), minutes=row.choice([0, 0, 30, 45]))
    zone = row.choice(ZONES)

    def shown(name, moment):
        if kind == "day":
            return f"{name};VALUE=DATE:{moment:%Y%m%d}"
        text = f"{moment:%Y%m%dT%H%M%S}"
        if kind == "utc":
            return f"{name}:{text}Z"
        return f"{name};TZID={zone}:{text}" if kind == "zone" else f"{name}:{text}"

    lines.append(shown("DTSTART", start))
    if kind == "day":
        length = dt.timedelta(days=row.randint(1, 4))
    else:
        length = dt.timedelta(minutes=row.choice([15, 60, 90, 480, 1500]))
    if newer:
        lines.append(newer_end(row, shown, kind, start, length))
    else:
        lines.append(shown("DTEND", start + length))
    lines.append(f"SUMMARY:event {number}")
    if row.random() < 0.4:
        return [*lines, "END:VEVENT"]
    text = rule(row, newer)
    lines.append(f"RRULE:{text}")
    changed = []
    others = [start + dt.timedelta(days=n) for n in (1, 7, 14, 28, 30, 31)]
    for other in row.sample(others, row.randint(0, 2)):
        lines.append(shown("EXDATE", other))
    if row.random() < 0.3:
        lines.append(shown("RDATE", start + dt.timedelta(days=row.randint(2, 40))))
    if kind != "utc" and row.random() < 0.4:
        which = row.choice([start, *others])
        moved = which + dt.timedelta(days=row.randint(-2, 2))
        changed = [
            "BEGIN:VEVENT",
            "DTSTAMP:20260101T000000Z",
            f"UID:{number}",
            shown("RECURRENCE-ID", which),
            shown("DTSTART", moved),
            shown("DTEND", moved + length),
            f"SUMMARY:event {number} moved",
            "END:VEVENT",
        ]
    return [*lines, "END:VEVENT", *changed]


def is_there_twice(moment):
    """Whether the clocks show this hour twice, in a night in which they are put
    back."""
    first, second = (moment.replace(fold=fold).utcoffset() for fold in (0, 1))
    return first > second


def main():
    count, seed = int(sys.argv[1]), int(sys.argv[2])
    newer = sys.argv[3:] == ["newer"]
    row = random.Random(seed)
    while count:
        lines = ["BEGIN:VCALENDAR", "PRODID:-//example.org//test//EN", "VERSION:2.0"]
        if newer and row.random() < 0.5:
            lines.append(f"X-WR-TIMEZONE:{row.choice(ZONES)}")
        for number in range(row.randint(1, 3)):
            lines += event(row, number, newer)
        lines.append("END:VCALENDAR")
        # The way a remote calendar of Home Assistant reads them.
        with enable_compat_mode("\n".join(lines)) as text:
            calendar = IcsCalendarStream.calendar_from_ics(text)
        name = row.choice(HOMES)
        home = zoneinfo.ZoneInfo(name)
        since = day_of(row).replace(hour=row.randint(0, 23), tzinfo=home)
        length = dt.timedelta(days=row.choice([1, 8, 30]))
        # Which of the two is meant nobody could see in the file.
        while is_there_twice(since) or is_there_twice(since + length):
            since += dt.timedelta(hours=1)
        until = since + length
        try:
            found = list(calendar.timeline_tz(home).overlapping(since, until))
        except ValueError:
            # A rule that nothing follows, such as every second hour from nine
            # on, but only at eight. `ical` stops there.
            continue
        count -= 1
        print("\n".join(lines))
        print(f"{name} {since:%Y%m%dT%H%M%S} {until:%Y%m%dT%H%M%S}")
        for one in found:
            start, end = one.start, one.end
            if isinstance(start, dt.datetime):
                # In between it is that of Greenwich: what the clocks leave out
                # is then shown as they show it.
                start, end = (
                    (time if time.tzinfo else time.replace(tzinfo=home)).astimezone(dt.UTC)
                    for time in (start, end)
                )
                # As a local calendar of Home Assistant has it.
                if end <= start:
                    end = start + dt.timedelta(minutes=30)
                start, end = start.astimezone(home), end.astimezone(home)
            print(start.isoformat(), end.isoformat(), one.recurrence_id, one.summary)
        print()


main()
