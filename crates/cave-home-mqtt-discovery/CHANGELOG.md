# What changes for a home with devices that introduce themselves

## Not released yet

- Your home knows each thing by the place at which it introduced itself, also after
  a restart. If another device says that it is the same one, it is left out, and
  the log names both places. **After the update** your home does not know these
  places yet: it learns each of them from the first announcement. How a device can
  move is in [the guide](../../docs/devices/mqtt.md#a-device-that-has-moved).
- Your hub takes at most a second to read one message, however many parts of a
  device it is for. What is quick to read is always read. If a part of a device is
  left out for that reason, the log names the device.
- All that devices say about themselves takes about 64 megabytes of memory at
  most, and a quarter of that for one device. That is enough for thousands of
  things. A device there is no room for is left out, and the log names it once.
  What your home knows from before has twice that room, so that it comes back.
- Scenes that a device or a bridge keeps, and lawn mowers, are in your home. A mower
  that cannot be reached is not started later.
- A day, a time of day, or both, can be set on a device that has one.
