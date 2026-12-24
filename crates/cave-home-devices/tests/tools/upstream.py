# SPDX-License-Identifier: Apache-2.0
"""Has Home Assistant read what our lamps say, and tell them what somebody wants.

    python upstream.py ../tasmota/lamps.json > ../tasmota/upstream.json

`lamps.json` is ours: what a lamp is, what it says one thing after the other, and
what is wanted of it then. The answers are its outputs in Home Assistant after
each of these messages and when it has gone, and the messages that the lamp gets.
`../tasmota/upstream.rs` compares them with a home here. README.md says what has
to be installed.

The integration runs in a home of its own, with everything a home has but a
broker. What the lamp says goes to whoever has subscribed, and what is published
is written down.
"""

import asyncio
import importlib.metadata
import json
import logging
import pathlib
import sys
import tempfile
import types

logging.disable(logging.CRITICAL)

MAC = "00005E005301"

# What the page of a light shows of it. The other ways to say a color are worked
# out from these, and effects are not here yet.
ATTRIBUTES = (
    "supported_color_modes", "color_mode", "brightness", "hs_color", "color_temp_kelvin",
    "min_color_temp_kelvin", "max_color_temp_kelvin",
)


def announced(lamp):
    """Who the lamp is, in the form that the library reads
    (`hatasmota/discovery.py`, `TASMOTA_DISCOVERY_SCHEMA`). A home here asks the
    lamp for that and does not read this message, whose form the documentation of
    Tasmota does not give (ADR-036)."""
    outputs, channels = lamp["outputs"], lamp["channels"]
    relays = [1] * outputs
    if channels:
        relays[-1] = 2
    options = dict.fromkeys(("4", "11", "13", "17", "20", "30", "68", "73", "82", "114", "117"), 0)
    return {
        "ip": "192.0.2.30", "dn": lamp["name"], "fn": lamp["names"], "hn": "lamp", "mac": MAC,
        "md": "Relay board", "ty": 0, "if": 0, "ofln": "Offline", "onln": "Online",
        "state": ["OFF", "ON", "TOGGLE", "HOLD"], "sw": "12.4.0", "t": "lamp",
        "ft": "%prefix%/%topic%/", "tp": ["cmnd", "stat", "tele"], "rl": relays, "swc": [-1],
        "swn": [None], "btn": [0], "so": options, "lk": 1, "lt_st": channels, "sho": [0], "ver": 1,
    }


async def settle():
    for _ in range(50):
        await asyncio.sleep(0)


class Broker:
    """What the integration asks of the one there is not."""

    def __init__(self):
        self.listening, self.told = {}, []

    async def publish(self, _hass, topic, payload, _qos=0, _retain=False, **_more):
        self.told.append([topic, str(payload)])

    def prepare(self, _hass, before, topics):
        for callbacks in self.listening.values():
            callbacks[:] = [one for one in callbacks if one not in (before or {}).values()]
        wanted = {}
        for topic in (topics or {}).values():
            wanted[id(topic)] = topic["msg_callback"]
            self.listening.setdefault(topic["topic"], []).append(topic["msg_callback"])
        return wanted

    async def subscribe(self, _hass, _wanted):
        pass

    def unsubscribe(self, hass, before):
        return self.prepare(hass, before, {})

    async def says(self, topic, payload):
        message = types.SimpleNamespace(topic=topic, payload=payload, qos=0, retain=False)
        for name, callbacks in list(self.listening.items()):
            if name == topic or name.endswith("/#") and topic.startswith(name[:-1]):
                for listener in list(callbacks):
                    result = listener(message)
                    if asyncio.iscoroutine(result):
                        await result
        await settle()


async def home_in(folder, broker):
    from homeassistant import loader
    from homeassistant.components import mqtt, tasmota
    from homeassistant.components.tasmota import entity as things
    from homeassistant.config_entries import ConfigEntries, ConfigEntry
    from homeassistant.const import Platform
    from homeassistant.core import CoreState, HomeAssistant
    from homeassistant.helpers import (
        area_registry, category_registry, device_registry, entity, entity_registry, floor_registry,
        frame, issue_registry, label_registry, restore_state, translation,
    )

    hass = HomeAssistant(folder)
    hass.config.skip_pip = True
    hass.config_entries = ConfigEntries(hass, {})
    for part in (loader, frame, entity, translation, device_registry):
        part.async_setup(hass)
    await hass.config_entries.async_initialize()
    for registry in (area_registry, category_registry, device_registry, entity_registry,
                     floor_registry, issue_registry, label_registry):
        await registry.async_load(hass)
    await restore_state.async_load(hass)
    hass.set_state(CoreState.running)

    # The broker is there, and nothing that only it needs.
    hass.config.components.update({"http", "file_upload", "mqtt"})
    mqtt.async_publish = broker.publish
    tasmota.async_prepare_subscribe_topics = broker.prepare
    tasmota.async_subscribe_topics = broker.subscribe
    tasmota.async_unsubscribe_topics = broker.unsubscribe
    things.async_subscribe_connection_status = lambda _hass, _callback: lambda: None
    things.mqtt_connected = lambda _hass: True
    tasmota.PLATFORMS = [Platform.LIGHT, Platform.SWITCH]
    entry = ConfigEntry(
        version=1, minor_version=1, domain="tasmota", title="Tasmota", source="user", options={},
        data={"discovery_prefix": "tasmota/discovery"}, unique_id=None, subentries_data=None,
        discovery_keys=types.MappingProxyType({}),
    )
    await hass.config_entries.async_add(entry)
    await settle()
    assert entry.state.value == "loaded", entry.reason
    return hass, entry


