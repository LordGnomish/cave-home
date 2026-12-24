# The same lamps in Home Assistant

`upstream.py` asks Home Assistant what it makes of a lamp and what it tells the
lamp, and writes the answers down. `../tasmota/upstream.rs` compares a home here
with them. CI runs that test, not the program.

| File | What is in it |
| --- | --- |
| `../tasmota/lamps.json` | Lamps of ours: what each of them is, what it says one thing after the other, and what is wanted of it then. |
| `../tasmota/upstream.json` | The answers, and which releases have given them. |

Home Assistant (Apache-2.0) and HATasmota (MIT), the library in which it has the
messages of these devices, are installed from PyPI, and nothing of them is kept
here. `upstream_release` in `../../parity.manifest.toml` says which releases, and
it says so nowhere else. A test fails until the answers are from them.

    python3.14 -m venv ha
    ha/bin/pip install homeassistant==… hatasmota==… paho-mqtt tzdata
    ha/bin/python upstream.py ../tasmota/lamps.json > ../tasmota/upstream.json

HATasmota is read for this program and for what its releases change, and for
nothing else. What Tasmota devices say and understand is in `cave-home-tasmota`,
which is written from the documentation alone (ADR-036): nothing from the library
goes in there.
