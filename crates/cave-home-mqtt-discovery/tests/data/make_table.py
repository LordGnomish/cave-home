# SPDX-License-Identifier: Apache-2.0
"""Writes `announcements.json`: announcements of our own, and what is said and
asked afterwards. `ask_home_assistant.py` adds what Home Assistant makes of
them."""

import json
import pathlib

CASES = []


def case(name, component, config, *steps, **more):
    CASES.append({"name": name, "component": component, "config": config, "steps": list(steps)} | more)


def say(topic, payload, kept=False):
    text = payload if isinstance(payload, str) else json.dumps(payload)
    return {"say": [topic, text, kept]}


def call(service, entity_id, **data):
    return {"call": [service, {"entity_id": entity_id} | data]}


def wait(seconds):
    return {"wait": seconds}


DEVICE = {"ids": ["0815"], "name": "Hall"}

# ---- what all kinds have in common ------------------------------------------
case("short names", "switch", {"~": "home/plug", "cmd_t": "~/set", "stat_t": "~/state", "uniq_id": "p1", "name": "Plug", "dev": DEVICE}, say("home/plug/state", "ON"), call("switch.turn_off", "switch.hall_plug"))
case("long names", "switch", {"command_topic": "home/plug/set", "state_topic": "home/plug/state", "unique_id": "p1", "name": "Plug", "device": {"identifiers": "0815", "name": "Hall", "manufacturer": "Example", "model": "One", "suggested_area": "Kitchen"}}, say("home/plug/state", "OFF"))
case("base at the end", "switch", {"~": "plug", "cmd_t": "set/~", "stat_t": "state/~", "name": "Plug"}, say("state/plug", "ON"), call("switch.turn_on", "switch.plug"))
case("base only in topics", "switch", {"~": "plug", "cmd_t": "~/set", "pl_on": "~on", "name": "~x"}, call("switch.turn_on", "switch.x"))
case("name is null", "switch", {"cmd_t": "a", "name": None, "uniq_id": "1", "dev": DEVICE})
case("no name", "switch", {"cmd_t": "a", "uniq_id": "1", "dev": DEVICE})
case("no name and no device", "switch", {"cmd_t": "a"})
case("device without a name", "switch", {"cmd_t": "a", "uniq_id": "1", "name": "Plug", "dev": {"ids": "0815"}})
case("default entity id", "switch", {"cmd_t": "a", "name": "Plug", "def_ent_id": "switch.the_old_one", "uniq_id": "1"})
case("default entity id of another domain", "switch", {"cmd_t": "a", "name": "Plug", "def_ent_id": "light.lamp", "uniq_id": "1"})
case("numbers for text", "switch", {"cmd_t": "a", "name": 7, "pl_on": 1, "pl_off": 0, "stat_t": "b"}, say("b", "1"), say("b", "0"), call("switch.turn_on", "switch.7"))
case("truth as text", "switch", {"cmd_t": "a", "name": "Plug", "pl_on": True, "pl_off": False, "stat_t": "b"}, say("b", "True"), say("b", "true"), say("b", "False"))
case("fields nobody knows", "switch", {"cmd_t": "a", "name": "Plug", "color": "green"})
case("icon and picture", "switch", {"cmd_t": "a", "name": "Plug", "ic": "mdi:fan", "ent_pic": "https://example.com/a.png"})
case("icon that is none", "switch", {"cmd_t": "a", "name": "Plug", "ic": "fan"})
case("no command topic", "switch", {"name": "Plug"})
case("command topic with a wildcard", "switch", {"cmd_t": "a/+", "name": "Plug"})
case("command topic is empty", "switch", {"cmd_t": "", "name": "Plug"})
case("command topic is null", "switch", {"cmd_t": None, "name": "Plug"})
case("state topic with a broken wildcard", "switch", {"cmd_t": "a", "stat_t": "b/x+", "name": "Plug"})
case("state topic with a wildcard", "switch", {"cmd_t": "a", "stat_t": "b/+/c", "name": "Plug"}, say("b/1/c", "ON"))
case("quality of service", "switch", {"cmd_t": "a", "qos": 2, "ret": True, "name": "Plug"}, call("switch.turn_on", "switch.plug"))
case("quality of service as text", "switch", {"cmd_t": "a", "qos": "1", "ret": "yes", "name": "Plug"}, call("switch.turn_on", "switch.plug"))
case("quality of service that is none", "switch", {"cmd_t": "a", "qos": 3, "name": "Plug"})
case("retain that is none", "switch", {"cmd_t": "a", "ret": "maybe", "name": "Plug"})
case("not wanted at first", "switch", {"cmd_t": "a", "en": False, "uniq_id": "1", "name": "Plug"})
case("category", "switch", {"cmd_t": "a", "ent_cat": "config", "name": "Plug"})
case("category that is none", "switch", {"cmd_t": "a", "ent_cat": "other", "name": "Plug"})
case("device without identity", "switch", {"cmd_t": "a", "name": "Plug", "dev": {"name": "Hall"}})
case("device with an unknown field", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"ids": "1", "colour": "green"}})
case("device with a connection", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"cns": [["mac", "00:00:5E:00:53:01"]], "name": "Hall"}})
case("device with half a connection", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"cns": [["mac"]], "name": "Hall"}})
case("device with all fields", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"ids": ["1", 2], "name": "Hall", "mf": "Example", "mdl": "One", "mdl_id": "O1", "hw": 1.5, "sw": "2", "sn": "3", "sa": "Hall", "cu": "http://192.0.2.7/", "via_device": "hub"}})
for at, address in enumerate(["00-00-5E-00-53-01", "0000.5E00.5301", "00005E005301", "00:00-5E:00-53:01", "00005E00530", "5E:00:53:01"]):
    case(f"device with a hardware address, {at}", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"cns": [["mac", address], ["upnp", "One"]], "name": "Hall"}})
for at, address in enumerate(["https://hall.example.com/a", "http:///a", "http://", "ftp://hall.example.com", "homeassistant://a"]):
    case(f"device with a page, {at}", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"ids": "1", "cu": address}})
    case(f"picture, {at}", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "ent_pic": address})
case("device with a page that is none", "switch", {"cmd_t": "a", "name": "Plug", "uniq_id": "1", "dev": {"ids": "1", "cu": "hall.example.com"}})
case("origin", "switch", {"cmd_t": "a", "name": "Plug", "o": {"name": "tool", "sw": "1", "url": "https://example.org"}})
case("origin without a name", "switch", {"cmd_t": "a", "name": "Plug", "o": {"sw": "1"}})
case("a name in quotes", "switch", {"cmd_t": "a", "name": "Büro \"A\""})
CASES.append({"name": "no JSON", "component": "switch", "payload": "{cmd_t: a}", "steps": []})
CASES.append({"name": "a list", "component": "switch", "payload": "[1, 2]", "steps": []})
CASES.append({"name": "a text", "component": "switch", "payload": "\"x\"", "steps": []})
CASES.append({"name": "nothing in it", "component": "switch", "payload": "{}", "steps": []})
CASES.append({"name": "with a node", "topic": "homeassistant/switch/hall-1/plug_2/config", "component": "switch", "payload": "{\"cmd_t\": \"a\", \"name\": \"Plug\"}", "steps": []})
CASES.append({"name": "a topic with another sign", "topic": "homeassistant/switch/hall.1/config", "component": "switch", "payload": "{\"cmd_t\": \"a\", \"name\": \"Plug\"}", "steps": []})

# ---- there or not -----------------------------------------------------------
PLUG = {"cmd_t": "set", "stat_t": "state", "name": "Plug"}
case("one topic", "switch", PLUG | {"avty_t": "there"}, say("state", "ON"), say("there", "online"), say("there", "offline"), say("state", "OFF"), say("there", "what"), say("there", "online"))
case("one topic with words", "switch", PLUG | {"avty_t": "there", "pl_avail": "yes", "pl_not_avail": "no"}, say("there", "online"), say("there", "yes"), say("there", "no"))
case("one topic with a template", "switch", PLUG | {"avty_t": "there", "avty_tpl": "{{ 'online' if value_json.up else 'offline' }}"}, say("there", {"up": True}), say("there", {"up": False}))
AB = [{"t": "a/there"}, {"topic": "b/there", "pl_avail": "1", "pl_not_avail": "0", "val_tpl": "{{ value_json.n }}"}]
for mode in ("all", "any", "latest"):
    case(f"a list, {mode}", "switch", PLUG | {"avty": AB, "avty_mode": mode}, say("a/there", "online"), say("b/there", {"n": 1}), say("a/there", "offline"), say("b/there", {"n": 0}), say("a/there", "online"))
case("a list without a mode", "switch", PLUG | {"avty": AB}, say("a/there", "online"), say("b/there", {"n": 0}))
case("one and not a list", "switch", PLUG | {"avty": {"t": "a/there"}}, say("a/there", "online"))
case("a mode that is none", "switch", PLUG | {"avty": AB, "avty_mode": "most"})
case("both forms", "switch", PLUG | {"avty": AB, "avty_t": "there"})
case("a list with an entry without a topic", "switch", PLUG | {"avty": [{"pl_avail": "1"}]})
case("the base in the list", "switch", PLUG | {"~": "home", "avty": [{"t": "~/there"}]}, say("home/there", "online"))
case("an empty list", "switch", PLUG | {"avty": []}, say("state", "ON"))

# ---- more attributes --------------------------------------------------------
case("attributes", "switch", PLUG | {"json_attr_t": "more"}, say("more", {"power": 5, "icon": "x", "friendly_name": "y", "list": [1, {"a": None}], "state": 1, "supported_features": 4}), say("more", "[1]"), say("more", "no"), say("more", {"watt": 1.5}))
case("attributes with a template", "switch", PLUG | {"json_attr_t": "more", "json_attr_tpl": "{{ value_json.data | tojson }}"}, say("more", {"data": {"a": 1, "b": "ü"}}))
case("attributes and not there", "switch", PLUG | {"json_attr_t": "more", "avty_t": "there"}, say("more", {"a": 1}), say("there", "online"), say("there", "offline"))

# ---- switch -----------------------------------------------------------------
case("switch with words", "switch", {"cmd_t": "a", "stat_t": "b", "pl_on": "start", "pl_off": "stop", "stat_on": "running", "stat_off": "idle", "name": "Pump"}, say("b", "start"), say("b", "running"), say("b", "idle"), say("b", "None"), say("b", ""), call("switch.turn_on", "switch.pump"), call("switch.turn_off", "switch.pump"))
case("switch with templates", "switch", {"cmd_t": "a", "stat_t": "b", "val_tpl": "{{ value_json.relay }}", "cmd_tpl": "{\"relay\": \"{{ value }}\", \"of\": \"{{ entity_id }}\", \"name\": \"{{ name }}\"}", "name": "Pump"}, say("b", {"relay": "ON"}), say("b", {"other": 1}), say("b", "OFF"), call("switch.turn_on", "switch.pump"))
case("switch without a state", "switch", {"cmd_t": "a", "name": "Pump"}, call("switch.turn_on", "switch.pump"), call("switch.toggle", "switch.pump"))
case("switch that is assumed", "switch", {"cmd_t": "a", "stat_t": "b", "opt": True, "name": "Pump"}, call("switch.turn_on", "switch.pump"), say("b", "OFF"))
case("switch with a class", "switch", {"cmd_t": "a", "dev_cla": "outlet", "name": "Pump"})
case("switch with a class in capitals", "switch", {"cmd_t": "a", "dev_cla": "OUTLET", "name": "Pump"})
case("switch with a class that is none", "switch", {"cmd_t": "a", "dev_cla": "pump", "name": "Pump"})
case("switch with a broken template", "switch", {"cmd_t": "a", "stat_t": "b", "val_tpl": "{{ value_json.", "name": "Pump"})
case("switch that answers a command", "switch", {"cmd_t": "a", "stat_t": "b", "name": "Pump"}, call("switch.turn_on", "switch.pump"), say("b", "ON"), call("switch.toggle", "switch.pump"))