async def answers(lamp, folder):
    """What becomes of `lamp`, by the number of the output, and what it is told."""
    from homeassistant.helpers import device_registry, entity_registry

    broker = Broker()
    hass, entry = await home_in(folder, broker)
    await broker.says(f"tasmota/discovery/{MAC}/config", json.dumps(announced(lamp)))
    await hass.async_block_till_done()
    known = entity_registry.async_get(hass)
    ids = {}
    for one in hass.states.async_entity_ids(("light", "switch")):
        # The address, two words, and the number of the output from 0 on.
        ids[int(known.async_get(one).unique_id.rsplit("_", 1)[1]) + 1] = one
    ids = dict(sorted(ids.items()))

    def shown():
        found = {}
        for output, one in ids.items():
            state = hass.states.get(one)
            attributes = {name: state.attributes[name] for name in ATTRIBUTES if name in state.attributes}
            found[output] = {"state": state.state, **json.loads(json.dumps(attributes))}
        return found

    known = device_registry.async_get(hass)
    [device] = device_registry.async_entries_for_config_entry(known, entry.entry_id)
    of_device = ("name", "manufacturer", "model", "sw_version")
    said = {
        "device": {name: getattr(device, name) for name in of_device}
        | {"connections": sorted(map(list, device.connections))},
        "outputs": {output: [one, hass.states.get(one).name] for output, one in ids.items()},
        "states": [], "told": [],
    }
    await broker.says("tele/lamp/LWT", "Online")
    for one in lamp["says"]:
        await broker.says("stat/lamp/RESULT", json.dumps(one))
        said["states"].append(shown())
    for service, output, data in lamp["wanted"]:
        broker.told.clear()
        domain, name = service.split(".")
        await hass.services.async_call(domain, name, {"entity_id": ids[output], **data}, blocking=True)
        await settle()
        said["told"].append([list(one) for one in broker.told])
    await broker.says("tele/lamp/LWT", "Offline")
    said["gone"] = shown()
    await hass.async_stop(force=True)
    return said


def asked(lamp):
    with tempfile.TemporaryDirectory() as folder:
        return asyncio.run(answers(lamp, folder))


def scales():
    """Value by value: what two lamps are when they say it, and what they are told."""
    def numbers(channels, says, attribute, wanted):
        said = asked({
            "name": "Reading lamp", "names": ["Reading lamp"], "outputs": 1, "channels": channels,
            "says": [{"POWER": "ON", **one} for one in says],
            "wanted": [["light.turn_on", 1, one] for one in wanted],
        })
        # The number is the last word of what a lamp is told.
        told = [int(one[-1][1].split()[-1]) for one in said["told"]]
        return [state[1][attribute] for state in said["states"]], told

    brightness, percent = numbers(
        1, [{"Dimmer": n} for n in range(101)], "brightness",
        [{"brightness": n} for n in range(1, 256)])
    kelvin, mireds = numbers(
        2, [{"Dimmer": 50, "Color": "4040", "CT": n} for n in range(153, 501)], "color_temp_kelvin",
        [{"color_temp_kelvin": n} for n in range(2000, 6501, 50)])
    return {
        "percent of a brightness from 1 to 255": percent,
        "brightness of 0 to 100 percent": brightness,
        "Kelvin of 153 to 500 mireds": kelvin,
        "mireds of 2000 to 6500 Kelvin, every 50th": mireds,
    }


def line(name, value):
    return f"    {json.dumps(name, ensure_ascii=False)}: {json.dumps(value, ensure_ascii=False)}"


def main():
    lamps = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
    found = [line(case, asked(lamp)) for case, lamp in lamps.items()]
    print("{")
    for package in ("homeassistant", "hatasmota"):
        print(f'  "{package}": "{importlib.metadata.version(package)}",')
    print('  "lamps": {\n' + ",\n".join(found) + "\n  },")
    print('  "scales": {\n' + ",\n".join(line(*scale) for scale in scales().items()) + "\n  }")
    print("}")


if __name__ == "__main__":
    main()
