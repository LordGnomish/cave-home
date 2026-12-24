#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Take recordings of real devices out of Home Assistant core (Apache-2.0).

    python3 -I scripts/recordings.py matter <core> <out> aqara_u200 ...
    python3 -I scripts/recordings.py hue <core> <out>
    python3 -I scripts/recordings.py knx <core> <out>
    python3 -I scripts/recordings.py shelly <core> <out> 2pm_gen3 ...
    python3 -I scripts/recordings.py vicare <core> <out> Vitocal250A ...

`<core>` is the unpacked source of a release, `<out>` the folder
`tests/recordings/home-assistant` of a crate. For each recording it writes what
the device has said (`devices/<name>.json`), without what could belong to
somebody, and next to it what Home Assistant shows for it according to its own
snapshots (`shown/<name>.json`). The README in each folder says what is left out.
"""

import ast
import json
import re
import sys
from pathlib import Path

ENUM = re.compile(r"<[A-Za-z_][\w.]*: ((?:'[^'\n]*'|\"[^\"\n]*\"|[^>\n])*)>")
BLOCK = re.compile(r"^# name: ([^\n]*)\n(.*?)^# ---$", re.M | re.S)
WORDS = [
    (re.compile(r"<ANY>"), "None"),
    (re.compile(r"\b(?:list|tuple)\((?=[\[\n])"), "("),
    (re.compile(r"\b(?:ReadOnlyDict|dict|StateSnapshot)\((?=\{)"), "("),
    (re.compile(r"\bset\(\{\s*\}\)"), "[]"),
]

# Clusters of a Matter device that are about the network and the homes it was in:
# names of networks and homes, addresses, certificates and keys.
OF_THE_NETWORK = {31, 42, 48, 49, 51, 52, 53, 54, 60, 62, 63, 70}
SERIAL, UNIQUE_ID, PLACE = "0/40/15", "0/40/18", "0/40/6"


def states(snapshots, wanted, is_left_out=lambda unique_id: False, by_unique_id=False):
    """The states in `snapshots` of the tests that have `wanted` in brackets, but
    for entities whose unique id `is_left_out`."""
    found, left_out, unique_ids = {}, set(), {}
    for file in sorted(snapshots.glob("*.ambr")):
        for name, body in BLOCK.findall(file.read_text(encoding="utf-8")):
            is_of_it = f"[{wanted}]" in name or f"[{wanted}-" in name
            if not is_of_it and not name.startswith(f"{wanted}["):
                continue
            if name.endswith(("-entry]", "-entry")):
                entity, unique_id = (
                    re.search(rf"'{field}': '([^']*)'", body)[1]
                    for field in ("entity_id", "unique_id")
                )
                unique_ids[entity] = unique_id
                if is_left_out(unique_id):
                    left_out.add(entity)
                continue
            if not name.endswith(("-state]", "-state")):
                continue
            text = ENUM.sub(r"\1", body)
            for pattern, word in WORDS:
                text = pattern.sub(word, text)
            state = ast.literal_eval(text.strip())
            attributes = dict(sorted(state["attributes"].items()))
            found[state["entity_id"]] = {
                "state": state["state"],
                "attributes": attributes,
            }
    if by_unique_id:
        return {unique_ids[name]: found[name] for name in sorted(found, key=unique_ids.get)}
    return {name: found[name] for name in sorted(found) if name not in left_out}


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    text = json.dumps(value, ensure_ascii=False, indent=1)
    # Lists of numbers on one line.
    text = re.sub(r"\[\s+((?:-?\d+,\s+)*-?\d+)\s+\]", lambda m: "[" + re.sub(r"\s+", " ", m[1]) + "]", text)
    path.write_text(text + "\n", encoding="utf-8")


def matter(core, out, names):
    tests = core / "tests/components/matter"
    for number, name in enumerate(names, 1):
        node = json.loads((tests / f"fixtures/nodes/{name}.json").read_text(encoding="utf-8"))
        kept = {
            path: value
            for path, value in node["attributes"].items()
            if int(path.split("/")[1]) not in OF_THE_NETWORK
        }
        kept.pop(PLACE, None)
        for path, ours in ((SERIAL, f"SN-000{number}"), (UNIQUE_ID, f"UNIQUE-000{number}")):
            if path in kept:
                kept[path] = ours
        write(out / f"devices/{name}.json", kept)
        # The unique id ends with the cluster and the attribute.
        of_the_network = lambda unique_id: int(unique_id.split("-")[-2]) in OF_THE_NETWORK
        write(out / f"shown/{name}.json", states(tests / "snapshots", name, of_the_network))


def hue(core, out, _):
    """What a bridge knows. Home Assistant has no snapshots for it: what it shows
    stands in its tests."""
    tests = core / "tests/components/hue"
    known = json.loads((tests / "fixtures/v2_resources.json").read_text(encoding="utf-8"))
    radios = 0
    for one in known:
        if "mac_address" in one:
            radios += 1
            one["mac_address"] = f"00:00:5e:00:53:00:00:{radios:02x}"
        if one["type"] == "bridge":
            one["bridge_id"] = "00005efffe005301"
        if one["type"] == "time" or one["type"] == "bridge":
            zone = one.get("time", one.get("time_zone"))
            zone["time_zone"] = "UTC"
    write(out / "devices/v2_resources.json", known)


# What Home Assistant calls the test of a recording that has one of its own.
SHELLY_TESTS = {
    "2pm_gen3": "test_shelly_2pm_gen3_no_relay_names",
    "2pm_gen3_cover": "test_shelly_2pm_gen3_cover",
    "pro_3em": "test_shelly_pro_3em",
}


PLACES = {
    "bssid": "00:00:5e:00:53:02",
    "lat": 0.0,
    "lon": 0.0,
    "serial": "SN-0001",
    "ssid": "example",
    "tz": "UTC",
}

# What Home Assistant has left of the devices somebody has: a hardware address, the end
# of another one in a topic, and where devices of the maker have sent their logs.
LEFT = [
    (r"\b(?:[0-9A-F]{2}:){5}[0-9A-F]{2}(?=\")", "00:00:5E:00:53:01"),
    (r"(?<=shellies-gen3/)(shelly-[\w-]+-)[0-9a-f]{6,12}(?=\")", r"\g<1>005301"),
    (r'("udp": \{\s*"addr": ")[\d.]+', r"\g<1>192.0.2.20"),
]


def without_places(said):
    """The same without where the device is, its serial number and the networks around
    it."""
    if isinstance(said, list):
        return [without_places(one) for one in said]
    if not isinstance(said, dict):
        return said
    return {
        name: PLACES[name] if name in PLACES and value is not None else without_places(value)
        for name, value in said.items()
    }


def shelly(core, out, names):
    """What a device says it is, how it is set up and how it is. Home Assistant
    has replaced its address, and shows it under a name and an address of the
    tests, so what it shows is listed by component."""
    tests = core / "tests/components/shelly"
    for name in names:
        text = (tests / f"fixtures/{name}.json").read_text(encoding="utf-8")
        for theirs, ours in (("AABBCCDDEEFF", "00005E005301"), ("aabbccddeeff", "00005e005301")):
            text = text.replace(theirs, ours)
        for theirs, ours in (*LEFT, (r"\b192\.168\.\d+\.\d+\b", "192.0.2.20")):
            text = re.sub(theirs, ours, text)
        write(out / f"devices/{name}.json", without_places(json.loads(text)))
        wanted = SHELLY_TESTS.get(name, name)
        shown = states(tests / "snapshots", wanted, by_unique_id=True)
        shown = {key.split("-", 1)[-1]: one for key, one in shown.items()}
        write(out / f"shown/{name}.json", shown)


# The place in the tests of Home Assistant's sensors: `model1` is the second device.
VICARE_MODELS = {"Vitocal250A": "model1", "Vitocal222G_Vitovent300W": "model2"}


def vicare(core, out, names):
    """What the service of the maker answers about a heat pump, a line for each
    feature, without what is the same in all of them."""
    tests = core / "tests/components/vicare"
    for name in names:
        said = json.loads((tests / f"fixtures/{name}.json").read_text(encoding="utf-8"))
        lines = []
        for feature in said["data"]:
            for field in ("apiVersion", "deviceId", "gatewayId", "timestamp", "uri"):
                feature.pop(field, None)
            for command in feature["commands"].values():
                command.pop("uri", None)
            lines.append(json.dumps(feature, ensure_ascii=False))
        path = out / f"devices/{name}.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('{"data": [\n' + ",\n".join(lines) + "\n]}\n", encoding="utf-8")
        model = VICARE_MODELS[name]
        shown = states(tests / "snapshots", "test_all_entities")
        shown = {key: one for key, one in shown.items() if f".{model}_" in key}
        write(out / f"shown/{name}.json", {k: v for k, v in shown.items() if k.startswith("sensor.")})


def knx(core, out, _):
    """Ten telegrams from a bus, each with what it means."""
    tests = core / "tests/components/knx"
    said = json.loads((tests / "fixtures/telegrams_history.json").read_text(encoding="utf-8"))
    fields = ("telegramtype", "payload", "dpt_main", "dpt_sub", "dpt_name", "value", "unit")
    write(out / "telegrams.json", [{name: one[name] for name in fields} for one in said["data"]])


def main():
    family, core, out, *names = sys.argv[1:]
    {"hue": hue, "knx": knx, "matter": matter, "shelly": shelly, "vicare": vicare}[family](Path(core), Path(out), names)


if __name__ == "__main__":
    main()
