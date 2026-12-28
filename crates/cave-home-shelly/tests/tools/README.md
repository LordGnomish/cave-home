# The same devices in Home Assistant

`ask.py` has Home Assistant set up devices, and writes down what it shows of each
and what it tells it when somebody wants something. `../home/asked.rs` compares
this home with the answers. CI runs that test, not the program.

| File | What is in it |
| --- | --- |
| `../home/asked/cases.json` | Devices of ours, of all generations: what each of them says it is, how it is set up, how it is, and what is wanted of it. |
| `../home/asked/answers.json` | The answers, and which releases have given them. `hidden` is what Home Assistant shows only when somebody asks for it. |

Home Assistant and aioshelly, the library with which it talks to these devices,
are installed from PyPI (both Apache-2.0). Nothing of them is replaced but the
sockets of the first generation, for which the library takes no other port than
80: the program runs the integration, its entities and the registers of the home,
and aioshelly speaks with an imitated device.

`upstream_release` in `../../parity.manifest.toml` says which releases, and a test
fails until the answers are from them:

    uv venv -p 3.14 ha
    uv pip install -p ha/bin/python homeassistant==… aioshelly==… tzdata
    ha/bin/python -I ask.py ../home/asked/cases.json > answers.json

What the parts of Home Assistant need that it loads for this (`camera`,
`bluetooth`, `esphome`, `hassio`, `infrared`) is in their `manifest.json`, under
`requirements`. With names of devices behind the file it asks about these alone.
