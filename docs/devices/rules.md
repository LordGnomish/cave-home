# Rules that switch each other

What your home does by itself stands in `automations.yaml`, written as in Home
Assistant. [The first rule](../../README.md#write-the-first-rule) shows how.
This page is about what happens when rules start one another.

## Two lamps that go together

The shelf does what the desk does, and the desk what the shelf does. Each rule
looks first whether the other lamp is so already:

```yaml
automation:
  - alias: The shelf goes with the desk
    triggers:
      - trigger: state
        entity_id: light.desk
        to: ["on", "off"]
    conditions: "{{ not is_state('light.shelf', trigger.to_state.state) }}"
    actions:
      - action: "light.turn_{{ trigger.to_state.state }}"
        target:
          entity_id: light.shelf
  - alias: The desk goes with the shelf
    triggers:
      - trigger: state
        entity_id: light.shelf
        to: ["on", "off"]
    conditions: "{{ not is_state('light.desk', trigger.to_state.state) }}"
    actions:
      - action: "light.turn_{{ trigger.to_state.state }}"
        target:
          entity_id: light.desk
```

If you have a [group](groups.md) for both and switch that, you need no rule.

## A rule that rests

Without the line `conditions` the two lamps can run after each other: one goes
on and the other off, each rule answers the other one, and it never ends. Your
home notices that. A rule that has started itself twenty times in a row does not
listen to that lamp for a second, and then goes by what the lamp has said last.
Mostly the lamps are the same then, and you see nothing but a short flicker.

If it still goes on after thirty of these rests, each one takes a minute, and the
log names the rule once:

```sh
sudo journalctl -u cave-home | grep "starts itself again and again"
```

While a rule rests it is still `on`, and everything else starts it as ever: a
button, a door, another lamp.

A lamp that shall blink goes on blinking. A rule that waits for a second or more
before it goes on (`delay: 1`, or `for: 1` at its trigger) never rests.

Your home does not notice a circle that goes through a scene, or through
something that only follows the lamp, such as a sensor for the light in the
room.

## Templates with too much to do

Your home waits for the answer of a template. One that goes through very long
lists again and again ends with an error, and the log names the rule. A look at
all the devices of a big home is far from that.
