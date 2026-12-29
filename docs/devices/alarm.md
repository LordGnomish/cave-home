# The alarm of your house

Your home can be the alarm itself, without a box for it: the sensors at your
doors and windows notice that somebody comes in, and a siren, lamps or your
phones say so. The alarm in between knows whether you have armed it, how long
you have for leaving and for coming in, and which code disarms it.

It is no certified alarm system. It works for as long as your home has power and
its sensors have batteries, and it calls nobody but you.

## What to write

```yaml
alarm_control_panel:
  - platform: manual
    name: House
    code: !secret alarm
    arming_time: 60
    delay_time: 30
    trigger_time: 180
    disarmed:
      trigger_time: 0
    armed_home:
      arming_time: 0
      delay_time: 0
    armed_night:
      arming_time: 0
      delay_time: 0
```

```yaml
# secrets.yaml
alarm: "2580"
```

This is `alarm_control_panel.house`. The fields are those of the platform
`manual` in Home Assistant 2026.12.3.

| Field | What it is |
| ----- | ---------- |
| `name` | the name, `HA Alarm` unless you say otherwise |
| `code` | digits, or a word. Write digits in quotes, so that a 0 in front stays. Without `code` everybody in your home network who can sign in can disarm it |
| `code_arm_required` | `false` if arming it needs no code. Disarming always needs it |
| `arming_time` | how long you have for leaving, 60 seconds |
| `delay_time` | how long you have for disarming it when you come in, 60 seconds |
| `trigger_time` | how long it is `triggered`, 120 seconds; with 0 it does not sound |
| `disarm_after_trigger` | `true` if it is disarmed after that. Otherwise it is armed again |
| `arming_states` | in which ways it can be armed, all five without it |
| `unique_id` | with it, it stays the same alarm when you change `name` |

The three times can stand in `disarmed`, `armed_away`, `armed_home`,
`armed_night`, `armed_vacation` and `armed_custom_bypass` as well, and count for
that one then. A time is a number of seconds, or `"00:01:30"`.

## Its states

| State | What it means |
| ----- | ------------- |
| `disarmed` | nobody watches |
| `arming` | somebody leaves; it is armed when `arming_time` is over |
| `armed_away`, `armed_home`, `armed_night`, `armed_vacation`, `armed_custom_bypass` | it is armed |
| `pending` | something was noticed; it sounds when `delay_time` is over |
| `triggered` | it sounds |
| `unknown` | nobody knows whether it was armed |

## What notices and what sounds

The alarm has no sensors of its own. A rule tells it what was noticed, and
another one does what is to happen then:

```yaml
automation:
  - alias: Somebody comes in while nobody is there
    triggers:
      - trigger: state
        entity_id: [binary_sensor.front_door, binary_sensor.hall_motion]
        to: "on"
    conditions:
      - condition: state
        entity_id: alarm_control_panel.house
        state: [armed_away, armed_vacation]
    actions:
      - action: alarm_control_panel.alarm_trigger
        target: {entity_id: alarm_control_panel.house}

  - alias: A window opens at night
    triggers:
      - trigger: state
        entity_id: [binary_sensor.window_kitchen, binary_sensor.window_bath]
        to: "on"
    conditions:
      - condition: state
        entity_id: alarm_control_panel.house
        state: armed_night
    actions:
      - action: alarm_control_panel.alarm_trigger
        target: {entity_id: alarm_control_panel.house}

  - alias: The alarm sounds
    triggers:
      - trigger: state
        entity_id: alarm_control_panel.house
        to: triggered
    actions:
      - action: siren.turn_on
        target: {entity_id: siren.hall}
      - action: notify.family
        data:
          title: The alarm of the house
          message: Somebody has come in.
          data: {importance: max}

  - alias: The alarm is over
    triggers:
      - trigger: state
        entity_id: alarm_control_panel.house
        from: triggered
    actions:
      - action: siren.turn_off
        target: {entity_id: siren.hall}
```

Who gets the message stands in `notifications.yaml`.

The services are `alarm_control_panel.alarm_arm_away`, `alarm_arm_home`,
`alarm_arm_night`, `alarm_arm_vacation`, `alarm_arm_custom_bypass`,
`alarm_disarm` and `alarm_trigger`. All but the last one take the `code`.

## On the page of your home

It stands above the rooms and says how it is. Its own page has large keys for the
code, and a button for each way to arm it. Before you arm it, the page names the
doors and windows that are still open: every sensor with the class `door`,
`garage_door`, `opening` or `window`, and every garage, gate, door and window that
has a motor. You can arm it all the same. Of a sensor that does not answer the page
says nothing there: look at the page of your home now and then.

An alarm of another maker, one that comes over MQTT or from ESPHome, looks the same
there. The page hands it five codes; if they have not turned it off, it hands on one
a minute, as with a lock.

## Good to know

- **The code is a secret.** It is in no line of the log, in no event and not in
  the history. After five wrong ones the next one is only looked at after a
  pause, up to ten seconds, also after a restart; the right one is right at the
  end of it. Each wrong
  one is the event `manual_alarm_bad_code_attempt`, for a rule that tells you.
- **After a power cut it is what it was.** The times go on, and what was over by
  then is over: whoever has left finds it armed. If it was about to sound, it
  sounds as soon as your home is there again, whenever that is. While your home
  does not run, nobody watches, and the log says so.
- **It never says `disarmed` if nobody knows it.** When the file about it,
  `alarms.json`, is damaged or gone, it is `unknown` until you arm it or disarm
  it. So it is after a power cut if the disk was full and it could not be saved.
- **Whoever sets the clock changes nothing** about a time that runs. Only if the
  power fails within a minute after that, a time can end too early or too late.
- **Arming does not silence it.** While it sounds, or is about to, everything
  but `alarm_trigger` needs the code, also with `code_arm_required: false`.
- A window that is open when you arm it is not noticed until somebody closes it
  and opens it again. The page names it, and a rule that arms the alarm does not.
- With `disarmed: {trigger_time: 0}`, `alarm_trigger` does nothing while the alarm
  is disarmed. Without it the alarm sounds then as well: good for a button for
  emergencies.
- If you take the alarm out of the file, your home forgets whether it was armed.

## Not possible yet

- A code for each person, or a `code_template`.
- Alarm systems of other makers in this section. One that speaks MQTT or runs ESPHome
  comes into your home without it.

[The whole list](../../crates/cave-home-alarm/parity.manifest.toml) is under
`[[unmapped]]`.
