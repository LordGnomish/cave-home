# SPDX-License-Identifier: Apache-2.0
"""Asks Home Assistant with aioshelly what it shows of the devices in the file
it is given, and what it tells them. `README.md` says how.

Everything in between is the original: a running core with its registers, the
integration with its coordinators and entities, and aioshelly, which speaks with
an imitated device. Of a device of the first generation only the sockets are
imitated: the client takes no other port than 80 for it.
"""

import asyncio
import importlib.metadata
import json
import logging
import pathlib
import sys
import tempfile
from unittest.mock import AsyncMock, MagicMock, patch

from aiohttp import WSMsgType, web
from aioshelly.block_device import COAP, BlockDevice
from aioshelly.rpc_device.wsrpc import RPCSource

from homeassistant import bootstrap, loader
from homeassistant.config_entries import SOURCE_USER, ConfigEntries, ConfigEntry
from homeassistant.const import ATTR_ENTITY_ID
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.entity import Entity
from homeassistant.helpers.json import json_bytes
from homeassistant.setup import async_setup_component

# What the integration names as needed, and has no part in how a device looks.
OTHERS = {"bluetooth", "http", "media_source", "stream", "websocket_api"}

# What the state of these is changes with each question.
TIMES = {"timestamp", "uptime"}


class Modern:
    """A device of the second generation or later: `/shelly` over HTTP, and
    JSON-RPC over a WebSocket at `/rpc`."""

    def __init__(self, case):
        self.case = case
        self.asked = []

    async def __aenter__(self):
        app = web.Application()
        app.add_routes([web.get("/shelly", self.hello), web.get("/rpc", self.talk)])
        self.runner = web.AppRunner(app)
        await self.runner.setup()
        site = web.TCPSite(self.runner, "127.0.0.1", 0)
        await site.start()
        self.port = site._server.sockets[0].getsockname()[1]
        return self

    async def __aexit__(self, *_):
        await self.runner.cleanup()

    async def hello(self, _):
        return web.json_response(self.case["info"])

    async def talk(self, request):
        line = web.WebSocketResponse()
        await line.prepare(request)
        async for message in line:
            if message.type is not WSMsgType.TEXT:
                break
            frame = json.loads(message.data)
            answer = self.answer(frame["method"], frame.get("params") or {})
            answer.update(id=frame["id"], src=self.case["info"]["id"], dst=frame["src"])
            await line.send_json(answer)
        return line

    def answer(self, method, params):
        case = self.case
        components = case.get("components", [])
        known = {
            "Shelly.GetDeviceInfo": case["info"],
            "Shelly.GetConfig": case["config"],
            "Shelly.GetStatus": case["status"],
            "Shelly.ListMethods": {"methods": []},
            "Shelly.GetComponents": {
                "components": components, "cfg_rev": 1, "offset": 0,
                "total": len(components),
            },
            "BluTrv.GetRemoteConfig": {"config": {"trv:0": {"id": 0, "enable": True}}},
        }
        known.update(case.get("answers", {}))
        if method in known:
            return {"result": known[method]}
        self.asked.append([method, params])
        return {"result": {}}


class First:
    """A device of the first generation: its answers over HTTP, and its messages
    from the bytes on."""

    def __init__(self, case):
        self.case = case
        self.asked = []
        self.port = 80
        self.coap = COAP()
        self.coap.request = self.request

    async def __aenter__(self):
        return self

    async def __aexit__(self, *_):
        pass

    async def hello(self, *_, **__):
        return self.case["info"]

    async def http(self, _, path, params=None):
        if path in ("settings", "status"):
            return self.case[path]
        if path == "cit/d":
            return self.description()
        self.asked.append([path, {key: str(value) for key, value in (params or {}).items()}])
        kind, _, number = path.partition("/")
        parts = self.case["status"].get({"color": "lights", "white": "lights"}.get(kind, f"{kind}s"))
        return dict(parts[int(number)]) if parts and number.isdecimal() else {}

    async def request(self, address, path):
        said = self.description() if path == "d" else self.state()
        self.says(said, 69, address)

    def says(self, said, code, address="127.0.0.1"):
        """Hear `said` in a message, as an answer (69) or by itself (30)."""
        device = f"{self.case['info']['type']}#{self.case['info']['mac']}#2".encode()
        message = bytes([0x50, code, 0, 7, 0xB3]) + b"cit\x01s"
        # The option 3332, which is 3321 after the one before: 269 and 3052.
        length = len(device)
        if length < 13:
            message += bytes([0xE0 | length, 0x0B, 0xEC])
        else:
            message += bytes([0xED, 0x0B, 0xEC, length - 13])
        message += device + b"\xff" + json.dumps(said).encode()
        self.coap.datagram_received(message, (address, 5683))

    def blocks(self):
        return list(dict.fromkeys(block for block, *_ in self.case["values"]))

    def description(self):
        blocks = self.blocks()
        return {
            "blk": [{"I": place + 1, "D": block} for place, block in enumerate(blocks)],
            "sen": [
                {
                    "I": 1000 + place, "T": "T" if unit in ("C", "F") else "S", "D": name,
                    "U": unit, "L": blocks.index(block) + 1,
                }
                for place, (block, name, unit, _) in enumerate(self.case["values"])
            ],
        }

    def state(self):
        values = enumerate(self.case["values"])
        return {"G": [[0, 1000 + place, one[3]] for place, one in values if one[3] is not None]}