# ---- light, basic -----------------------------------------------------------
L = {"name": "Lamp", "cmd_t": "set", "stat_t": "state"}
ON = say("state", "ON")
E = "light.lamp"
case("light on and off", "light", L, ON, say("state", "None"), say("state", "x"), say("state", "OFF"), call("light.turn_on", E), call("light.turn_on", E, brightness=9), call("light.turn_off", E))
case("light with brightness", "light", L | {"bri_cmd_t": "b/set", "bri_stat_t": "b"}, ON, say("b", "128"), say("b", "0"), say("b", "300"), say("b", ""), say("b", "x"), call("light.turn_on", E, brightness=50), call("light.turn_on", E), say("state", "OFF"), ON)
case("light with brightness in percent", "light", L | {"bri_cmd_t": "b/set", "bri_stat_t": "b", "bri_scl": 100}, ON, say("b", "50"), say("b", "1"), say("b", "2.6"), call("light.turn_on", E, brightness=1), call("light.turn_on", E, brightness=127), call("light.turn_on", E, brightness=255))
case("light first on", "light", L | {"bri_cmd_t": "b/set", "bri_stat_t": "b", "on_cmd_type": "first"}, call("light.turn_on", E, brightness=50), call("light.turn_off", E))
case("light on by brightness", "light", L | {"bri_cmd_t": "b/set", "bri_stat_t": "b", "on_cmd_type": "brightness"}, call("light.turn_on", E), say("b", "77"), call("light.turn_on", E), call("light.turn_on", E, brightness=50))
case("light with another way on", "light", L | {"on_cmd_type": "middle"})
case("light with templates", "light", L | {"stat_val_tpl": "{{ value_json.s }}", "bri_cmd_t": "b/set", "bri_stat_t": "state", "bri_val_tpl": "{{ value_json.b }}", "bri_cmd_tpl": "{\"b\": {{ value }}}"}, say("state", {"s": "ON", "b": 9}), say("state", {"s": "OFF"}), say("state", {"s": "ON", "b": 200}), call("light.turn_on", E, brightness=31))
case("light with a temperature", "light", L | {"clr_temp_cmd_t": "c/set", "clr_temp_stat_t": "c"}, ON, say("c", "250"), say("c", "153"), call("light.turn_on", E, color_temp_kelvin=3000))
case("light with a temperature in Kelvin", "light", L | {"clr_temp_cmd_t": "c/set", "clr_temp_stat_t": "c", "clr_temp_k": True, "min_k": 2200, "max_k": 6000}, ON, say("c", "4000"), call("light.turn_on", E, color_temp_kelvin=2700), say("state", "OFF"))
case("light with limits in mireds", "light", L | {"clr_temp_cmd_t": "c/set", "min_mirs": 160, "max_mirs": 454, "clr_temp_cmd_tpl": "K{{ value }}"}, ON, call("light.turn_on", E, color_temp_kelvin=5000))
case("light with a wrong value", "light", L | {"clr_temp_cmd_t": "c/set", "clr_temp_stat_t": "c"}, ON, say("c", "200"), say("c", "warm"), say("c", "0"), say("c", ""))
case("light with hue", "light", L | {"hs_cmd_t": "h/set", "hs_stat_t": "h", "bri_cmd_t": "b/set", "bri_stat_t": "b"}, ON, say("b", "200"), say("h", "300,60"), say("h", "red"), say("h", "120.1234,33.3333"), call("light.turn_on", E, hs_color=[30.5, 44]))
case("light with red, green, blue", "light", L | {"rgb_cmd_t": "r/set", "rgb_stat_t": "r"}, ON, say("r", "255,128,0"), say("r", "10,20,30"), say("r", "0,0,0"), call("light.turn_on", E, rgb_color=[255, 100, 50]), call("light.turn_on", E, rgb_color=[255, 100, 50], brightness=100), call("light.turn_on", E, brightness=128))
case("light with red, green, blue and brightness", "light", L | {"rgb_cmd_t": "r/set", "rgb_stat_t": "r", "rgb_cmd_tpl": "{{ '#%02x%02x%02x' | format(red, green, blue) }}", "bri_cmd_t": "b/set", "bri_stat_t": "b"}, ON, say("b", "64"), say("r", "10,20,30"), call("light.turn_on", E, rgb_color=[255, 100, 50], brightness=100))
case("light with four colours", "light", L | {"rgbw_cmd_t": "r/set", "rgbw_stat_t": "r", "rgbw_cmd_tpl": "{{ red }}/{{ green }}/{{ blue }}/{{ white }}"}, ON, say("r", "255,128,0,64"), say("r", "0,0,0,40"), call("light.turn_on", E, rgbw_color=[1, 2, 3, 4], brightness=255))
case("light with five colours", "light", L | {"rgbww_cmd_t": "r/set", "rgbww_stat_t": "r", "rgbww_cmd_tpl": "{{ red }}/{{ green }}/{{ blue }}/{{ cold_white }}/{{ warm_white }}"}, ON, say("r", "255,128,0,64,32"), say("r", "0,0,0,40,80"), call("light.turn_on", E, rgbww_color=[10, 20, 30, 40, 50], brightness=128))
case("light with x and y", "light", L | {"xy_cmd_t": "x/set", "xy_stat_t": "x", "xy_cmd_tpl": "{{ x }};{{ y }}"}, ON, say("x", "0.323,0.329"), say("x", "0.675,0.322"), call("light.turn_on", E, xy_color=[0.3, 0.4]))
case("light with colours and temperature", "light", L | {"hs_cmd_t": "h/set", "hs_stat_t": "h", "clr_temp_cmd_t": "c/set", "clr_temp_stat_t": "c", "bri_cmd_t": "b/set", "bri_stat_t": "b"}, ON, say("b", "255"), say("h", "10,90"), say("c", "300"), say("h", "200,50"))
case("light that says its mode", "light", L | {"hs_cmd_t": "h/set", "hs_stat_t": "h", "clr_temp_cmd_t": "c/set", "clr_temp_stat_t": "c", "clrm_stat_t": "m"}, say("m", "hs"), ON, say("h", "10,90"), say("c", "300"), say("m", "color_temp"))
case("light with white", "light", L | {"rgb_cmd_t": "r/set", "rgb_stat_t": "r", "whit_cmd_t": "w/set", "whit_scl": 100}, ON, say("r", "9,9,9"), call("light.turn_on", E, white=128))
case("light with white only", "light", L | {"whit_cmd_t": "w/set"})
case("light with effects", "light", L | {"fx_cmd_t": "e/set", "fx_stat_t": "e", "fx_list": ["rainbow", "party"]}, ON, say("e", "party"), call("light.turn_on", E, effect="rainbow"), say("state", "OFF"))
case("light without states", "light", {"name": "Lamp", "cmd_t": "set", "bri_cmd_t": "b/set", "clr_temp_cmd_t": "c/set", "hs_cmd_t": "h/set"}, call("light.turn_on", E, brightness=100, color_temp_kelvin=4000), call("light.turn_on", E, hs_color=[50, 50]), call("light.turn_on", E), call("light.turn_off", E))
case("light that is assumed", "light", L | {"opt": True, "bri_cmd_t": "b/set", "bri_stat_t": "b"}, call("light.turn_on", E, brightness=100), say("state", "OFF"))
case("light with other words", "light", L | {"pl_on": "1", "pl_off": "0"}, say("state", "1"), say("state", "0"), call("light.turn_on", E))
case("light with another schema", "light", L | {"schema": "special"})
case("light with more attributes", "light", L | {"json_attr_t": "more"}, say("more", {"brightness": 5, "color_mode": "x", "hours": 7}))

# ---- light, JSON ------------------------------------------------------------
J = L | {"schema": "json"}


def js(**said):
    return say("state", said)


case("JSON on and off", "light", J, js(state="ON"), js(state="OFF"), js(state=None), js(state="x"), say("state", "x"), js(brightness=5), call("light.turn_on", E), call("light.turn_off", E))
case("JSON with brightness", "light", J | {"schema": "JSON", "brightness": True}, js(state="ON", brightness=100), js(state="ON"), js(state="ON", brightness=0), js(state="ON", brightness="x"), js(state="ON", brightness=999), call("light.turn_on", E, brightness=77), js(state="OFF"))
case("JSON with brightness in percent", "light", J | {"brightness": True, "bri_scl": 100}, js(state="ON", brightness=50), js(state="ON", brightness=1), js(state="ON", brightness=100), call("light.turn_on", E, brightness=1), call("light.turn_on", E, brightness=127), call("light.turn_on", E, brightness=254))
case("JSON with modes", "light", J | {"brightness": True, "sup_clrm": ["color_temp", "hs"]}, js(state="ON", color_mode="color_temp", color_temp=250, brightness=9), js(state="ON", color_mode="hs", color={"h": 10, "s": 20.5}), js(state="ON", color_mode="rgb", color={"r": 1, "g": 2, "b": 3}), js(state="ON", color_mode="hs", color={"h": 11}), js(state="ON", color_mode="color_temp"), call("light.turn_on", E, color_temp_kelvin=3000), call("light.turn_on", E, hs_color=[1, 2], brightness=3), js(state="OFF"))
case("JSON in Kelvin", "light", J | {"brightness": True, "sup_clrm": ["color_temp"], "clr_temp_k": True, "min_k": 2000, "max_k": 7000}, js(state="ON", color_mode="color_temp", color_temp=3000, brightness=255), js(state="ON", color_temp=5000), call("light.turn_on", E, color_temp_kelvin=4000))
case("JSON with red, green, blue", "light", J | {"brightness": True, "sup_clrm": ["rgb"]}, js(state="ON", color_mode="rgb", color={"r": 200, "g": 100, "b": 50}, brightness=128), call("light.turn_on", E, rgb_color=[255, 0, 9], brightness=100))
case("JSON with red, green, blue and no brightness", "light", J | {"sup_clrm": ["rgb"]}, js(state="ON", color_mode="rgb", color={"r": 200, "g": 100, "b": 50}, brightness=128), call("light.turn_on", E, rgb_color=[255, 0, 9], brightness=100))
case("JSON with four and five colours", "light", J | {"brightness": True, "sup_clrm": ["rgbw", "rgbww", "xy"]}, js(state="ON", color_mode="rgbw", color={"r": 200, "g": 100, "b": 50, "w": 7}, brightness=1), js(state="ON", color_mode="rgbww", color={"r": 200, "g": 100, "b": 50, "c": 7, "w": 70}), js(state="ON", color_mode="xy", color={"x": 0.2, "y": 0.3}), call("light.turn_on", E, rgbw_color=[1, 2, 3, 4]), call("light.turn_on", E, rgbww_color=[1, 2, 3, 4, 5]), call("light.turn_on", E, xy_color=[0.25, 0.5]))
case("JSON with white", "light", J | {"brightness": True, "sup_clrm": ["rgb", "white"], "whit_scl": 100}, js(state="ON", color_mode="white", brightness=128), call("light.turn_on", E, white=200))
case("JSON with modes that do not go together", "light", J | {"sup_clrm": ["brightness", "hs"]})
case("JSON with a mode that is none", "light", J | {"sup_clrm": ["warm"]})
case("JSON with effects", "light", J | {"effect": True, "fx_list": ["a", "b"]}, js(state="ON", effect="a"), call("light.turn_on", E, effect="b"), js(state="OFF"))
case("JSON with a transition and a flash", "light", J | {"flsh_tsht": 3}, call("light.turn_on", E, transition=2), call("light.turn_on", E, flash="short"), call("light.turn_on", E, flash="long"), call("light.turn_off", E, transition=1.5))
case("JSON without a transition", "light", J | {"trns": False, "flsh": False}, call("light.turn_on", E, transition=2))
case("JSON without states", "light", {"schema": "json", "name": "Lamp", "cmd_t": "set", "brightness": True, "sup_clrm": ["color_temp", "hs"]}, call("light.turn_on", E, brightness=100, color_temp_kelvin=4000), call("light.turn_on", E, hs_color=[50, 50]), call("light.turn_off", E))

# ---- light, with templates --------------------------------------------------
M = L | {"schema": "template", "cmd_on_tpl": "on{% if brightness is defined %},b{{ brightness }}{% endif %}{% if color_temp is defined %},c{{ color_temp }}{% endif %}{% if red is defined %},{{ red }}/{{ green }}/{{ blue }}/{{ hue }}/{{ sat }}{% endif %}{% if effect is defined %},{{ effect }}{% endif %}{% if flash is defined %},{{ flash }}{% endif %}{% if transition is defined %},t{{ transition }}{% endif %}", "cmd_off_tpl": "off{% if transition is defined %},t{{ transition }}{% endif %}", "stat_tpl": "{{ value.split(',')[0] }}"}
BRI = {"bri_tpl": "{{ value.split(',')[1] }}"}
RGB = {"r_tpl": "{{ value.split(',')[3] }}", "g_tpl": "{{ value.split(',')[4] }}", "b_tpl": "{{ value.split(',')[5] }}"}
case("template on and off", "light", M, say("state", "on"), say("state", "off"), say("state", "None"), say("state", ""), say("state", "x"), call("light.turn_on", E), call("light.turn_on", E, brightness=5), call("light.turn_on", E, transition=2, flash="short"), call("light.turn_off", E, transition=3))
case("template with brightness", "light", M | BRI, say("state", "on,100"), say("state", "on,0"), say("state", "on,x"), say("state", "on"), say("state", "off,20"), call("light.turn_on", E, brightness=77))
case("template with a temperature", "light", M | BRI | {"clr_temp_tpl": "{{ value.split(',')[2] }}"}, say("state", "on,100,250"), say("state", "on,100,x"), say("state", "on,100,None"), call("light.turn_on", E, color_temp_kelvin=3000))
case("template with a temperature in Kelvin", "light", M | {"clr_temp_k": True, "clr_temp_tpl": "{{ value.split(',')[2] }}"}, say("state", "on,100,2500"), call("light.turn_on", E, color_temp_kelvin=3000))
case("template with colours", "light", M | BRI | RGB, say("state", "on,100,,255,128,0"), say("state", "on,100,,x,1,2"), say("state", "on,100,,None,None,None"), call("light.turn_on", E, hs_color=[30, 50], brightness=128))
case("template with colours and no brightness", "light", M | RGB, say("state", "on,100,,255,128,0"), call("light.turn_on", E, hs_color=[30, 50], brightness=128), call("light.turn_on", E, hs_color=[250, 100]))
case("template with everything", "light", M | BRI | RGB | {"clr_temp_tpl": "{{ value.split(',')[2] }}", "fx_list": ["a", "b"], "fx_tpl": "{{ value.split(',')[6] }}"}, say("state", "on,100,250,None,None,None,a"), say("state", "on,100,None,255,0,0,b"), say("state", "on,100,300,,,,c"), say("state", "on,50,300,None,None,None"), call("light.turn_on", E, effect="b"), say("state", "off"))
case("template without states", "light", {"schema": "template", "name": "Lamp", "cmd_t": "set", "cmd_on_tpl": "on{{ brightness }}", "cmd_off_tpl": "off", "bri_tpl": "x", "clr_temp_tpl": "x"} | RGB, call("light.turn_on", E, brightness=9), call("light.turn_on", E, hs_color=[10, 20]), call("light.turn_on", E, color_temp_kelvin=4000), call("light.turn_off", E))
case("template and no template for the state", "light", {k: v for k, v in M.items() if k != "stat_tpl"}, say("state", "on"), call("light.turn_on", E))
case("template with two colours of three", "light", M | {"r_tpl": "1", "g_tpl": "1"}, say("state", "on"))
case("template that does not say how to go off", "light", {k: v for k, v in M.items() if k != "cmd_off_tpl"})

# ---- binary sensor ----------------------------------------------------------
B = {"name": "Door", "stat_t": "b"}
case("binary sensor", "binary_sensor", B | {"dev_cla": "door"}, say("b", "ON"), say("b", "OFF"), say("b", "None"), say("b", "x"), say("b", " "), say("b", "ON", True))
case("binary sensor named by its class", "binary_sensor", {"stat_t": "b", "dev_cla": "motion", "uniq_id": "1", "dev": DEVICE})
case("binary sensor without a name", "binary_sensor", {"stat_t": "b", "uniq_id": "1", "dev": DEVICE})
case("binary sensor with words", "binary_sensor", B | {"pl_on": "open", "pl_off": "shut", "val_tpl": "{{ value_json.c }}"}, say("b", {"c": "open"}), say("b", {"c": "shut"}), say("b", {"d": 1}))
case("binary sensor with a delay", "binary_sensor", B | {"off_dly": 5}, say("b", "ON"), wait(3), say("b", "ON"), wait(3), wait(3), say("b", "ON"), say("b", "OFF"), wait(9))
case("binary sensor that expires", "binary_sensor", B | {"exp_aft": 4}, say("b", "ON"), wait(3), say("b", "x"), wait(3), wait(3), say("b", "OFF"))
case("binary sensor that never expires", "binary_sensor", B | {"exp_aft": 0}, say("b", "ON"), wait(3))
case("binary sensor with a wrong delay", "binary_sensor", B | {"off_dly": -1})
case("binary sensor without a topic", "binary_sensor", {"name": "Door"})
case("binary sensor with a class that is none", "binary_sensor", B | {"dev_cla": "hatch"})
case("binary sensor from a number", "binary_sensor", B | {"val_tpl": "{% if value_json.battery | int < 20 %}ON{% else %}OFF{% endif %}"}, say("b", {"battery": 10}), say("b", {"battery": 50}), say("b", {"battery": "x"}))

