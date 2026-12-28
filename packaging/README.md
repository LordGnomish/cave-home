# The package for Debian

For the household there is [`docs/install.md`](../docs/install.md). This page
is for whoever builds the package.

Supported is Linux 7.1 or newer on Debian 14 or newer, from the class of a
Raspberry Pi 5 on. Below that the package may work, without a promise: no line
is written for an older system
([ADR-043](../docs/adr/ADR-043-package-systems-and-updates.md)).

```sh
packaging/build.sh --arch arm64     # target/packages/cave-home_<version>_arm64.deb
packaging/build.sh --arch amd64
packaging/build.sh --program target/release/cave-home    # what cargo has built here
packaging/build.sh --arch amd64 --version 0.0.0~older    # one to update from
packaging/trial/machine.sh target/packages/cave-home_0.0.0-older_amd64.deb \
                           target/packages/cave-home_0.0.0_amd64.deb
```

| File | What it is |
| --- | --- |
| `build.sh` | builds the program and packs it, for both processors from either |
| `build-tools.txt` | the tools it installs for that, with their checksums |
| `version.sh` | the version of the package, and whether a tag fits it |
| `notices.py` | the licences of everything that is in the program, printed into the package |
| `sources.py` | holds the list of what is from others against our files, and the licences of all crates against those that are allowed; CI runs it |
| `third-party/` | that list, `sources.toml`, and the licences and notices it names |
| `licences/` | the texts of the crates that come without one: that of bech32 is at the head of its `src/lib.rs`, that of cookie-factory in [its repository](https://github.com/rust-bakery/cookie-factory/blob/d36b805dbd7dd65f2df947235c5bcc573afe2c76/LICENSES/MIT.txt) |
| `deb/` | the systemd unit, the user, the settings and the scripts of the package |
| `trial/machine.sh` | tries the package in a clean Debian 14 with its own Linux, a virtual machine (needs qemu), with a phone and two imitated devices with Tasmota. This trial decides |
| `trial/run.sh` | the same steps in a container of Debian 13 (needs docker), which decides nothing |
| `trial/debian14.sh` | that virtual machine, for the two scripts that use it |
| `trial/tests.sh` | runs the tests of the workspace in it (`.github/workflows/debian-14.yml`) |

- **glibc, not musl.** Both were built and compared (Rust 1.97,
  x86-64): 6.4 and 6.3 MB, the first answer after about 3 to 11 ms with either,
  and the same processor time for 8000 requests. With no difference there,
  glibc wins because it finds devices by names such as `lamp.local` through the
  name service of the system, which musl does not have, and because Debian
  keeps it up to date. zig links against glibc 2.36, because a low number costs
  nothing; `build.sh` refuses a program that needs a newer one.
- **A fixed user, not `DynamicUser`.** The home has the same owner for good, is
  in the folder where one looks for it, and a saved copy keeps its owner.
- **The settings are no conffile.** An update would stop with a question as
  soon as both sides have changed the file.
- **The start waits for the network,** because the log says which address the
  computer has. Without a network the home starts a little later.
- **The limits** in the unit are proved one by one in `trial/limits.sh`. Of
  the devices of the computer the home can open those that Zigbee sticks show
  up as (`DeviceAllow=`, `SupplementaryGroups=`) and no other. A part that needs
  another one has to open the unit for it.

Every change on main is built and tried as well. Its version has the time and the
commit in it, `0.0.0+20261223133634.a8adfbd`, so `apt install` takes it as an
update; `trial/versions.sh` proves the order.

A release: set the version in the workspace `Cargo.toml`, and push the tag
`v<version>` at once onto the commit that does it. A package of main with that
number, `0.2.0+20270101000000.abcdef0`, is higher than the release `0.2.0`: who
has it gets the next release as an update, and not this one. The workflow
`release.yml` builds and tries both packages and puts them on a draft release.
With the file `SHA256SUMS` beside a package,
`sha256sum --check --ignore-missing SHA256SUMS` compares it, and
`gh attestation verify <package> --repo LordGnomish/cave-home` says where it
was built.
