# Setups that real boxes have described

What a box from Somfy says about its devices, recorded and made anonymous by the
people of Home Assistant:
[`tests/components/overkiz/fixtures/setup`](https://github.com/home-assistant/core/tree/2026.12.3/tests/components/overkiz/fixtures/setup)
in `home-assistant/core`, release 2026.12.3, Apache License 2.0.

Changed for this repository: of each file there is one device of every kind, and
only the fields that `cave-home-cover` reads. The files that begin with `local_`
are answers of the local API that this crate speaks with; the others come from the
cloud of Somfy and have kinds of motors that no local file has.

`expected.json` is what Home Assistant shows of these devices, from its snapshot
[`test_cover.ambr`](https://github.com/home-assistant/core/blob/2026.12.3/tests/components/overkiz/snapshots/test_cover.ambr),
and `orders.json` which command each of them gets for a service, from the tables in
[`test_cover.py`](https://github.com/home-assistant/core/blob/2026.12.3/tests/components/overkiz/test_cover.py).