# ---- sensor -----------------------------------------------------------------
S = {"name": "Meter", "stat_t": "s"}
case("sensor with text", "sensor", S, say("s", "idle"), say("s", ""), say("s", "None"), say("s", "x" * 255), say("s", "y" * 256))
case("sensor with a unit", "sensor", S | {"unit_of_meas": "W", "dev_cla": "power", "stat_cla": "measurement"}, say("s", "12"), say("s", "12.50"), say("s", ""), say("s", "None"))
case("sensor with words where a number is due", "sensor", S | {"unit_of_meas": "W"}, say("s", "12"), say("s", "high"))
case("sensor with a precision", "sensor", S | {"unit_of_meas": "°C", "dev_cla": "temperature", "sug_dsp_prc": 1}, say("s", "21.456"))
case("sensor named by its class", "sensor", {"stat_t": "s", "dev_cla": "temperature", "unit_of_meas": "°C", "uniq_id": "1", "dev": DEVICE})
case("sensor with a template", "sensor", S | {"val_tpl": "{{ value_json.t | round(1) }}", "unit_of_meas": "°C"}, say("s", {"t": 21.46}), say("s", {"u": 1}), say("s", {"t": "warm"}))
case("sensor that expires", "sensor", S | {"exp_aft": 4}, say("s", "1"), wait(3), say("s", "1"), wait(3), wait(3), say("s", "2"))
case("sensor with options", "sensor", S | {"dev_cla": "enum", "ops": ["a", "b"]}, say("s", "a"), say("s", "c"))
case("sensor with options and no class", "sensor", S | {"ops": ["a", "b"]})
case("sensor with options and a unit", "sensor", S | {"dev_cla": "enum", "ops": ["a"], "unit_of_meas": "W"})
case("sensor without options", "sensor", S | {"dev_cla": "enum", "ops": []})
case("sensor with a wrong unit", "sensor", S | {"dev_cla": "temperature", "unit_of_meas": "kg"})
case("sensor with a class that is none", "sensor", S | {"dev_cla": "mood"})
case("sensor with an empty unit", "sensor", S | {"unit_of_meas": " "}, say("s", "x"))
case("sensor with no unit", "sensor", S | {"unit_of_meas": None, "dev_cla": None}, say("s", "x"))
case("sensor with a class and no unit", "sensor", S | {"dev_cla": "temperature"}, say("s", "21"))
case("sensor with the old micro sign", "sensor", S | {"unit_of_meas": "µV"}, say("s", "5"))
case("sensor with a time", "sensor", S | {"dev_cla": "timestamp"}, say("s", "2026-12-23T10:00:00+01:00"), say("s", "2026-12-23T10:00:00"), say("s", "then"))
case("sensor with a day", "sensor", S | {"dev_cla": "date"}, say("s", "2026-12-23"), say("s", "2026-12-23T23:30:00+00:00"), say("s", "then"))
case("sensor with a reset", "sensor", S | {"stat_cla": "total", "unit_of_meas": "kWh", "lrst_val_tpl": "{{ value_json.r }}", "val_tpl": "{{ value_json.v }}"}, say("s", {"v": 5, "r": "2026-12-01T00:00:00+00:00"}))
case("sensor with a reset and another class", "sensor", S | {"stat_cla": "measurement", "lrst_val_tpl": "{{ value_json.r }}"})
case("sensor with a class of states that is none", "sensor", S | {"stat_cla": "sum"})
case("sensor of an angle", "sensor", S | {"stat_cla": "measurement_angle", "unit_of_meas": "W"})
case("sensor without a topic", "sensor", {"name": "Meter"})
case("sensor with more attributes", "sensor", S | {"json_attr_t": "s", "val_tpl": "{{ value_json.v }}"}, say("s", {"v": 1, "state_class": "x", "w": 2}))

# ---- cover ------------------------------------------------------------------
C = {"name": "Blind", "cmd_t": "c/set"}
EC = "cover.blind"
case("cover with states", "cover", C | {"stat_t": "c", "dev_cla": "blind"}, say("c", "open"), say("c", "closing"), say("c", "stopped"), say("c", "open"), say("c", "stopped"), say("c", "opening"), say("c", "closed"), say("c", "None"), say("c", "x"), say("c", ""), call("cover.open_cover", EC), call("cover.close_cover", EC), call("cover.stop_cover", EC))
case("cover with words", "cover", C | {"stat_t": "c", "pl_open": "up", "pl_cls": "down", "pl_stop": None, "stat_open": "UP", "stat_clsd": "DOWN", "stat_opening": "GOES UP", "stat_closing": "GOES DOWN", "stat_stopped": "HALT", "val_tpl": "{{ value_json.s }}"}, say("c", {"s": "UP"}), say("c", {"s": "GOES DOWN"}), say("c", {"s": "HALT"}), call("cover.open_cover", EC), call("cover.close_cover", EC), call("cover.stop_cover", EC))
P = C | {"pos_t": "p", "set_pos_t": "p/set"}
case("cover with a position", "cover", P, say("p", "0"), say("p", "40"), say("p", "100"), say("p", "150"), say("p", "x"), say("p", ""), call("cover.set_cover_position", EC, position=30), call("cover.set_cover_position", EC, position=0), call("cover.toggle", EC))
case("cover with a position and a state", "cover", P | {"stat_t": "c"}, say("p", "40"), say("c", "opening"), say("p", "100"), say("c", "stopped"), say("p", "0"), say("c", "stopped"))
case("cover with another scale", "cover", P | {"pos_open": 200, "pos_clsd": 0, "set_pos_tpl": "{{ position }}/{{ value }}/{{ position_open }}/{{ position_closed }}"}, say("p", "50"), say("p", "1"), call("cover.set_cover_position", EC, position=33))
case("cover the other way round", "cover", P | {"pos_open": 0, "pos_clsd": 100}, say("p", "0"), say("p", "30"), say("p", "100"), call("cover.set_cover_position", EC, position=30), call("cover.set_cover_position", EC, position=100))
case("cover with a template for the position", "cover", P | {"pos_tpl": "{{ {'position': value_json.p, 'tilt_position': value_json.t} | tojson }}", "tilt_cmd_t": "t/set"}, say("p", {"p": 60, "t": 25}))
case("cover with a tilt", "cover", C | {"stat_t": "c", "tilt_cmd_t": "t/set", "tilt_status_t": "t"}, say("t", "0"), say("t", "50"), say("t", "101"), say("t", "x"), call("cover.open_cover_tilt", EC), call("cover.close_cover_tilt", EC), call("cover.set_cover_tilt_position", EC, tilt_position=70), call("cover.stop_cover_tilt", EC), call("cover.toggle_cover_tilt", EC), say("t", "0"), call("cover.toggle_cover_tilt", EC))
case("cover with a tilt of its own scale", "cover", C | {"stat_t": "c", "tilt_cmd_t": "t/set", "tilt_status_t": "t", "tilt_min": 0, "tilt_max": 200, "tilt_clsd_val": 10, "tilt_opnd_val": 180, "tilt_status_tpl": "{{ value_json.t }}", "tilt_cmd_tpl": "{{ tilt_position }}:{{ value }}"}, say("t", {"t": 90}), call("cover.open_cover_tilt", EC), call("cover.close_cover_tilt", EC), call("cover.set_cover_tilt_position", EC, tilt_position=70))
case("cover with a tilt that is assumed", "cover", C | {"tilt_cmd_t": "t/set"}, call("cover.open_cover_tilt", EC), call("cover.set_cover_tilt_position", EC, tilt_position=70), call("cover.close_cover_tilt", EC))
case("cover without states", "cover", C, call("cover.open_cover", EC), call("cover.toggle", EC), call("cover.toggle", EC))
case("cover toggled", "cover", C | {"stat_t": "c"}, say("c", "open"), call("cover.toggle", EC), say("c", "closing"), call("cover.toggle", EC), say("c", "closed"), call("cover.toggle", EC), say("c", "opening"), call("cover.toggle", EC), say("c", "stopped"), call("cover.toggle", EC))
case("cover toggled at a position", "cover", P | {"stat_t": "c"}, say("c", "closing"), say("p", "40"), say("c", "stopped"), call("cover.toggle", EC), say("p", "100"), call("cover.toggle", EC), say("c", "opening"), say("p", "40"), say("c", "stopped"), call("cover.toggle", EC))
case("cover toggled that cannot stop", "cover", C | {"stat_t": "c", "pl_stop": None}, say("c", "closing"), call("cover.toggle", EC), say("c", "opening"), call("cover.toggle", EC), call("cover.stop_cover", EC), say("c", "stopped"), call("cover.toggle", EC))
case("cover that only opens", "cover", C | {"stat_t": "c", "pl_cls": None}, say("c", "open"), call("cover.close_cover", EC), call("cover.open_cover", EC))
case("cover that says nothing in many ways", "cover", P | {"stat_t": "c", "stat_stopped": "-"}, say("c", ""), say("c", "open"), say("p", {}), say("p", {"tilt_position": 5}), say("p", {"position": "70"}))
case("cover that is assumed", "cover", P | {"opt": True}, call("cover.open_cover", EC), call("cover.set_cover_position", EC, position=20), call("cover.close_cover", EC))
case("cover that is only seen", "cover", {"name": "Blind", "stat_t": "c"}, say("c", "open"))
case("cover with a place to go and no place", "cover", C | {"set_pos_t": "p/set"})
case("cover with a template and no topic", "cover", C | {"pos_tpl": "{{ value }}"})
case("cover with a tilt template and no topic", "cover", C | {"tilt_cmd_tpl": "{{ value }}"})
case("cover with a position as text", "cover", P | {"pos_open": "100"})
case("cover with no scale", "cover", P | {"pos_open": 50, "pos_clsd": 50})

# ---- lock -------------------------------------------------------------------
K = {"name": "Front", "cmd_t": "l/set", "stat_t": "l"}
EK = "lock.front"
case("lock", "lock", K, *[say("l", s) for s in ("LOCKED", "UNLOCKING", "UNLOCKED", "LOCKING", "JAMMED", "OPENING", "OPEN", "None", "x", " ")], call("lock.lock", EK), call("lock.unlock", EK), call("lock.open", EK))
case("lock with a latch", "lock", K | {"pl_open": "LATCH"}, call("lock.open", EK), say("l", "OPEN"))
case("lock with words", "lock", K | {"pl_lock": "1", "pl_unlk": "0", "stat_locked": "shut", "stat_unlocked": "free", "val_tpl": "{{ value_json.l }}", "cmd_tpl": "{{ value }}:{{ code }}"}, say("l", {"l": "shut"}), say("l", {"l": "free"}), call("lock.lock", EK), call("lock.unlock", EK, code="1234"))
case("lock with a code", "lock", K | {"cod_form": "^\\d{4}$"}, call("lock.lock", EK, code="12"), call("lock.unlock", EK, code="1234"), call("lock.unlock", EK))
case("lock with a code that cannot be read", "lock", K | {"cod_form": "("})
case("lock without states", "lock", {"name": "Front", "cmd_t": "l/set"}, call("lock.lock", EK), call("lock.unlock", EK))
case("lock that is assumed", "lock", K | {"opt": True, "pl_open": "LATCH"}, call("lock.lock", EK), call("lock.open", EK))

# ---- climate ----------------------------------------------------------------
H = {"name": "Room", "mode_cmd_t": "m/set", "mode_stat_t": "m", "temp_cmd_t": "t/set", "temp_stat_t": "t", "curr_temp_t": "now", "modes": ["off", "heat"]}
EH = "climate.room"
case("climate", "climate", H, say("m", "heat"), say("t", "21.5"), say("now", "19.26"), say("m", "cool"), say("m", "None"), say("t", "x"), say("t", "None"), say("t", ""), say("m", "off"), call("climate.set_hvac_mode", EH, hvac_mode="heat"), call("climate.set_temperature", EH, temperature=22.5), call("climate.set_temperature", EH, temperature=20, hvac_mode="heat"), call("climate.turn_on", EH), call("climate.turn_off", EH))
case("climate with everything assumed", "climate", {"name": "Room", "mode_cmd_t": "m/set", "temp_cmd_t": "t/set"}, call("climate.set_hvac_mode", EH, hvac_mode="cool"), call("climate.set_temperature", EH, temperature=25), call("climate.turn_off", EH), call("climate.turn_on", EH))
case("climate with a range", "climate", {"name": "Room", "temp_lo_cmd_t": "l/set", "temp_hi_cmd_t": "h/set", "temp_lo_stat_t": "l", "temp_hi_stat_t": "h", "mode_stat_t": "m"}, say("m", "auto"), say("l", "18"), say("h", "24"), call("climate.set_temperature", EH, target_temp_low=19, target_temp_high=25))
case("climate with fan and swing", "climate", H | {"fan_mode_cmd_t": "f/set", "fan_mode_stat_t": "f", "fan_modes": ["low", "high"], "swing_mode_cmd_t": "s/set", "swing_modes": ["on", "off"], "swing_h_mode_cmd_t": "sh/set", "swing_h_mode_stat_t": "sh"}, say("f", "high"), say("f", "storm"), say("sh", "on"), call("climate.set_fan_mode", EH, fan_mode="low"), call("climate.set_swing_mode", EH, swing_mode="on"), call("climate.set_swing_horizontal_mode", EH, swing_horizontal_mode="off"))
case("climate with presets", "climate", H | {"pr_mode_cmd_t": "p/set", "pr_mode_stat_t": "p", "pr_modes": ["eco", "away"], "pr_mode_cmd_tpl": "P-{{ value }}"}, say("p", "eco"), say("p", "party"), say("p", "None"), call("climate.set_preset_mode", EH, preset_mode="away"), say("p", "away"), call("climate.set_preset_mode", EH, preset_mode="none"))
case("climate with presets that are assumed", "climate", H | {"pr_mode_cmd_t": "p/set", "pr_modes": ["eco"]}, call("climate.set_preset_mode", EH, preset_mode="eco"))
case("climate with a preset called none", "climate", H | {"pr_mode_cmd_t": "p/set", "pr_modes": ["none", "eco"]})
case("climate with half of the presets", "climate", H | {"pr_modes": ["eco"]})
case("climate with humidity", "climate", H | {"hum_cmd_t": "hu/set", "hum_stat_t": "hu", "curr_hum_t": "hunow", "min_hum": 40, "max_hum": 70}, say("hu", "55"), say("hunow", "61"), call("climate.set_humidity", EH, humidity=60))
case("climate with humidity and no way to set it", "climate", H | {"hum_stat_t": "hu"})
case("climate with a range of humidity that is none", "climate", H | {"min_hum": 70, "max_hum": 40})
case("climate with an action", "climate", H | {"act_t": "a"}, say("a", "heating"), say("a", "idle"), say("a", "resting"), say("a", "None"))
case("climate with templates", "climate", H | {"val_tpl": "{{ value_json.v }}", "temp_stat_tpl": "{{ value_json.t }}", "mode_cmd_tpl": "{{ value | upper }}", "temp_cmd_tpl": "T{{ value }}"}, say("m", {"v": "heat"}), say("t", {"t": 20}), say("now", {"v": 18}), call("climate.set_hvac_mode", EH, hvac_mode="off"), call("climate.set_temperature", EH, temperature=21))
case("climate with a switch", "climate", H | {"pow_cmd_t": "pw/set", "pl_on": "1", "pl_off": "0"}, call("climate.turn_on", EH), call("climate.turn_off", EH))
case("climate with limits", "climate", H | {"min_temp": 5, "max_temp": 30, "temp_step": 0.5, "precision": 0.5, "init": 18}, say("m", "heat"), say("t", "21.3"), say("now", "21.3"), call("climate.set_temperature", EH, temperature=35))
case("climate with a precision that is none", "climate", H | {"precision": 0.3})
case("climate toggled", "climate", H, say("m", "off"), call("climate.toggle", EH), say("m", "heat"), call("climate.toggle", EH), say("m", "None"), call("climate.toggle", EH))
case("climate with two modes", "climate", H | {"modes": ["off", "dry"]}, say("m", "dry"), say("m", "heat"), call("climate.turn_on", EH))
case("climate with all modes", "climate", {"name": "Room", "mode_cmd_t": "m/set", "mode_stat_t": "m"}, call("climate.turn_on", EH))
case("climate with modes in another order", "climate", H | {"modes": ["dry", "cool", "heat", "off"]}, call("climate.turn_on", EH))
case("climate with two modes and no off", "climate", H | {"modes": ["dry", "cool"]}, call("climate.turn_on", EH))
case("climate with one mode", "climate", H | {"modes": ["dry"]}, call("climate.turn_on", EH), call("climate.turn_off", EH))
case("climate with a mode nobody knows", "climate", H | {"modes": ["off", "heat", "boost"]}, say("m", "boost"), say("m", "heat"), call("climate.set_hvac_mode", EH, hvac_mode="boost"))
case("climate with a fan that is assumed", "climate", H | {"fan_mode_cmd_t": "f/set"}, call("climate.set_fan_mode", EH, fan_mode="high"))
for at, (least, most) in enumerate([(50, 50), (0, 50), (-1, 50), (30, 100), (30, 101), (30, 31)]):
    case(f"climate with limits for the humidity, {at}", "climate", H | {"hum_cmd_t": "hu/set", "min_hum": least, "max_hum": most})
