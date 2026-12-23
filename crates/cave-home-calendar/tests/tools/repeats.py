# SPDX-License-Identifier: Apache-2.0
"""Asks python-dateutil when random events repeat.

    pip install python-dateutil==4.0.0
    python3 tests/tools/repeats.py 700 1 > tests/feed/repeats.txt

The first number is how many rules there are, the second begins the row of
random numbers. A line is the first start, the rule, and up to eight starts
from a moment on that is named in front of them.

dateutil looks for the next start until the year 9999. That takes minutes for a
rule without one, so the last year it knows is one behind the days asked for,
and a rule that takes longer than a second is left out, like one that ends in an
error of dateutil itself.
"""

import datetime as dt
import random
import signal
import sys

from dateutil import rrule

DAYS = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
OFTEN = ["YEARLY"] * 4 + ["MONTHLY"] * 5 + ["WEEKLY"] * 4 + ["DAILY"] * 3
OFTEN += ["HOURLY", "MINUTELY", "SECONDLY"]
LAST = 5


class TooSlow(Exception):
    pass


def too_slow(*_):
    raise TooSlow


def some(row, numbers, most):
    return sorted(row.sample(numbers, row.randint(1, min(most, len(numbers)))))


def signed(row, last):
    return [n for n in range(-last, last + 1) if n != 0]


def rule(row):
    freq = row.choice(OFTEN)
    parts = [f"FREQ={freq}"]
    is_short = freq in ("HOURLY", "MINUTELY", "SECONDLY")
    if row.random() < 0.5:
        parts.append(f"INTERVAL={row.randint(1, 40 if is_short else 6)}")
    if row.random() < 0.3:
        parts.append(f"COUNT={row.randint(1, 30)}")

    def add(name, chance, numbers, most):
        if row.random() < chance:
            chosen = some(row, numbers, most)
            row.shuffle(chosen)
            parts.append(f"{name}={','.join(map(str, chosen))}")

    add("BYMONTH", 0.25, list(range(1, 13)), 4)
    add("BYMONTHDAY", 0.25, signed(row, 31), 4)
    if freq == "YEARLY":
        add("BYWEEKNO", 0.15, signed(row, 53), 4)
        add("BYYEARDAY", 0.15, signed(row, 366), 5)
    if row.random() < 0.4:
        days = some(row, DAYS, 4)
        if freq in ("YEARLY", "MONTHLY") and row.random() < 0.6:
            most = 5 if freq == "MONTHLY" else 20
            days = [f"{row.choice(signed(row, most))}{day}" for day in days]
        parts.append(f"BYDAY={','.join(days)}")
    add("BYHOUR", 0.1, list(range(24)), 3)
    add("BYMINUTE", 0.1, list(range(60)), 3)
    add("BYSECOND", 0.05, list(range(60)), 3)
    if any(part.startswith("BY") for part in parts):
        add("BYSETPOS", 0.25, signed(row, 6), 3)
    if row.random() < 0.3:
        parts.append(f"WKST={row.choice(DAYS)}")
    row.shuffle(parts)
    return ";".join(parts), is_short


def main():
    count, seed = int(sys.argv[1]), int(sys.argv[2])
    row = random.Random(seed)
    made = 0
    while made < count:
        text, is_short = rule(row)
        start = dt.datetime(2000, 1, 1) + dt.timedelta(
            days=row.randint(0, 11000), minutes=15 * row.randint(0, 95)
        )
        since = start
        if row.random() < 0.6:
            since += dt.timedelta(minutes=row.randint(0, 3000 if is_short else 3_000_000))
        end = since + dt.timedelta(days=LAST if is_short else LAST * 366)
        dt.MAXYEAR = end.year + 1
        starts = []
        signal.setitimer(signal.ITIMER_REAL, 1)
        try:
            found = rrule.rrulestr(text, dtstart=start)
            for one in found.xafter(since, inc=True):
                if one > end or len(starts) == 8:
                    break
                starts.append(one)
        except (ValueError, IndexError, TooSlow):
            continue
        finally:
            signal.setitimer(signal.ITIMER_REAL, 0)
        shown = " ".join(one.strftime("%Y%m%dT%H%M%S") for one in starts)
        line = f"{start:%Y%m%dT%H%M%S} {text} {since:%Y%m%dT%H%M%S} {shown}"
        print(line.strip())
        made += 1


signal.signal(signal.SIGALRM, too_slow)
main()
