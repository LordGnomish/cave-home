# Door locks and Openers of Nuki

The lock is in your home with its state, the sensor at the door and its battery.
You lock and unlock it from the page and with your rules, and it says who was at
the door. Rules can also pull the latch, with `lock.open`; the page has no button
for that.

## A lock with Wi-Fi or Thread

That is the Smart Lock 3.0 Pro, every one of the 4th generation, and Ultra, Pro
and Go of the 5th. There is nothing to write. In the Nuki app, in the settings of
the lock, choose *Features & Configuration* and then *MQTT*:

1. Switch it on. Enter the address of your hub, and the name and the password
   that `sudo cat /var/lib/cave-home/device-sign-in.txt` shows. Better, make [one of
   its own](mqtt.md#a-garage-door-has-its-own) for the lock.
2. Leave *Allow locking* on. Without it the lock only says how it is.
3. Switch *Home Assistant discovery* off. Your home does not need it.

The lock looks for your home at port 1883. After your hub has started again it can
take up to an hour until the lock connects, because it tries once in an hour. If
that is too long, open the *MQTT* settings in the app and save them once more.
Only your home tells the lock what to do; what other devices or programs that sign
in to your home send to it goes nowhere.

What the lock and your home say to each other is not encrypted, because the lock
cannot do that. Whoever is in your network can read it. Keep guests in a network
of their own.

## A lock or an Opener with a bridge

In the Nuki app, in the settings of the bridge, switch on the *HTTP API*. The app
shows an address and a token there.

```yaml
# secrets.yaml
nuki_bridge: "the token from the app"
front_door: "4711"
```

```yaml
nuki:
  bridges:
    - host: 192.0.2.30
      token: !secret nuki_bridge
```

`port` stands next to `host` if the app shows another one than 8080. The bridge
tells your home of a change at once, at a port that is free. If there is a
firewall on your hub, say which one it is to be with `listen_port` next to
`bridges`.

A bridge does not say who was at the door.

## A code, and names

```yaml
nuki:
  code: !secret front_door
  people:
    40001: Ada
    40002: Can
```

- With a `code` of 4 to 12 digits the page asks for it before it unlocks the
  door, and a rule needs it in `code`. Nobody needs it for locking. After
  five wrong ones in a row your home takes none for five minutes. If there is a
  mistake in this section, or in `secrets.yaml`, your home goes on with the code
  from before, if it can still read that. If it cannot, nobody unlocks the door
  from your home until you have corrected it.
- `people` are the names behind the numbers that the lock has for each of you.
  When somebody has used the lock, the number is in the attribute
  `last_action_user`.

## Rules

The door is locked at ten, and your home writes to you when it stays open:

```yaml
automation:
  - alias: Good night
    triggers:
      - trigger: time
        at: "22:00:00"
    actions:
      - action: lock.lock
        target:
          entity_id: lock.front_door
  - alias: The door is open
    triggers:
      - trigger: state
        entity_id: binary_sensor.front_door
        to: "on"
        for:
          minutes: 5
    actions:
      - action: notify.family
        data:
          message: The front door is open
```

`nuki.lock_n_go` unlocks the door, waits and locks it again, for whoever leaves;
with `unlatch: true` it pulls the latch as well. `nuki.set_continuous_mode` with
`enable: true` has an Opener open whenever somebody rings.

## What you see

| The lock is | That means |
| ----------- | ---------- |
| locked, unlocked, open | The lock has said so. One that has lost its power is shown as before for up to eight minutes. |
| jammed | It could not turn. Look at the door. |
| unknown | The lock itself does not know, or has just come back and has not said it yet. |
| not available | Your home does not hear the lock. Nobody knows how the door is. |

When you want something of the lock and it is not done, or nobody knows whether it
is, your home says so, and does not try it later: a door does not move when nobody
expects it any more. What you want counts for ten seconds. If it is on its way when
the lock loses its Wi-Fi, your home gives it up after about twenty.