case("climate with ends that meet", "climate", {"name": "Room", "temp_lo_cmd_t": "l/set", "temp_hi_cmd_t": "h/set", "mode_stat_t": "m"}, call("climate.set_temperature", EH, target_temp_low=20, target_temp_high=20), call("climate.set_temperature", EH, target_temp_low=25, target_temp_high=20))
case("climate with a low end only", "climate", {"name": "Room", "temp_lo_cmd_t": "l/set", "mode_stat_t": "m"})
case("climate with a high end only", "climate", {"name": "Room", "temp_hi_stat_t": "h", "mode_stat_t": "m"}, say("h", "24"))
case("climate in Fahrenheit", "climate", H | {"temp_unit": "F"}, say("m", "heat"), say("t", "68"), say("now", "70"), call("climate.set_temperature", EH, temperature=20))
case("climate in another unit", "climate", H | {"temp_unit": "K"})

# ---- button, number, select, event ------------------------------------------
case("button", "button", {"name": "Restart", "cmd_t": "b/set", "dev_cla": "restart"}, call("button.press", "button.restart"))
case("button with a word", "button", {"name": "Restart", "cmd_t": "b/set", "pl_prs": "GO", "cmd_tpl": "{\"do\": \"{{ value }}\"}", "ret": True, "qos": 1}, call("button.press", "button.restart"))
case("button with a class that is none", "button", {"name": "Restart", "cmd_t": "b/set", "dev_cla": "boom"})
N = {"name": "Level", "cmd_t": "n/set", "stat_t": "n"}
EN = "number.level"
case("number", "number", N, say("n", "5"), say("n", "5.5"), say("n", "101"), say("n", "None"), say("n", "x"), say("n", ""), call("number.set_value", EN, value=7), call("number.set_value", EN, value=7.5), call("number.set_value", EN, value=500))
case("number with limits", "number", N | {"min": -5, "max": 5, "step": 0.1, "mode": "slider", "unit_of_meas": "°C", "dev_cla": "temperature", "pl_rst": "off", "cmd_tpl": "{\"v\": {{ value }}}"}, say("n", "-2"), say("n", "off"), say("n", "1.25"), call("number.set_value", EN, value=1.2))
case("number with limits that meet", "number", N | {"min": 5, "max": 5}, say("n", "5"))
case("number with limits the wrong way", "number", N | {"min": 5, "max": 1})
case("number with the smallest step", "number", N | {"step": 0.001})
case("number with a step that is none", "number", N | {"step": 0.0001})
case("number with a mode that is none", "number", N | {"mode": "wheel"})
case("number without a state", "number", {"name": "Level", "cmd_t": "n/set"}, call("number.set_value", EN, value=3), call("number.set_value", EN, value=3.25))
case("number with a class that is none", "number", N | {"dev_cla": "mood"})
O = {"name": "Program", "cmd_t": "o/set", "stat_t": "o", "ops": ["wash", "rinse", "spin"]}
EO = "select.program"
case("select", "select", O, say("o", "wash"), say("o", "dry"), say("o", "none"), say("o", ""), call("select.select_option", EO, option="spin"), call("select.select_option", EO, option="dry"), say("o", "spin"), call("select.select_next", EO), call("select.select_previous", EO), call("select.select_first", EO), call("select.select_last", EO), call("select.select_next", EO, cycle=False))
case("select in a circle", "select", O, say("o", "spin"), call("select.select_next", EO), say("o", "wash"), call("select.select_previous", EO), call("select.select_previous", EO, cycle=False), call("select.select_next", EO))
case("select without a state", "select", {"name": "Program", "cmd_t": "o/set", "ops": ["a", "b"], "cmd_tpl": "<{{ value }}>"}, call("select.select_option", EO, option="b"))
case("select without options", "select", {"name": "Program", "cmd_t": "o/set"})
V = {"name": "Bell", "stat_t": "e", "evt_typ": ["press", "hold"], "dev_cla": "doorbell"}
case("event", "event", V, say("e", {"event_type": "press"}), wait(5), say("e", {"event_type": "hold", "seconds": 3}), say("e", {"event_type": "twist"}), say("e", {"type": "press"}), say("e", "press"), say("e", {"event_type": "press"}, True), wait(5), say("e", "{}"))
case("event with a template", "event", V | {"val_tpl": "{ \"event_type\": \"{{ value_json.button }}\" }"}, say("e", {"button": "hold"}))
case("event without types", "event", {"name": "Bell", "stat_t": "e"})
case("event with a class that is none", "event", V | {"dev_cla": "gong"})

# ---- scene, lawn mower ---------------------------------------------------------
G = {"name": "Evening", "cmd_t": "g/set", "pl_on": "recall"}
EG = "scene.evening"
case("scene", "scene", G, call("scene.turn_on", EG))
case("scene of a bridge", "scene", {"cmd_t": "g/set", "pl_on": "{\"scene_recall\": 1}", "name": "Evening", "uniq_id": "1", "def_ent_id": "scene.hall_evening", "dev": DEVICE, "ret": True, "qos": 1, "avty_t": "there"}, say("there", "online"), call("scene.turn_on", "scene.hall_evening", transition=2), say("there", "offline"))
case("scene with a template", "scene", G | {"cmd_tpl": "<{{ value }}>"}, call("scene.turn_on", EG))
case("scene without a word", "scene", {"name": "Evening", "cmd_t": "g/set"}, call("scene.turn_on", EG))
case("scene without a topic", "scene", {"name": "Evening", "pl_on": "recall"})
W = {"name": "Mower", "activity_state_topic": "w", "dock_command_topic": "w/dock", "pause_command_topic": "w/pause", "start_mowing_command_topic": "w/start", "stop_command_topic": "w/stop"}
EW = "lawn_mower.mower"
MOWS = [call(f"lawn_mower.{service}", EW) for service in ["start_mowing", "pause", "stop", "dock"]]
case("lawn mower", "lawn_mower", W, *[say("w", word) for word in ["mowing", "paused", "", "returning", "docked", "error", "idle", "None", "NONE", "Mowing", "asleep"]], *MOWS)
case("lawn mower with templates", "lawn_mower", W | {"activity_value_template": "{{ value_json.a }}", "dock_command_template": "{\"do\": \"{{ value }}\"}", "pause_command_template": "p {{ value }}", "start_mowing_command_template": "s {{ value }}", "stop_command_template": "x {{ value }}"}, say("w", {"a": "mowing"}), say("w", {"b": "paused"}), *MOWS)
case("lawn mower that only goes home", "lawn_mower", {"name": "Mower", "activity_state_topic": "w", "dock_command_topic": "w/dock"}, say("w", "mowing"), *MOWS)
case("lawn mower without a state", "lawn_mower", {name: field for name, field in W.items() if name != "activity_state_topic"}, *MOWS)
case("lawn mower that nobody waits for", "lawn_mower", W | {"opt": True}, say("w", "docked"), *MOWS)
case("lawn mower with nothing", "lawn_mower", {"name": "Mower"})
case("lawn mower with a wildcard for a command", "lawn_mower", W | {"stop_command_topic": "w/+"})

# ---- date, time, date and time ---------------------------------------------------
def when(kind, field, words, given, more):
    says = {"name": "Alarm", "cmd_t": "z/set", "stat_t": "z"}
    entity = f"{kind}.alarm"
    sets = [call(f"{kind}.set_value", entity, **{field: one}) for one in given]
    case(kind, kind, says | more, *[say("z", word) for word in words], *sets)
    case(f"{kind} with templates", kind, says | more | {"val_tpl": "{{ value_json.v }}", "cmd_tpl": "<{{ value }}>", "ret": True}, say("z", {"v": words[0]}), say("z", {"w": words[0]}), *sets)
    case(f"{kind} without a state", kind, {"name": "Alarm", "cmd_t": "z/set"}, *sets)
    case(f"{kind} that nobody waits for", kind, says | more | {"opt": True}, say("z", words[0]), *sets)
    case(f"{kind} that cannot be set", kind, {"name": "Alarm", "stat_t": "z"})


DAYS = ["2026-12-24", "2027-1-2", "", "2028-02-29T23:59:59+05:00", "then", "2027-02-29", "None"]
when("date", "date", DAYS, ["2026-12-31", "tomorrow"], {})
when("time", "time", ["07:30", "7:05:09", "", "23:59:59.25", "2026-12-24T06:15:00Z", "06:20+02:00", "2026-12-24", "25:00", "then", "None"], ["18:45", "18:45:30", "soon"], {})
MOMENTS = ["2026-12-24T07:30:15+01:00", "2026-12-24 07:30Z", "", "2026-12-24T07:30:15", "2026-12-24", "then", "2026-06-24T07:30:15.25-0330", "None"]
GIVEN = ["2026-12-31 18:45:00", "2026-07-31T18:45:30", "soon"]
when("datetime", "datetime", MOMENTS, GIVEN, {})
ALARM = {"name": "Alarm", "cmd_t": "z/set", "stat_t": "z", "timezone": "Europe/Istanbul"}
case("datetime with a zone", "datetime", ALARM, *[say("z", word) for word in MOMENTS])
case("datetime in a zone that turns its clocks", "datetime", ALARM | {"timezone": "Europe/Berlin"}, *[say("z", word) for word in ["2026-01-24T07:30:15", "2026-07-24T07:30:15", "2026-10-25T02:30:00", "2026-03-29T02:30:00"]])
case("datetime with a zone that is none", "datetime", ALARM | {"timezone": "Moon/Sea"}, *[say("z", word) for word in MOMENTS[:4]])

# ---- every kind without a name, and announced once more -----------------------
KINDS = {
    "switch": ({"cmd_t": "c", "stat_t": "state"}, "ON"),
    "light": ({"cmd_t": "c", "stat_t": "state", "bri_stat_t": "state2", "bri_cmd_t": "b"}, "ON"),
    "binary_sensor": ({"stat_t": "state"}, "ON"),
    "sensor": ({"stat_t": "state"}, "7"),
    "cover": ({"cmd_t": "c", "stat_t": "state", "pos_t": "state2", "set_pos_t": "p"}, "open"),
    "lock": ({"cmd_t": "c", "stat_t": "state"}, "UNLOCKED"),
    "climate": ({"mode_stat_t": "state", "mode_cmd_t": "c", "curr_temp_t": "state2"}, "heat"),
    "button": ({"cmd_t": "c"}, ""),
    "number": ({"cmd_t": "c", "stat_t": "state"}, "7"),
    "select": ({"cmd_t": "c", "stat_t": "state", "options": ["a", "b"]}, "a"),
    "event": ({"stat_t": "state", "event_types": ["a"]}, {"event_type": "a"}),
    "fan": ({"cmd_t": "c", "stat_t": "state", "pct_cmd_t": "p", "pct_stat_t": "state2"}, "ON"),
    "valve": ({"cmd_t": "c", "stat_t": "state"}, "open"),
    "siren": ({"cmd_t": "c", "stat_t": "state"}, "ON"),
    "text": ({"cmd_t": "c", "stat_t": "state"}, "a"),
    "update": ({"stat_t": "state", "l_ver_t": "state2"}, "39"),
    "vacuum": ({"cmd_t": "c", "stat_t": "state"}, {"state": "cleaning"}),
    "humidifier": ({"cmd_t": "c", "stat_t": "state", "hum_cmd_t": "h", "hum_stat_t": "state2"}, "ON"),
    "water_heater": ({"mode_stat_t": "state", "temp_cmd_t": "t", "temp_stat_t": "state2"}, "eco"),
    "alarm_control_panel": ({"cmd_t": "c", "stat_t": "state"}, "armed_away"),
    "scene": ({"cmd_t": "c", "pl_on": "on"}, ""),
    "date": ({"cmd_t": "c", "stat_t": "state"}, "2026-12-24"),
    "time": ({"cmd_t": "c", "stat_t": "state"}, "07:30"),
    "datetime": ({"cmd_t": "c", "stat_t": "state"}, "2026-12-24T07:30:00Z"),
    "lawn_mower": ({"activity_state_topic": "state", "dock_command_topic": "c"}, "mowing"),
}
for kind, (config, word) in KINDS.items():
    config = config | {"uniq_id": "k", "avty_t": "there", "json_attr_t": "more"}
    topic = f"homeassistant/{kind}/thing/config"
    case(f"again, {kind}", kind, config, say("there", "online"), say("state", word), say("state2", "40"), say("more", {"a": 1}), say(topic, config | {"ic": "mdi:star"}), say(topic, config | {"avty_t": "other"}), say("other", "online"))
