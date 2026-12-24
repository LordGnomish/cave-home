#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Take recordings of real devices out of Home Assistant core (Apache-2.0).

    python3 -I scripts/recordings.py matter <core> <out> aqara_u200 ...
    python3 -I scripts/recordings.py hue <core> <out>
    python3 -I scripts/recordings.py knx <core> <out>
    python3 -I scripts/recordings.py shelly <core> <out> 2pm_gen3 ...
    python3 -I scripts/recordings.py vicare <core> <out> Vitocal250A ...
    python3 -I scripts/recordings.py wled <core> <out> rgb ...

`<core>` is the unpacked source of a release, `<out>` the folder
`tests/recordings/home-assistant` of a crate. For each recording it writes what
the device has said (`devices/<name>.json`), without what could belong to
somebody, and next to it what Home Assistant shows for it according to its own
snapshots (`shown/<name>.json`). The README in each folder says what is left out.
"""

import ast
import ipaddress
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


def states(snapshots, wanted, is_left_out=lambda unique_id: False, by_unique_id=False, files="*.ambr"):
    """The states in the `files` in `snapshots`, of the tests that are called `wanted`
    or have it in brackets, but for entities whose unique id `is_left_out`."""
    found, left_out, unique_ids = {}, set(), {}
    for file in sorted(snapshots.glob(files)):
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


# Hardware and network addresses that are nobody's, or everybody's: those of the
# documentation, this computer, a mask, the group of all KNX devices, and what
# stands for none.
OURS_HARDWARE = re.compile(r"00005E(?:FFFE)?0053[0-9A-F]+|(?:0{12}|0{16})|AABBCCDDEEFF", re.I)
OURS_NETWORK = re.compile(
    r"(?:192\.0\.2|198\.51\.100|203\.0\.113|127\.0\.0)\.\d+|224\.0\.23\.12|0\.0\.0\.0|255(?:\.\d+){3}"
)
# That of the documentation, this computer, none, and the address that a device of
# ours would give itself.
OURS_IPV6 = [ipaddress.ip_network(one) for one in ("2001:db8::/32", "::/127", "fe80::200:5eff:fe00:5300/120")]
OURS_SERIAL = re.compile(r"SN-\d{4}")
# Six or eight times two digits, or all of them in a row.
HARDWARE = re.compile(
    r"(?<![0-9A-Fa-f:.-])(?:(?:[0-9A-Fa-f]{2}[:-]){5}(?:(?:[0-9A-Fa-f]{2}[:-]){2})?[0-9A-Fa-f]{2}"
    r"|[0-9A-Fa-f]{16}|[0-9A-Fa-f]{12})(?![0-9A-Fa-f:-])"
)
AFTER_A_NAME = re.compile(r"(?<=[A-Za-z0-9]-)(?:[0-9A-Fa-f]{16}|[0-9A-Fa-f]{12})(?![0-9A-Fa-f:-])")
IPV6 = re.compile(r"(?<![\w:.])[0-9A-Fa-f:]*:[0-9A-Fa-f:]*:[0-9A-Fa-f:]*(?![\w:])")
# "serial", "serialNumber", "serial_no", "sn".
SERIAL_FIELD = re.compile(r"serial[_-]?(?:n(?:o|r|um|umber))?|sn", re.I)
UUID = re.compile(r"\b[0-9a-z]{8}(?:-[0-9a-z]{4}){3}-[0-9a-z]{12}\b", re.I)
NETWORK = re.compile(r"(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])")


def left_over(said, field=""):
    """What in `said` could belong to somebody: hardware addresses, addresses in a
    network and serial numbers that are not ours. A version of four numbers counts
    as an address unless it stands in `VERSIONS`."""
    if isinstance(said, dict):
        for name, value in said.items():
            yield from left_over(name)
            yield from left_over(value, name)
    elif isinstance(said, list):
        for value in said:
            yield from left_over(value, field)
    elif isinstance(said, str):
        text = UUID.sub("", said)
        for found in HARDWARE.findall(text) + AFTER_A_NAME.findall(text):
            if not OURS_HARDWARE.fullmatch(re.sub("[:-]", "", found)):
                yield f"the hardware address {found}"
        for found in IPV6.findall(HARDWARE.sub("", text)):
            if is_not_our_ipv6(found):
                yield f"the address {found}"
        for found in NETWORK.findall(text):
            if not OURS_NETWORK.fullmatch(found) and found not in VERSIONS:
                yield f"the address {found}"
    if isinstance(said, (str, int)) and not isinstance(said, bool) and SERIAL_FIELD.fullmatch(field):
        if said != "" and not OURS_SERIAL.fullmatch(str(said)):
            yield f"the serial number {said}"


def is_not_our_ipv6(found):
    """Whether `found` is an address, and not a time say, and somebody could have it."""
    try:
        address = ipaddress.IPv6Address(found)
    except ValueError:
        return False
    return not any(address in ours for ours in OURS_IPV6)


# The hardware of the Aqara U200.
VERSIONS = {"1.0.0.0"}


def refuse_left_over(path, value):
    if found := sorted(set(left_over(value))):
        sys.exit(f"{path.name} still has {', '.join(found)}: replace it first")


def write(path, value):
    refuse_left_over(path, value)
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

# What Home Assistant has left of the devices somebody has: addresses made
# from a hardware address, one of those, the end of another one in a topic, and
# where devices of the maker have sent their logs.
LEFT = [
    (r"\b(?:fe80|fd00)::[0-9a-f:]+(?=[\"/])", "fe80::200:5eff:fe00:5301"),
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
        refuse_left_over(path, said)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('{"data": [\n' + ",\n".join(lines) + "\n]}\n", encoding="utf-8")
        model = VICARE_MODELS[name]
        shown = states(tests / "snapshots", "test_all_entities")
        shown = {key: one for key, one in shown.items() if f".{model}_" in key}
        write(out / f"shown/{name}.json", {k: v for k, v in shown.items() if k.startswith("sensor.")})


# What a strip has in both homes: its lights, the light for the night, the speed and
# the intensity of its effects, and the palettes.
OF_A_STRIP = re.compile(r"light\.|number\.|switch\..*_nightlight$|select\..*_color_palette$")


def wled(core, out, names):
    """What a strip says about itself, and what Home Assistant shows of it that is here
    as well."""
    tests = core / "tests/components/wled"
    for name in names:
        text = (tests / f"fixtures/{name}.json").read_text(encoding="utf-8")
        said = json.loads(text.replace("aabbccddeeff", "00005e005301"))
        write(out / f"devices/{name}.json", without_places(said))
        shown = states(tests / "snapshots", name)
        if name == "rgb":
            # The strip of the tests that do not say which.
            for file in ("test_number.ambr", "test_select.ambr"):
                shown |= states(tests / "snapshots", "test_snapshots", files=file)
        shown = {key: shown[key] for key in sorted(shown) if OF_A_STRIP.match(key)}
        write(out / f"shown/{name}.json", shown)


def knx(core, out, _):
    """Ten telegrams from a bus, each with what it means."""
    tests = core / "tests/components/knx"
    said = json.loads((tests / "fixtures/telegrams_history.json").read_text(encoding="utf-8"))
    fields = ("telegramtype", "payload", "dpt_main", "dpt_sub", "dpt_name", "value", "unit")
    write(out / "telegrams.json", [{name: one[name] for name in fields} for one in said["data"]])


def main():
    family, core, out, *names = sys.argv[1:]
    families = {
        "hue": hue,
        "knx": knx,
        "matter": matter,
        "shelly": shelly,
        "vicare": vicare,
        "wled": wled,
    }
    families[family](Path(core), Path(out), names)


if __name__ == "__main__":
    main()
