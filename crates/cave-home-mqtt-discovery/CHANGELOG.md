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