for name, config, words in [("json", {"schema": "json", "sup_clrm": ["color_temp", "rgb"], "fx": True, "fx_list": ["a"]}, [{"state": "ON", "color_mode": "rgb", "color": {"r": 1, "g": 2, "b": 3}, "effect": "a", "brightness": 9}]), ("template", {"schema": "template", "cmd_on_tpl": "on", "cmd_off_tpl": "off", "stat_tpl": "{{ value }}", "bri_tpl": "7"}, ["on"])]:
    config = config | {"name": "Lamp", "uniq_id": "k", "cmd_t": "set", "stat_t": "state"}
    case(f"again, {name}", "light", config, *[say("state", word) for word in words], say("homeassistant/light/thing/config", config | {"ic": "mdi:star"}), call("light.turn_off", E), say("homeassistant/light/thing/config", config | {"schema": "basic"}))
BOTH = {"cmd_t": "a", "name": "Plug", "uniq_id": "k", "avty_mode": "all", "avty": [{"t": "one"}, {"t": "two"}]}
case("again, there on two topics", "switch", BOTH, say("one", "online"), say("two", "online"), say("homeassistant/switch/thing/config", BOTH | {"ic": "mdi:star"}), say("two", "offline"), say("homeassistant/switch/thing/config", BOTH | {"ic": "mdi:sun"}), say("two", "online"))
case("again, there on one topic more", "switch", BOTH, say("one", "online"), say("two", "online"), say("homeassistant/switch/thing/config", BOTH | {"avty": [{"t": "one"}, {"t": "two"}, {"t": "three"}]}), say("three", "online"))
case("json that flashes when it goes off", "light", {"schema": "json", "name": "Lamp", "cmd_t": "set"}, call("light.turn_off", E, flash="short"), call("light.turn_off", E, flash="long", transition=2), call("light.turn_on", E, brightness=0, flash="short"))
case("json that cannot flash", "light", {"schema": "json", "name": "Lamp", "cmd_t": "set", "flash": False}, call("light.turn_off", E, flash="short"))
case("light in a schema nobody knows", "light", {"schema": "other", "name": "Lamp", "cmd_t": "set", "cmd_on_tpl": "on", "cmd_off_tpl": "off"})
for word in ["0", "false", "no", "off", "disable", "1", "true", "yes", "on", "enable", "No", 0, 1, 2, 0.5]:
    case(f"retained, {word}", "switch", {"cmd_t": "a", "name": "Plug", "ret": word}, call("switch.turn_on", "switch.plug"))
case("retained, maybe", "switch", {"cmd_t": "a", "name": "Plug", "ret": "maybe"})

# ---- fan ---------------------------------------------------------------------
EF = "fan.air"
F = {"name": "Air", "stat_t": "f", "cmd_t": "f/set"}
SPEED = {"pct_cmd_t": "p/set", "pct_stat_t": "p"}
PRESET = {"pr_mode_cmd_t": "m/set", "pr_mode_stat_t": "m", "pr_modes": ["auto", "sleep"]}
TURN = {"osc_cmd_t": "o/set", "osc_stat_t": "o", "dir_cmd_t": "d/set", "dir_stat_t": "d"}
case("fan", "fan", F, say("f", "ON"), say("f", "OFF"), say("f", "None"), say("f", ""), say("f", "x"), call("fan.turn_on", EF), call("fan.turn_off", EF), call("fan.toggle", EF), call("fan.set_percentage", EF, percentage=20))
case("fan with a speed", "fan", F | SPEED, say("f", "ON"), say("p", "40"), say("p", "0"), say("p", "None"), say("p", "101"), say("p", "x"), say("p", ""), say("p", "33.3"), call("fan.set_percentage", EF, percentage=55), call("fan.set_percentage", EF, percentage=0), call("fan.turn_on", EF, percentage=70), say("p", "50"), call("fan.increase_speed", EF), call("fan.decrease_speed", EF, percentage_step=20))
case("fan with three speeds", "fan", F | SPEED | {"spd_rng_min": 1, "spd_rng_max": 3}, say("f", "ON"), say("p", "1"), say("p", "2"), say("p", "3"), say("p", "0"), say("p", "4"), call("fan.set_percentage", EF, percentage=30), call("fan.set_percentage", EF, percentage=67), call("fan.set_percentage", EF, percentage=100), say("p", "1"), call("fan.increase_speed", EF))
case("fan with many speeds", "fan", F | SPEED | {"spd_rng_min": 4, "spd_rng_max": 1023}, say("p", "4"), say("p", "500"), say("p", "1023"), say("p", "3"), say("p", "1"), call("fan.set_percentage", EF, percentage=1), call("fan.set_percentage", EF, percentage=50))
case("fan with speeds the wrong way", "fan", F | SPEED | {"spd_rng_min": 5, "spd_rng_max": 5})
case("fan with a speed of nothing", "fan", F | SPEED | {"spd_rng_min": 0})
case("fan with modes", "fan", F | PRESET, say("m", "auto"), say("m", "storm"), say("m", ""), say("m", "None"), call("fan.set_preset_mode", EF, preset_mode="sleep"), call("fan.set_preset_mode", EF, preset_mode="storm"), call("fan.turn_on", EF, preset_mode="auto"))
case("fan with a mode that means none", "fan", F | PRESET | {"pl_rst_pr_mode": "auto"})
case("fan with half of the modes", "fan", F | {"pr_modes": ["auto"]})
case("fan that turns", "fan", F | TURN, say("o", "oscillate_on"), say("o", "oscillate_off"), say("o", "x"), say("d", "forward"), say("d", "sideways"), say("d", ""), call("fan.oscillate", EF, oscillating=True), call("fan.oscillate", EF, oscillating=False), call("fan.set_direction", EF, direction="reverse"))
case("fan with everything and templates", "fan", F | SPEED | PRESET | TURN | {"stat_val_tpl": "{{ value_json.s }}", "pct_val_tpl": "{{ value_json.p }}", "pr_mode_val_tpl": "{{ value_json.m }}", "osc_val_tpl": "{{ value_json.o }}", "dir_val_tpl": "{{ value_json.d }}", "cmd_tpl": "s-{{ value }}", "pct_cmd_tpl": "p-{{ value }}", "pr_mode_cmd_tpl": "m-{{ value }}", "osc_cmd_tpl": "o-{{ value }}", "dir_cmd_tpl": "d-{{ value }}"}, say("f", {"s": "ON"}), say("p", {"p": 20}), say("m", {"m": "auto"}), say("o", {"o": "oscillate_on"}), say("d", {"d": "reverse"}), call("fan.turn_on", EF, percentage=30, preset_mode="sleep"), call("fan.oscillate", EF, oscillating=True), call("fan.set_direction", EF, direction="forward"))
case("fan without states", "fan", {"name": "Air", "cmd_t": "f/set", "pct_cmd_t": "p/set", "pr_mode_cmd_t": "m/set", "pr_modes": ["auto"], "osc_cmd_t": "o/set", "dir_cmd_t": "d/set"}, call("fan.turn_on", EF, percentage=40), call("fan.set_preset_mode", EF, preset_mode="auto"), call("fan.oscillate", EF, oscillating=True), call("fan.set_direction", EF, direction="reverse"), call("fan.turn_off", EF), call("fan.toggle", EF))
case("fan with nothing to tell", "fan", {"name": "Air", "stat_t": "f"})

# ---- valve -------------------------------------------------------------------
EV = "valve.water"
V = {"name": "Water", "stat_t": "v", "cmd_t": "v/set"}
case("valve", "valve", V | {"pl_stop": "STOP", "dev_cla": "water"}, say("v", "open"), say("v", "closing"), say("v", "closed"), say("v", "opening"), say("v", "None"), say("v", ""), say("v", "x"), say("v", {"state": "open"}), say("v", {"position": 5}), call("valve.open_valve", EV), call("valve.close_valve", EV), call("valve.stop_valve", EV), say("v", "open"), call("valve.toggle", EV))
case("valve with words", "valve", V | {"pl_open": "1", "pl_cls": "0", "stat_open": "OPEN", "stat_clsd": "CLOSED", "stat_opening": "UP", "stat_closing": "DOWN", "val_tpl": "{{ value_json.s }}", "cmd_tpl": "<{{ value }}>"}, say("v", {"s": "OPEN"}), say("v", {"s": "UP"}), say("v", {"s": "DOWN"}), say("v", {"s": "CLOSED"}), say("v", {"x": 1}), call("valve.open_valve", EV), call("valve.close_valve", EV))
case("valve with a position", "valve", V | {"reports_position": True}, say("v", "40"), say("v", "100"), say("v", "0"), say("v", "150"), say("v", "x"), say("v", "opening"), say("v", "30"), say("v", {"position": 60, "state": "closing"}), say("v", {"position": 0}), say("v", {"state": "opening"}), say("v", "None"), call("valve.set_valve_position", EV, position=30), call("valve.open_valve", EV), call("valve.close_valve", EV))
case("valve with a scale", "valve", V | {"reports_position": True, "pos_open": 80, "pos_clsd": 20, "cmd_tpl": "{{ value }}/{{ position }}/{{ position_open }}/{{ position_closed }}"}, say("v", "50"), say("v", "20"), say("v", "80"), call("valve.set_valve_position", EV, position=25), call("valve.set_valve_position", EV, position=100))
case("valve with a position and words", "valve", V | {"reports_position": True, "pl_open": "OPEN"})
case("valve that only opens", "valve", V | {"pl_cls": None}, say("v", "open"), call("valve.close_valve", EV), call("valve.open_valve", EV))
case("valve without states", "valve", {"name": "Water", "cmd_t": "v/set"}, call("valve.open_valve", EV), call("valve.close_valve", EV))
case("valve with a position and no states", "valve", {"name": "Water", "cmd_t": "v/set", "reports_position": True}, call("valve.set_valve_position", EV, position=30), call("valve.set_valve_position", EV, position=0))
case("valve that is only seen", "valve", {"name": "Water", "stat_t": "v"}, say("v", "open"), say("v", "closed"))
case("valve with a class that is none", "valve", V | {"dev_cla": "wine"})

# ---- siren -------------------------------------------------------------------
ES = "siren.hall"
N2 = {"name": "Hall", "stat_t": "s", "cmd_t": "s/set"}
TONES = {"av_tones": ["bell", "horn"]}
case("siren", "siren", N2, say("s", "ON"), say("s", "OFF"), say("s", "None"), say("s", ""), say("s", "{}"), say("s", "x"), say("s", {"state": "ON", "duration": 10}), say("s", {"state": "OFF", "volume_level": 0.5}), say("s", {"tone": "bell"}), say("s", {"volume_level": 7}), call("siren.turn_on", ES), call("siren.turn_on", ES, duration=5, volume_level=0.25), call("siren.turn_off", ES), call("siren.toggle", ES))
case("siren with tones", "siren", N2 | TONES, say("s", {"state": "ON", "tone": "horn"}), say("s", {"tone": "drum"}), call("siren.turn_on", ES, tone="bell"), call("siren.turn_on", ES, tone="drum"))
case("siren that can only sound", "siren", N2 | {"sup_dur": False, "sup_vol": False, "stat_on": "1", "stat_off": "0"}, say("s", "1"), say("s", "0"), say("s", "ON"), call("siren.turn_on", ES), call("siren.turn_on", ES, duration=5))
case("siren with templates", "siren", N2 | TONES | {"cmd_tpl": "{{ state }}{% if tone is defined %}-{{ tone }}{% endif %}{% if duration is defined %}-{{ duration }}{% endif %}{% if volume_level is defined %}-{{ volume_level }}{% endif %}", "stat_val_tpl": "{{ value_json.x }}"}, say("s", {"x": "ON"}), call("siren.turn_on", ES, tone="horn", duration=3, volume_level=1), call("siren.turn_off", ES))
case("siren with a template to be silent", "siren", N2 | {"cmd_tpl": "{{ value }}!", "cmd_off_tpl": "{{ value }}?"}, call("siren.turn_on", ES), call("siren.turn_off", ES))
case("siren without states", "siren", {"name": "Hall", "cmd_t": "s/set"} | TONES, call("siren.turn_on", ES, tone="bell", duration=5), call("siren.turn_off", ES), call("siren.toggle", ES))

# ---- text --------------------------------------------------------------------
ET = "text.note"
X = {"name": "Note", "stat_t": "x", "cmd_t": "x/set"}
case("text", "text", X, say("x", "hello"), say("x", ""), say("x", "None"), say("x", "y" * 255), say("x", "y" * 256), call("text.set_value", ET, value="good day"), call("text.set_value", ET, value=""))
case("text with limits", "text", X | {"min": 2, "max": 5, "ptrn": "[a-z]+", "mode": "password", "val_tpl": "{{ value_json.v }}", "cmd_tpl": "<{{ value }}>"}, say("x", {"v": "abc"}), call("text.set_value", ET, value="abcd"), call("text.set_value", ET, value="a"), call("text.set_value", ET, value="abcdef"), call("text.set_value", ET, value="12"), say("x", {"v": "a"}), say("x", {"v": "abcdefg"}))
case("text without a state", "text", {"name": "Note", "cmd_t": "x/set"}, call("text.set_value", ET, value="a"))
case("text with limits the wrong way", "text", X | {"min": 5, "max": 2})
case("text that is too long", "text", X | {"max": 256})
case("text with a pattern that is none", "text", X | {"ptrn": "["})
case("text with a mode that is none", "text", X | {"mode": "secret"})