async def home(folder):
    """A core without its web pages, its database and its cloud."""
    hass = HomeAssistant(folder)
    hass.config.skip_pip = True
    hass.config_entries = ConfigEntries(hass, {})
    hass.http = MagicMock()
    loader.async_setup(hass)
    await hass.config_entries.async_initialize()
    await bootstrap.async_load_base_functionality(hass)
    hass.config.components.update(OTHERS)
    if not await async_setup_component(hass, "shelly", {}):
        raise RuntimeError("the integration has not started")
    return hass


def plain(value):
    """`value` as it goes over the line to a page."""
    return json.loads(json_bytes(value))


async def shown(hass, device, hidden):
    """Set up `device`, and return what the home shows of it, by the kind of each
    entity and its unique id."""
    case = device.case
    info = case["info"]
    is_first = isinstance(device, First)
    if is_first:
        sleep = case["settings"].get("sleep_mode")
        period = sleep["period"] * (3600 if sleep["unit"] == "h" else 60) if sleep else 0
    else:
        period = case["status"]["sys"].get("wakeup_period", 0)
    entry = ConfigEntry(
        version=1, minor_version=3, domain="shelly", title=info["mac"], source=SOURCE_USER,
        unique_id=info["mac"], options={}, discovery_keys={}, subentries_data=(),
        data={
            "host": "127.0.0.1", "port": device.port, "sleep_period": period,
            "model": info["type"] if is_first else info["model"], "gen": info.get("gen", 1),
        },
    )
    await hass.config_entries.async_add(entry)
    if period:
        # It is set up when it wakes up.
        if is_first:
            entry.runtime_data.block.device._coap_message_received(MagicMock(payload=None))
        else:
            entry.runtime_data.rpc.device._on_notification(
                RPCSource.SERVER, "NotifyFullStatus", case["status"]
            )
    await hass.async_block_till_done(wait_background_tasks=True)
    known = {}
    for one in er.async_entries_for_config_entry(er.async_get(hass), entry.entry_id):
        state = hass.states.get(one.entity_id)
        if state is None:
            continue
        attributes = plain(state.attributes)
        # A set, which has another order each time.
        attributes.get("event_types", []).sort()
        is_time = attributes.get("device_class") in TIMES
        known[f"{one.domain} {one.unique_id}"] = {
            "id": one.entity_id,
            "state": "a time" if is_time else state.state,
            "attributes": attributes,
        }
        if (one.domain, one.unique_id) in hidden:
            known[f"{one.domain} {one.unique_id}"]["hidden"] = True
    return entry, known


async def ask(hass, case, hidden):
    """What the home shows of the device `case`, and what it tells it."""
    is_first = "values" in case
    async with (First if is_first else Modern)(case) as device:
        with (
            patch("homeassistant.components.shelly.get_coap_context", AsyncMock(return_value=getattr(device, "coap", None))),
            patch("homeassistant.components.shelly.coordinator.async_manage_coiot_issues_task", AsyncMock()),
            patch("homeassistant.components.shelly.async_remove_scanner"),
            patch("aioshelly.block_device.device.get_info", getattr(device, "hello", None)),
            patch.object(BlockDevice, "http_request", getattr(device, "http", None)),
        ):
            entry, known = await shown(hass, device, hidden)
            orders = []
            for service, unique_id, data in case.get("orders", []):
                device.asked.clear()
                domain, name = service.split(".")
                key = f"{domain} {unique_id}"
                if key not in known:
                    raise KeyError(f"{key} is not one of {sorted(known)}")
                entity = known[key]["id"]
                try:
                    await hass.services.async_call(
                        domain, name, {ATTR_ENTITY_ID: entity, **data}, blocking=True
                    )
                    orders.append(list(device.asked))
                except HomeAssistantError as error:
                    orders.append(type(error).__name__)
            await hass.config_entries.async_remove(entry.entry_id)
            await hass.async_block_till_done(wait_background_tasks=True)
    for one in known.values():
        del one["id"]
    answer = {"shown": dict(sorted(known.items()))}
    if orders:
        answer["asked"] = orders
    return answer


def lines(value, depth, margin=""):
    """JSON with a line for each entity."""
    if not depth or not value or not isinstance(value, dict):
        return json.dumps(value, ensure_ascii=False)
    inner = [
        f"{margin} {json.dumps(key, ensure_ascii=False)}: {lines(one, depth - 1, margin + ' ')}"
        for key, one in value.items()
    ]
    return "{\n" + ",\n".join(inner) + "\n" + margin + "}"


async def main(path, *names):
    cases = json.loads(pathlib.Path(path).read_text())
    hidden = set()
    was = Entity.entity_registry_enabled_default

    def is_enabled(entity):
        """Have all of them, and know which of them a home does not show."""
        if not was.__get__(entity):
            hidden.add((entity.platform.domain, entity.unique_id))
        return True

    answers = {}
    with (
        tempfile.TemporaryDirectory() as folder,
        patch.object(Entity, "entity_registry_enabled_default", property(is_enabled)),
    ):
        hass = await home(folder)
        for name, case in cases.items():
            if not names or name in names:
                answers[name] = await ask(hass, case, hidden)
        await hass.async_stop(force=True)
    releases = {
        name: importlib.metadata.version(name) for name in ("homeassistant", "aioshelly")
    }
    print(lines({"releases": releases, "devices": answers}, 4))


if __name__ == "__main__":
    logging.basicConfig(level=logging.ERROR, stream=sys.stderr)
    asyncio.run(main(*sys.argv[1:]))
