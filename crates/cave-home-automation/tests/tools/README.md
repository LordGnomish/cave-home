# The same rules in Home Assistant

These programs ask Home Assistant what it does, in the release that stands in
`../../parity.manifest.toml`, and write
the answers down. The tests of `cave-home-automation` compare a home here with
these answers. CI runs the tests, not the programs.

| Program | Asks | Answers in |
| --- | --- | --- |
| `answers.py` | what templates give (`../rules/answers/templates.txt`) | `../rules/answers/upstream.txt` |
| `upstream.py` | which actions the rules of a home call, when and with which data (`../rules/courses/*.txt`) | `../rules/courses/*.json` |

The rules, the templates and the courses of events are ours. Home Assistant is
installed from PyPI (Apache-2.0) and nothing of it is kept here.

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==2026.12.3 time-machine tzdata
    ha/bin/python upstream.py ../rules/courses
    ha/bin/python answers.py ../rules/answers/templates.txt > ../rules/answers/upstream.txt

`upstream.py` with names of courses behind the folder shows only these and
writes nothing. No time passes while it runs: the loop puts the clock forward
whenever nothing is left to do.

What is not compared: whose turn is first when one event starts several rules,
and an event that starts one rule twice. There the first run may be over
before the second begins, here it has only begun, and a rule that runs once at
a time leaves the second out.