# ---- update ------------------------------------------------------------------
EU = "update.lamp"
U = {"name": "Lamp", "stat_t": "u", "l_ver_t": "l", "cmd_t": "u/set", "pl_inst": "GO"}
case("update", "update", U, say("u", "1.0.0"), say("l", "1.0.0"), say("l", "1.1.0"), say("u", "1.1.0"), say("l", "1.0.9"), say("l", ""), say("u", ""), say("u", "{}"), say("l", "2024.2"), call("update.install", EU))
case("update in one message", "update", {"name": "Lamp", "stat_t": "u", "dev_cla": "firmware", "tit": "Lamp firmware", "rel_s": "New colors", "rel_u": "https://example.com/new"}, say("u", {"installed_version": "1.0", "latest_version": "1.10"}), say("u", {"installed_version": "1.9", "latest_version": "1.10", "title": "Other", "release_summary": "s" * 300, "release_url": "https://example.com/a"}), say("u", {"in_progress": True}), say("u", {"update_percentage": 40}), say("u", {"update_percentage": None}), say("u", {"update_percentage": 140}), say("u", {"other": 1}), say("u", {"release_url": "no"}), say("u", {"entity_picture": "https://example.com/p.png"}), say("u", {"installed_version": "1.10"}), say("u", "5"), say("u", "[1]"))
case("update with templates", "update", U | {"val_tpl": "{{ {'installed_version': value_json.i, 'latest_version': value_json.l} | to_json }}", "l_ver_tpl": "{{ value_json.n }}"}, say("u", {"i": "1", "l": "2"}), say("l", {"n": "3"}), say("u", {"x": 1}))
case("update that compares", "update", U, *[step for pair in [("v1.2", "v1.10"), ("1.2.3", "1.2.3b1"), ("2024.1.0", "2024.1.0.dev1"), ("abc", "abd"), ("1.0", "1.0.0"), ("20231204", "20240101"), ("1.2.3-beta.2", "1.2.3"), ("10", "9"), ("a1b2c3d", "1.0.0")] for step in (say("u", pair[0]), say("l", pair[1]))])
case("update with more digits", "update", U | {"dsp_prc": 2, "ent_pic": "https://example.com/p.png"}, say("u", "1"))
case("update that cannot be started", "update", {"name": "Lamp", "stat_t": "u"}, say("u", {"installed_version": "1", "latest_version": "2"}), call("update.install", EU))
case("update without a word to start it", "update", {"name": "Lamp", "stat_t": "u", "cmd_t": "u/set"}, say("u", {"installed_version": "1", "latest_version": "2"}))

# ---- vacuum ------------------------------------------------------------------
EB = "vacuum.robot"
B = {"name": "Robot", "stat_t": "r", "cmd_t": "r/set"}
ALL = {"sup_feat": ["start", "pause", "stop", "return_home", "fan_speed", "status", "send_command", "locate", "clean_spot"], "set_fan_spd_t": "r/speed", "fanspd_lst": ["low", "high"], "send_cmd_t": "r/send"}
case("vacuum", "vacuum", B, *[say("r", {"state": word}) for word in ["cleaning", "docked", "paused", "returning", "idle", "error", "dancing", None]], say("r", "x"), say("r", ""), say("r", {"battery_level": 60, "state": "docked"}), call("vacuum.start", EB), call("vacuum.stop", EB), call("vacuum.return_to_base", EB), call("vacuum.clean_spot", EB), call("vacuum.pause", EB), call("vacuum.locate", EB))
case("vacuum that can do everything", "vacuum", B | ALL, say("r", {"state": "cleaning", "fan_speed": "low"}), say("r", {"state": "docked"}), say("r", {"fan_speed": "storm"}), call("vacuum.pause", EB), call("vacuum.locate", EB), call("vacuum.set_fan_speed", EB, fan_speed="high"), call("vacuum.set_fan_speed", EB, fan_speed="storm"))
case("vacuum with words", "vacuum", B | {"pl_strt": "GO", "pl_stop": "HALT", "pl_ret": "HOME", "pl_cln_sp": "HERE"}, call("vacuum.start", EB), call("vacuum.stop", EB), call("vacuum.return_to_base", EB), call("vacuum.clean_spot", EB))
case("vacuum with a function that is none", "vacuum", B | {"sup_feat": ["fly"]})
case("vacuum that only says how it is", "vacuum", {"name": "Robot", "stat_t": "r", "sup_feat": []}, say("r", {"state": "cleaning"}))
case("vacuum that is told nothing", "vacuum", {"name": "Robot", "stat_t": "r"}, call("vacuum.start", EB))

# ---- humidifier --------------------------------------------------------------
EH2 = "humidifier.room"
G = {"name": "Room", "stat_t": "h", "cmd_t": "h/set", "hum_cmd_t": "t/set", "hum_stat_t": "t"}
MODES = {"modes": ["eco", "boost"], "mode_cmd_t": "m/set", "mode_stat_t": "m"}
case("humidifier", "humidifier", G | {"curr_hum_t": "now", "act_t": "a"}, say("h", "ON"), say("t", "45"), say("t", "45.6"), say("t", "101"), say("t", "x"), say("t", ""), say("now", "39.5"), say("now", "140"), say("a", "humidifying"), say("a", "idle"), say("a", "dancing"), say("a", "None"), say("h", "OFF"), say("t", "None"), say("now", "None"), say("h", "None"), call("humidifier.turn_on", EH2), call("humidifier.turn_off", EH2), call("humidifier.toggle", EH2), call("humidifier.set_humidity", EH2, humidity=50), call("humidifier.set_humidity", EH2, humidity=101))
case("humidifier with modes", "humidifier", G | MODES | {"dev_cla": "dehumidifier"}, say("m", "eco"), say("m", "party"), say("m", ""), say("m", "None"), call("humidifier.set_mode", EH2, mode="boost"), call("humidifier.set_mode", EH2, mode="party"))
case("humidifier with limits", "humidifier", G | {"min_hum": 30, "max_hum": 80}, say("t", "20"), say("t", "30"), call("humidifier.set_humidity", EH2, humidity=20), call("humidifier.set_humidity", EH2, humidity=80))
case("humidifier with limits the wrong way", "humidifier", G | {"min_hum": 80, "max_hum": 80})
case("humidifier above everything", "humidifier", G | {"max_hum": 101})
case("humidifier without a humidity", "humidifier", {"name": "Room", "cmd_t": "h/set"})
case("humidifier with half of the modes", "humidifier", G | {"modes": ["eco"]})
case("humidifier with a mode that means none", "humidifier", G | MODES | {"pl_rst_mode": "eco"})
case("humidifier with a class that is none", "humidifier", G | {"dev_cla": "sauna"})
case("humidifier without states", "humidifier", {"name": "Room", "cmd_t": "h/set", "hum_cmd_t": "t/set", "modes": ["eco"], "mode_cmd_t": "m/set"}, call("humidifier.turn_on", EH2), call("humidifier.set_humidity", EH2, humidity=50), call("humidifier.set_mode", EH2, mode="eco"), call("humidifier.turn_off", EH2))
case("humidifier with templates", "humidifier", G | MODES | {"stat_val_tpl": "{{ value_json.s }}", "hum_state_tpl": "{{ value_json.h }}", "mode_stat_tpl": "{{ value_json.m }}", "cmd_tpl": "s{{ value }}", "hum_cmd_tpl": "h{{ value }}", "mode_cmd_tpl": "m{{ value }}"}, say("h", {"s": "ON"}), say("t", {"h": 50}), say("m", {"m": "eco"}), call("humidifier.turn_off", EH2), call("humidifier.set_humidity", EH2, humidity=61), call("humidifier.set_mode", EH2, mode="boost"))

# ---- water heater ------------------------------------------------------------
EW = "water_heater.tank"
W = {"name": "Tank", "mode_cmd_t": "m/set", "mode_stat_t": "m", "temp_cmd_t": "t/set", "temp_stat_t": "t", "curr_temp_t": "now"}
case("water heater", "water_heater", W, say("m", "eco"), say("m", "party"), say("m", ""), say("m", "None"), say("t", "55"), say("t", "x"), say("t", "None"), say("now", "48.37"), call("water_heater.set_operation_mode", EW, operation_mode="gas"), call("water_heater.set_operation_mode", EW, operation_mode="party"), call("water_heater.set_temperature", EW, temperature=50), call("water_heater.set_temperature", EW, temperature=50, operation_mode="eco"), call("water_heater.set_temperature", EW, temperature=90), call("water_heater.turn_on", EW))
case("water heater with a switch", "water_heater", W | {"pow_cmd_t": "pw/set", "pl_on": "1", "pl_off": "0"}, call("water_heater.turn_on", EW), call("water_heater.turn_off", EW))
case("water heater without states", "water_heater", {"name": "Tank", "mode_cmd_t": "m/set", "temp_cmd_t": "t/set"}, call("water_heater.set_operation_mode", EW, operation_mode="eco"), call("water_heater.set_temperature", EW, temperature=55))
case("water heater with limits", "water_heater", W | {"min_temp": 30, "max_temp": 70, "precision": 0.5, "modes": ["off", "eco"], "init": 40, "opt": True}, say("t", "51.3"), call("water_heater.set_temperature", EW, temperature=60), call("water_heater.set_temperature", EW, temperature=20), call("water_heater.set_operation_mode", EW, operation_mode="eco"))
case("water heater in Fahrenheit", "water_heater", W | {"temp_unit": "F"}, say("t", "122"), say("now", "100"), call("water_heater.set_temperature", EW, temperature=55))
case("water heater with templates", "water_heater", W | {"val_tpl": "{{ value_json.v }}", "temp_stat_tpl": "{{ value_json.t }}", "mode_cmd_tpl": "m{{ value }}", "temp_cmd_tpl": "t{{ value }}"}, say("m", {"v": "eco"}), say("t", {"t": 50}), say("now", {"v": 44}), call("water_heater.set_operation_mode", EW, operation_mode="off"), call("water_heater.set_temperature", EW, temperature=52))
case("water heater with a precision that is none", "water_heater", W | {"precision": 0.3})
case("water heater that is only seen", "water_heater", {"name": "Tank", "curr_temp_t": "now"}, say("now", "40"))

# ---- alarm -------------------------------------------------------------------
EA = "alarm_control_panel.house"
A = {"name": "House", "stat_t": "a", "cmd_t": "a/set"}
ARM = ["alarm_arm_home", "alarm_arm_away", "alarm_arm_night", "alarm_arm_vacation", "alarm_arm_custom_bypass", "alarm_disarm", "alarm_trigger"]
case("alarm", "alarm_control_panel", A, *[say("a", word) for word in ["disarmed", "armed_home", "armed_away", "armed_night", "armed_vacation", "armed_custom_bypass", "pending", "arming", "disarming", "triggered", "x", "", "None"]], *[call(f"alarm_control_panel.{name}", EA) for name in ARM])
case("alarm with a code", "alarm_control_panel", A | {"code": "1234"}, *[call(f"alarm_control_panel.{name}", EA, code="1234") for name in ARM], call("alarm_control_panel.alarm_disarm", EA, code="4321"), call("alarm_control_panel.alarm_disarm", EA))
case("alarm with a word", "alarm_control_panel", A | {"code": "open sesame", "code_arm_required": False}, call("alarm_control_panel.alarm_arm_home", EA), call("alarm_control_panel.alarm_disarm", EA, code="open sesame"), call("alarm_control_panel.alarm_trigger", EA))
case("alarm with a code the device looks at", "alarm_control_panel", A | {"code": "REMOTE_CODE", "cmd_tpl": "{{ action }}:{{ code }}"}, call("alarm_control_panel.alarm_disarm", EA, code="77"), call("alarm_control_panel.alarm_disarm", EA))
case("alarm with a word the device looks at", "alarm_control_panel", A | {"code": "REMOTE_CODE_TEXT", "cmd_tpl": "{\"a\": \"{{ action }}\", \"c\": \"{{ code }}\"}"}, call("alarm_control_panel.alarm_arm_away", EA, code="abc"), call("alarm_control_panel.alarm_arm_away", EA))
case("alarm with codes for some", "alarm_control_panel", A | {"code": "1", "code_disarm_required": False, "code_trigger_required": False}, call("alarm_control_panel.alarm_disarm", EA), call("alarm_control_panel.alarm_trigger", EA), call("alarm_control_panel.alarm_arm_away", EA))
case("alarm with codes for the others", "alarm_control_panel", A | {"code": "1", "code_arm_required": False}, call("alarm_control_panel.alarm_arm_away", EA), call("alarm_control_panel.alarm_disarm", EA, code="1"), call("alarm_control_panel.alarm_trigger", EA, code="1"))
case("alarm that can do little", "alarm_control_panel", A | {"sup_feat": ["arm_home", "trigger"], "pl_arm_home": "HOME", "pl_trig": "HELP", "pl_disarm": "OFF"}, call("alarm_control_panel.alarm_arm_home", EA), call("alarm_control_panel.alarm_arm_away", EA), call("alarm_control_panel.alarm_trigger", EA), call("alarm_control_panel.alarm_disarm", EA))
case("alarm with a word for each way", "alarm_control_panel", A | {"sup_feat": ["arm_custom_bypass"], "pl_arm_custom_b": "SOME"}, call("alarm_control_panel.alarm_arm_custom_bypass", EA), call("alarm_control_panel.alarm_arm_home", EA))
case("alarm with a function that is none", "alarm_control_panel", A | {"sup_feat": ["bark"]})
case("alarm without a state", "alarm_control_panel", {"name": "House", "cmd_t": "a/set"})
case("alarm with a template", "alarm_control_panel", A | {"val_tpl": "{{ value_json.s }}"}, say("a", {"s": "armed_away"}))

# ---- more of these kinds -----------------------------------------------------
case("siren with half a message", "siren", N2 | TONES, say("s", "ON"), say("s", {"state": "OFF", "volume_level": 7}), say("s", {"state": "ON", "duration": "5"}), say("s", {"duration": 6, "x": 1}), say("s", {"state": "x", "duration": 7}), say("s", {"state": "None", "volume_level": "0.5"}), say("s", {"duration": -1}), say("s", "[1]"))
case("siren with numbers for tones", "siren", N2 | {"av_tones": [1, 2]}, call("siren.turn_on", ES, tone=2), say("s", {"tone": 1}))
case("siren that is told nothing", "siren", {"name": "Hall", "cmd_t": "s/set", "cmd_tpl": "{{ '' if duration is defined else None }}", "cmd_off_tpl": "{{ value }}"}, call("siren.turn_on", ES), call("siren.turn_off", ES), call("siren.turn_on", ES, duration=5))
case("text of one length", "text", X | {"min": 3, "max": 3}, say("x", "abc"), say("x", "ab"))
case("fan that is not waited for", "fan", F | SPEED | PRESET | TURN | {"opt": True}, call("fan.set_percentage", EF, percentage=20), say("p", "30"), call("fan.set_preset_mode", EF, preset_mode="auto"), call("fan.oscillate", EF, oscillating=True), call("fan.set_direction", EF, direction="forward"), call("fan.turn_on", EF))
case("fan with other words", "fan", F | SPEED | PRESET | TURN | {"pl_on": "1", "pl_off": "0", "pl_osc_on": "y", "pl_osc_off": "n", "pl_rst_pct": "gone", "pl_rst_pr_mode": "bare"}, say("f", "1"), say("f", "0"), say("p", "7"), say("p", "gone"), say("m", "auto"), say("m", "bare"), say("o", "y"), say("o", "n"), call("fan.turn_on", EF), call("fan.turn_off", EF), call("fan.oscillate", EF, oscillating=True), call("fan.oscillate", EF, oscillating=False))
case("valve that is not waited for", "valve", V | {"opt": True, "pl_stop": "S"}, call("valve.open_valve", EV), say("v", "closing"), call("valve.stop_valve", EV), call("valve.close_valve", EV))
case("valve that cannot be told to stop", "valve", {"name": "Water", "stat_t": "v", "pl_stop": "S"}, call("valve.stop_valve", EV))
case("valve with numbers in texts", "valve", V | {"reports_position": True, "pos_open": "50", "pos_clsd": 10.7}, say("v", {"position": "30"}), say("v", {"position": None}), say("v", {"position": 40, "state": "x"}), say("v", {"position": "x", "state": "opening"}), say("v", {"position": "x", "state": "x"}), say("v", {"position": "x"}))
case("humidifier with other words", "humidifier", G | MODES | {"dev_cla": None, "pl_on": "1", "pl_off": "0", "pl_rst_hum": "gone", "pl_rst_mode": "bare", "curr_hum_t": "now", "act_t": "a"}, say("h", "1"), say("t", "40"), say("t", "gone"), say("now", "41"), say("now", "gone"), say("m", "eco"), say("m", "bare"), say("a", "drying"), say("h", "0"), call("humidifier.turn_on", EH2), call("humidifier.turn_off", EH2))
case("water heater with a mode and a switch", "water_heater", {"name": "Tank", "modes": ["eco", "off"], "mode_stat_t": "m", "pow_cmd_t": "pw/set", "pow_cmd_tpl": "<{{ value }}>"}, say("m", "eco"), call("water_heater.turn_off", EW), call("water_heater.set_operation_mode", EW, operation_mode="off"))
case("alarm with a number for a code", "alarm_control_panel", A | {"code": 1234}, call("alarm_control_panel.alarm_disarm", EA, code="1234"))
case("alarm with nothing it can do", "alarm_control_panel", A | {"sup_feat": []}, call("alarm_control_panel.alarm_disarm", EA))
case("alarm with a template and no code", "alarm_control_panel", A | {"cmd_tpl": "{{ action }}/{{ code }}/{{ value }}"}, call("alarm_control_panel.alarm_disarm", EA))
case("update with a class that is none", "update", U | {"dev_cla": "hardware"})
for kind, config in {"valve": {"cmd_t": "c", "dev_cla": "gas"}, "update": {"stat_t": "u", "dev_cla": "firmware"}, "humidifier": {"cmd_t": "c", "hum_cmd_t": "h", "dev_cla": "dehumidifier"}}.items():
    case(f"called by its class, {kind}", kind, config | {"uniq_id": "k", "dev": {"ids": "d", "name": "Box"}})
case("vacuum that knows rooms and has no id", "vacuum", B | {"clean_segments_command_topic": "r/rooms"})
case("vacuum that knows rooms", "vacuum", B | {"clean_segments_command_topic": "r/rooms", "uniq_id": "k"}, say("r", {"state": "docked"}))
case("update without a word to start it, asked", "update", {"name": "Lamp", "stat_t": "u", "cmd_t": "u/set"}, say("u", {"installed_version": 1, "latest_version": 2.5, "in_progress": "yes"}), say("u", {"in_progress": False}), call("update.install", EU))
case("update that says how far it is", "update", U, say("u", {"installed_version": 1, "latest_version": 2, "update_percentage": 40.5}), say("u", {"in_progress": False, "update_percentage": 50}), say("u", {"installed_version": None}), say("u", {"release_url": "https://example.com/a", "title": 5}), say("u", {"release_url": "ftp://example.com"}), say("u", {"in_progress": "maybe"}))
case("text that is not waited for", "text", X | {"opt": True}, call("text.set_value", ET, value="a"), say("x", "b"))
case("text with a pattern", "text", X | {"ptrn": "ab"}, say("x", "abc"), say("x", "cab"), call("text.set_value", ET, value="abc"))
for kind, entity, config in [("fan", EF, F | SPEED | PRESET | TURN), ("valve", EV, V | {"reports_position": True}), ("siren", ES, N2 | TONES), ("text", ET, X), ("vacuum", EB, B | ALL), ("humidifier", EH2, G | MODES), ("water_heater", EW, W), ("alarm_control_panel", EA, A), ("update", EU, U)]:
    case(f"attributes of its own, {kind}", kind, config | {"json_attr_t": "j"}, say("j", {"x": 1} | {name: 1 for name in "direction oscillating percentage percentage_step preset_mode preset_modes current_position is_closed available_tones duration tone volume_level min max mode pattern fan_speed fan_speed_list humidity min_humidity max_humidity available_modes action current_humidity min_temp max_temp current_temperature temperature target_temp_high operation_list operation_mode changed_by code_format code_arm_required installed_version latest_version in_progress title".split()}))

# ---- a device with several parts --------------------------------------------
ORIGIN = {"name": "tool"}
CASES.append({"name": "device", "component": "device", "topic": "homeassistant/device/hall/config", "config": {"dev": DEVICE, "o": ORIGIN, "stat_t": "all", "avty_t": "there", "qos": 1, "cmps": {"plug": {"p": "switch", "cmd_t": "plug/set", "uniq_id": "h1", "name": "Plug", "val_tpl": "{{ value_json.plug }}"}, "warm": {"p": "sensor", "uniq_id": "h2", "dev_cla": "temperature", "unit_of_meas": "°C", "val_tpl": "{{ value_json.t }}"}}}, "steps": [say("there", "online"), say("all", {"plug": "ON", "t": 5}), call("switch.turn_off", "switch.hall_plug"), say("homeassistant/device/hall/config", {"dev": DEVICE, "o": ORIGIN, "stat_t": "all", "cmps": {"plug": {"p": "switch"}, "warm": {"p": "sensor", "uniq_id": "h2", "name": "Warmth", "val_tpl": "{{ value_json.t }}"}}}), say("homeassistant/device/hall/config", "")]})
CASES.append({"name": "device without an origin", "component": "device", "topic": "homeassistant/device/hall/config", "config": {"dev": DEVICE, "cmps": {"plug": {"p": "switch", "cmd_t": "plug/set", "uniq_id": "h1"}}}, "steps": []})
CASES.append({"name": "device with a part without an id", "component": "device", "topic": "homeassistant/device/hall/config", "config": {"dev": DEVICE, "o": ORIGIN, "cmps": {"plug": {"p": "switch", "cmd_t": "plug/set"}}}, "steps": []})
CASES.append({"name": "device with a part that is nothing", "component": "device", "topic": "homeassistant/device/hall/config", "config": {"dev": DEVICE, "o": ORIGIN, "cmps": {"plug": {"p": "robot", "cmd_t": "plug/set", "uniq_id": "h1"}}}, "steps": []})
CASES.append({"name": "device with one part that is wrong", "component": "device", "topic": "homeassistant/device/hall/config", "config": {"dev": DEVICE, "o": ORIGIN, "cmps": {"a": {"p": "switch", "uniq_id": "h1"}, "b": {"p": "switch", "uniq_id": "h2", "cmd_t": "x", "name": "B"}}}, "steps": []})
CASES.append({"name": "device with a node", "component": "device", "topic": "homeassistant/device/node/hall/config", "config": {"dev": DEVICE, "o": ORIGIN, "~": "x", "cmps": {"a": {"p": "switch", "uniq_id": "h1", "cmd_t": "~/set", "~": "own", "name": "A"}}}, "steps": [say("homeassistant/device/node/hall/config", "")]})
CASES.append({"name": "device without a device", "component": "device", "topic": "homeassistant/device/hall/config", "config": {"o": ORIGIN, "cmps": {}}, "steps": []})

# ---- what came with the releases up to 2026.12 -------------------------------
P1 = {"cmd_t": "a", "uniq_id": "1", "name": "Plug"}
for at, value in enumerate([60, 0, -1, True, "60", 1.5, {"minutes": 5}, {"days": 1, "seconds": 0.5}, {"hours": "2"}, {"weeks": 1}, {}, {"seconds": -1}, None]):
    case(f"message that ends, {at}", "switch", P1 | {"msg_exp_int": value}, call("switch.turn_on", "switch.plug"))
case("lock with messages that end", "lock", {"name": "Front", "cmd_t": "l/set", "qos": 1, "ret": True, "msg_exp_int": {"hours": 1}}, call("lock.unlock", EK))
case("valve with messages that end", "valve", {"name": "Water", "cmd_t": "v/set", "qos": 2, "msg_exp_int": 0}, call("valve.open_valve", EV))
case("gate with messages that end", "cover", {"name": "Blind", "cmd_t": "c/set", "dev_cla": "gate", "ret": True, "msg_exp_int": 30}, call("cover.open_cover", EC))
case("alarm with messages that end", "alarm_control_panel", {"name": "House", "cmd_t": "a/set", "stat_t": "a", "qos": 1, "msg_exp_int": 30}, call("alarm_control_panel.alarm_disarm", EA))
case("not seen at first", "switch", P1 | {"vis": False}, call("switch.turn_on", "switch.plug"))
case("not seen, in a word that is none", "switch", P1 | {"vis": "maybe"})
for at, encoding in enumerate(["UTF-8", "utf8", "x-none", "u8"]):
    case(f"encoding, {at}", "switch", P1 | {"stat_t": "b", "e": encoding}, say("b", "ON"))
for kind, config in {"sensor": {"stat_t": "a"}, "binary_sensor": {"stat_t": "a"}, "button": {"cmd_t": "a"}}.items():
    for category in ("config", "diagnostic"):
        case(f"category {category}, {kind}", kind, config | {"uniq_id": "1", "name": "Plug", "ent_cat": category})
case("device that is reached through itself", "switch", P1 | {"dev": DEVICE | {"via_device": "0815"}})
case("device with a hub", "switch", P1 | {"dev": DEVICE | {"via_hub": "hub"}})
for at, room in enumerate(["Living Room", "", "Hall"]):
    case(f"device with a room, {at}", "switch", P1 | {"dev": DEVICE | {"sa": room}})
case("device with a room and an id", "switch", P1 | {"dev": DEVICE | {"sa": "Kitchen"}, "def_ent_id": "switch.own"})
case("device with a room and no id of its own", "switch", {"cmd_t": "a", "name": "Plug", "dev": DEVICE | {"sa": "Kitchen"}})
case("device with a room, once more", "switch", P1 | {"dev": DEVICE | {"sa": "Kitchen"}}, say("homeassistant/sensor/other/config", {"stat_t": "b", "uniq_id": "2", "name": "Power", "dev": DEVICE}))
CHILD = {"ids": "child", "name": "Socket"}
case("device in a device", "switch", P1 | {"stat_t": "b", "dev": DEVICE | {"mf": "Example", "cdev": CHILD}}, say("b", "ON"), call("switch.turn_off", "switch.hall_socket_plug"))
case("device in a device in a room", "switch", P1 | {"dev": DEVICE | {"sa": "Kitchen", "cdev": CHILD}})
case("device in a device, by long names", "switch", P1 | {"dev": DEVICE | {"child_device": {"identifiers": ["child", 2], "name": "Socket"}}})
case("device in a device without a name", "switch", P1 | {"dev": DEVICE | {"cdev": {"ids": "child"}}})
case("device in a device and a thing without a name", "switch", P1 | {"name": None, "dev": DEVICE | {"cdev": CHILD}})
case("device in a device without an id", "switch", {"cmd_t": "a", "name": "Plug", "dev": DEVICE | {"cdev": CHILD}})
case("device in a device without identifiers", "switch", P1 | {"dev": DEVICE | {"cdev": {"name": "Socket"}}})
case("device in a device with no identifiers", "switch", P1 | {"dev": DEVICE | {"cdev": {"ids": [], "name": "Socket"}}})
case("device in a device with more", "switch", P1 | {"dev": DEVICE | {"cdev": CHILD | {"mf": "Example"}}})
case("device in a device that comes later", "switch", P1 | {"dev": DEVICE}, say("homeassistant/switch/thing/config", P1 | {"dev": DEVICE | {"cdev": CHILD}}), say("homeassistant/switch/thing/config", P1 | {"dev": DEVICE}))
case("two devices in a device", "switch", P1 | {"dev": DEVICE | {"cdev": CHILD}}, say("homeassistant/switch/other/config", P1 | {"uniq_id": "2", "dev": DEVICE | {"cdev": {"ids": "other", "name": "Lamp"}}}))
case("device in itself", "switch", P1 | {"dev": DEVICE | {"cdev": {"ids": "0815", "name": "Socket"}}})


def device(name, says, *steps):
    CASES.append({"name": name, "component": "device", "topic": "homeassistant/device/hall/config", "config": {"dev": DEVICE, "o": ORIGIN} | says, "steps": list(steps)})


OWN = {"plug": {"p": "switch", "cmd_t": "plug/set", "stat_t": "plug", "uniq_id": "h1", "name": "Plug"}}
IN = {"lamp": {"p": "switch", "cmd_t": "lamp/set", "uniq_id": "h2", "name": "Lamp"}}
device("devices in a device", {"cmps": OWN, "avty_t": "there", "msg_exp_int": 60, "cdevs": [{"ids": "one", "name": "One", "cmps": IN}, {"ids": ["two"], "name": "Two", "components": {"fan": {"platform": "switch", "command_topic": "fan/set", "unique_id": "h3", "name": "Fan"}}}]}, say("there", "online"), say("plug", "ON"), call("switch.turn_on", "switch.hall_one_lamp"))
device("devices in a device that has nothing else", {"cdevs": [{"ids": "one", "name": "One", "cmps": IN}]}, say("homeassistant/device/hall/config", ""))
device("devices in a device, one of them gone", {"cmps": OWN, "cdevs": [{"ids": "one", "name": "One", "cmps": IN}]}, say("homeassistant/device/hall/config", {"dev": DEVICE, "o": ORIGIN, "cmps": OWN, "cdevs": [{"ids": "one", "name": "One", "cmps": {"lamp": {"p": "switch"}}}]}))
device("devices in a device, not in a list", {"cmps": OWN, "cdevs": {"ids": "one", "name": "One", "cmps": IN}})
device("devices in a device, none", {"cdevs": []})
device("devices in a device without parts", {"cmps": OWN, "cdevs": [{"ids": "one", "name": "One"}]})
device("devices in a device with a part that is there already", {"cmps": OWN, "cdevs": [{"ids": "one", "cmps": OWN}]})
device("devices in a device with one name", {"cmps": OWN, "cdevs": [{"ids": "one", "cmps": IN}, {"ids": ["two", "one"], "cmps": {}}]})
device("devices in a device with the name of the device", {"cmps": OWN, "cdevs": [{"ids": "0815", "cmps": IN}]})
device("devices in a device with a trigger", {"cmps": OWN, "cdevs": [{"ids": "one", "cmps": {"button": {"p": "device_automation", "atype": "trigger", "t": "b", "type": "press", "stype": "one"}}}]})
device("devices in a device with an unknown field", {"cmps": OWN, "cdevs": [{"ids": "one", "mf": "Example", "cmps": IN}]})
device("devices in a device that says one itself", {"cmps": OWN, "dev": DEVICE | {"cdev": CHILD}})
device("device with nothing in it", {})
device("device with messages that end never", {"cmps": OWN, "msg_exp_int": "never"})
device("device with an encoding that is none", {"cmps": OWN, "e": "x-none"})

TILT = C | {"stat_t": "c", "tilt_cmd_t": "t/set", "tilt_status_t": "t"}
MOVES = [call("cover.open_cover_tilt", EC), call("cover.close_cover_tilt", EC), say("t", "20"), call("cover.close_cover_tilt", EC), say("t", "50"), call("cover.close_cover_tilt", EC), say("t", "80"), call("cover.close_cover_tilt", EC), say("t", "0"), call("cover.toggle_cover_tilt", EC), say("t", "100"), call("cover.toggle_cover_tilt", EC), call("cover.set_cover_tilt_position", EC, tilt_position=70)]
for at, how in enumerate([
    {"open_tilt_pos": 50, "clsd_tilt_pos": [0, 100]},
    {"open_tilt_pos": 50, "clsd_tilt_pos": [100, 0]},
    {"open_tilt_pos": 0},
    {"open_tilt_pos": 30},
    {"clsd_tilt_pos": 100, "open_tilt_pos": 0},
    {"clsd_tilt_pos": 0},
    {"tilt_strt_ang": -90, "tilt_end_ang": 90},
    {"tilt_strt_ang": 0, "tilt_end_ang": 90},
    {"tilt_strt_ang": 90, "tilt_end_ang": 0},
    {"tilt_strt_ang": -45, "tilt_end_ang": 75},
    {"tilt_strt_ang": -75, "tilt_end_ang": 45},
    {"tilt_strt_ang": 30, "tilt_end_ang": 80},
    {"tilt_strt_ang": -30, "tilt_end_ang": 50, "clsd_tilt_pos": [0, 100]},
    {"tilt_strt_ang": -30, "tilt_end_ang": 50, "open_tilt_pos": 10},
    {"tilt_strt_ang": -50, "tilt_end_ang": 30, "clsd_tilt_pos": [0, 100]},
]):
    case(f"tilt that is open somewhere, {at}", "cover", TILT | how, *MOVES)
for at, how in enumerate([
    {"tilt_strt_ang": -90}, {"tilt_end_ang": 90}, {"tilt_strt_ang": 5, "tilt_end_ang": 5}, {"tilt_strt_ang": -91, "tilt_end_ang": 90}, {"tilt_strt_ang": "0", "tilt_end_ang": 90}, {"tilt_strt_ang": 0.5, "tilt_end_ang": 90},
    {"open_tilt_pos": 0, "clsd_tilt_pos": 0}, {"open_tilt_pos": 101}, {"open_tilt_pos": -1}, {"open_tilt_pos": "50"}, {"clsd_tilt_pos": 50}, {"clsd_tilt_pos": []}, {"clsd_tilt_pos": [0, 0]}, {"clsd_tilt_pos": None}, {"open_tilt_pos": None},
    {"open_tilt_pos": 50, "tilt_clsd_val": 0}, {"open_tilt_pos": 50, "tilt_opnd_val": 100}, {"clsd_tilt_pos": 100}, {"tilt_strt_ang": 0, "tilt_end_ang": 90, "clsd_tilt_pos": 0},
]):
    case(f"tilt that cannot be, {at}", "cover", TILT | how, *MOVES[:2])
case("tilt that is open somewhere, on a scale", "cover", TILT | {"open_tilt_pos": 50, "clsd_tilt_pos": [0, 100], "tilt_min": 0, "tilt_max": 180, "tilt_cmd_tpl": "{{ tilt_position }}:{{ value }}"}, *MOVES)
case("tilt that is open somewhere, assumed", "cover", C | {"tilt_cmd_t": "t/set", "open_tilt_pos": 50, "clsd_tilt_pos": [0, 100]}, *MOVES[:2])
case("tilt that is open somewhere, only seen", "cover", C | {"stat_t": "c", "tilt_status_t": "t", "open_tilt_pos": 50}, say("t", "50"))
for at, how in enumerate([{"tilt_clsd_val": 100, "tilt_opnd_val": 0}, {"tilt_clsd_val": 100}, {"tilt_opnd_val": 0}, {"tilt_clsd_val": 50, "tilt_opnd_val": 0}, {"tilt_opnd_val": 150}, {"tilt_clsd_val": -20}, {"tilt_min": 100, "tilt_max": 0}, {"tilt_min": 0, "tilt_max": 255}]):
    case(f"tilt with values, {at}", "cover", TILT | how, *MOVES[:2])

BOTH = {"name": "Room", "mode_cmd_t": "m/set", "temp_cmd_t": "t/set", "temp_lo_cmd_t": "l/set", "temp_hi_cmd_t": "h/set", "modes": ["off", "heat", "cool", "heat_cool", "dry"]}
SET = [call("climate.set_temperature", EH, temperature=19), call("climate.set_hvac_mode", EH, hvac_mode="heat_cool"), call("climate.set_temperature", EH, target_temp_low=18, target_temp_high=24), call("climate.set_hvac_mode", EH, hvac_mode="cool"), call("climate.set_hvac_mode", EH, hvac_mode="dry"), call("climate.set_hvac_mode", EH, hvac_mode="heat_cool"), call("climate.set_temperature", EH, temperature=20), call("climate.set_temperature", EH, target_temp_low=17, target_temp_high=23, hvac_mode="heat_cool"), call("climate.turn_off", EH), call("climate.turn_on", EH), call("climate.set_temperature", EH, temperature=22, hvac_mode="heat")]
STATES = {"temp_stat_t": "t", "temp_lo_stat_t": "l", "temp_hi_stat_t": "h"}
SAID = [say("t", "20"), say("l", "18"), say("h", "24"), say("t", "None"), say("l", "None"), say("h", "23"), say("t", "21"), say("t", "x"), say("l", "17")]
case("climate with one temperature or two, assumed", "climate", BOTH, *SET)
case("climate with one temperature or two, as it says", "climate", BOTH | STATES | {"mode_stat_t": "m"}, *SAID, say("m", "heat_cool"), say("m", "heat"), *SET[:4])
case("climate with one temperature or two, as it says, not waited for", "climate", BOTH | STATES | {"opt": True}, *SAID, *SET)
case("climate with one temperature or two, the one is said", "climate", BOTH | {"temp_stat_t": "t"}, say("t", "20"), *SET)
case("climate with one temperature or two, the two are said", "climate", BOTH | {"temp_lo_stat_t": "l", "temp_hi_stat_t": "h"}, say("l", "18"), say("h", "24"), *SET)
case("climate with one temperature or two, half of the two is said", "climate", BOTH | {"temp_lo_stat_t": "l"}, say("l", "18"), *SET)
case("climate with one temperature or two and one way", "climate", BOTH | {"modes": ["off", "heat_cool"]}, *SET[:3])
case("climate with one temperature or two, that only cools", "climate", BOTH | {"modes": ["off", "cool", "heat_cool"]}, *SET[:4])
case("climate with one temperature or two and no heat_cool", "climate", BOTH | {"modes": ["off", "heat"]}, call("climate.set_temperature", EH, temperature=19), call("climate.set_temperature", EH, target_temp_low=18, target_temp_high=24))
case("climate with one temperature or two, once more", "climate", BOTH | STATES | {"mode_stat_t": "m"}, say("t", "20"), say("l", "18"), say("homeassistant/climate/thing/config", BOTH | STATES | {"mode_stat_t": "m", "temp_step": 0.5}), say("t", "20"))
for at, modes in enumerate([["heat", "cool"], ["dry", "off"], ["cool"], [], "heat", ["Heat"], ["heat", None]]):
    case(f"climate that begins, {at}", "climate", {"name": "Room", "mode_cmd_t": "m/set", "modes": modes}, call("climate.turn_on", EH))
for unit in ("F", "C"):
    case(f"climate at its limits, {unit}", "climate", H | {"temp_unit": unit, "min_temp": 40.99 if unit == "F" else 5.04, "max_temp": 88.03 if unit == "F" else 30.96}, *[call("climate.set_temperature", EH, temperature=value) for value in (4.9, 4.95, 5, 5.02, 5.04, 30.96, 31, 31.1, 31.2)])
case("water heater at its limits", "water_heater", {"name": "Boiler", "temp_cmd_t": "t/set", "temp_stat_t": "t", "min_temp": 45.04, "max_temp": 60}, call("water_heater.set_temperature", "water_heater.boiler", temperature=45), call("water_heater.set_temperature", "water_heater.boiler", temperature=60.02))

case("valve that stops on its way", "valve", V | {"reports_position": True, "pl_stop": "S"}, say("v", {"position": 40, "state": "opening"}), say("v", {"position": 45}), say("v", {"position": 40, "state": "closing"}), say("v", "30"), say("v", {"position": 25, "state": "stopped"}), say("v", "opening"), say("v", {"position": 25, "state": "closing"}), say("v", {"position": "x"}), say("v", "None"))
case("a kind of the newest release", "infrared", {"cmd_t": "a", "name": "Remote", "uniq_id": "1"})
for name, component, config, words in [
    ("sensor of radon", "sensor", {"dev_cla": "radon", "unit_of_meas": "Bq/m³", "stat_cla": "measurement"}, ["40"]),
    ("sensor of radon in another unit", "sensor", {"dev_cla": "radon", "unit_of_meas": "pCi/L"}, ["1.1"]),
    ("sensor of radon in no unit", "sensor", {"dev_cla": "radon", "unit_of_meas": "%"}, ["40"]),
    ("sensor of radon that adds up", "sensor", {"dev_cla": "radon", "unit_of_meas": "Bq/m³", "stat_cla": "total"}, ["40"]),
    ("sensor in atmospheres", "sensor", {"dev_cla": "pressure", "unit_of_meas": "atm"}, ["1"]),
    ("sensor in atmospheres of the weather", "sensor", {"dev_cla": "atmospheric_pressure", "unit_of_meas": "atm"}, ["1"]),
    ("sensor in therms", "sensor", {"dev_cla": "energy", "unit_of_meas": "thm", "stat_cla": "total"}, ["3"]),
    ("sensor in therms that are kept", "sensor", {"dev_cla": "energy_storage", "unit_of_meas": "thm"}, ["3"]),
    ("a window that breaks", "binary_sensor", {"dev_cla": "glass_break"}, ["ON"]),
]:
    config = {"stat_t": "s", "uniq_id": "1"} | config
    case(name, component, config, *[say("s", word) for word in words])
    if component == "sensor":
        case(name.replace("sensor", "number"), "number", {name: value for name, value in config.items() if name != "stat_cla"} | {"cmd_t": "c"}, *[say("s", word) for word in words])

# ---- an announcement that changes -------------------------------------------
T = "homeassistant/switch/thing/config"
case("another name and topic", "switch", PLUG | {"uniq_id": "1"}, say("state", "ON"), say(T, PLUG | {"uniq_id": "1", "name": "Pump", "stat_t": "new", "ic": "mdi:pump"}), say("state", "OFF"), say("new", "OFF"), say(T, ""), say("new", "ON"))
case("an update that is wrong", "switch", PLUG | {"uniq_id": "1"}, say(T, {"name": "Pump"}), say("state", "ON"))
case("the same once more", "switch", PLUG | {"uniq_id": "1"}, say("state", "ON"), say(T, PLUG | {"uniq_id": "1"}))
case("two with one id", "switch", PLUG | {"uniq_id": "1"}, say("homeassistant/switch/other/config", PLUG | {"uniq_id": "1", "name": "Other"}))
case("gone and back", "switch", PLUG | {"uniq_id": "1"}, say(T, ""), say(T, PLUG | {"uniq_id": "1"}), say("state", "ON"))
case("another availability", "switch", PLUG | {"uniq_id": "1", "avty_t": "x"}, say("x", "online"), say("state", "ON"), say(T, PLUG | {"uniq_id": "1", "avty_t": "y"}), say("y", "online"), say(T, PLUG | {"uniq_id": "1"}))

here = pathlib.Path(__file__).parent
lines = ",\n".join(json.dumps(entry, ensure_ascii=False) for entry in CASES)
(here / "announcements.json").write_text(f"[\n{lines}\n]\n")
print(len(CASES))

# ---- triggers of a device, for the rules -------------------------------------
# Each with what is said on its topic afterwards.
T = {"atype": "trigger", "t": "remote", "type": "button_short_press", "stype": "button_1", "dev": DEVICE}
ONE = T | {"pl": "one"}
TRIGGERS = [
    [ONE, ["one", "two", "", "ONE", " one"]],
    [T, ["one", "", "{}"]],
    [T | {"pl": None}, ["one"]],
    [T | {"pl": ""}, ["one", ""]],
    [T | {"pl": 1}, ["1", "1.0"]],
    [T | {"pl": True}, ["True", "true"]],
    [ONE | {"val_tpl": "{{ value_json.action }}"}, [{"action": "one"}, {"action": "two"}, {"x": "one"}, "one", ""]],
    [ONE | {"val_tpl": None}, ["one"]],
    [T | {"val_tpl": "{{ value_json.action }}"}, [{"x": 1}]],
    [T | {"pl": "{{ 'on' }}e"}, ["one", "{{ 'on' }}e"]],
    [ONE | {"val_tpl": "{{ value | upper }}", "pl": "ONE"}, ["one"]],
    [ONE | {"qos": 1, "name": "Remote", "x": 1}, ["one"]],
    [ONE | {"qos": 3}, []],
    [ONE | {"atype": "condition"}, []],
    [{name: value for name, value in ONE.items() if name != "atype"}, []],
    [{name: value for name, value in ONE.items() if name != "t"}, []],
    [{name: value for name, value in ONE.items() if name != "type"}, []],
    [{name: value for name, value in ONE.items() if name != "stype"}, []],
    [{name: value for name, value in ONE.items() if name != "dev"}, []],
    [ONE | {"type": 1, "stype": 2}, ["one"]],
    [ONE | {"stype": None}, []],
    [ONE | {"val_tpl": "{{ value"}, []],
    [ONE | {"t": "remote/x+"}, []],
    [{"~": "far"} | ONE | {"t": "~/remote"}, ["one"], "far/remote"],
    [ONE | {"t": "+/remote"}, ["one"], "far/remote"],
]
lines = ",\n".join(
    json.dumps({"config": config, "topic": topic[0] if topic else "remote", "says": [says if isinstance(says, str) else json.dumps(says) for says in all_said]})
    for config, all_said, *topic in TRIGGERS
)
(pathlib.Path(__file__).parent / "triggers.json").write_text(f"[\n{lines}\n]\n")
