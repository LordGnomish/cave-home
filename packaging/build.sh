#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Builds cave-home_<version>_<arch>.deb, on a developer's computer and in CI,
# for both processors from either.
#
#   packaging/build.sh [options]
#
#   --arch arm64|amd64   for which processor (this computer's unless you say)
#   --version <version>  the version of the package (that of Cargo.toml unless
#                        you say)
#   --program <file>     pack this program, which was built for this computer,
#                        instead of building one; the time is in the version
#   --out <folder>       where to put the package (target/packages unless you
#                        say)
#
# Needs rustup, python3 with venv, git and dpkg-deb. The package is put
# together with dpkg-deb: its content is a handful of files, and cargo-deb
# would be one more tool to build and trust for them.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
cd "$here/.."

# The oldest glibc among the systems the package is for: Debian 12 and the
# Raspberry Pi OS made from it. Debian 13 has 2.41.
glibc=2.36

fail() { echo "build.sh: $*" >&2; exit 1; }

arch='' version='' program='' out=target/packages
while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || fail "$1 needs a value"
    case $1 in
        --arch) arch=$2 ;;
        --version) version=$2 ;;
        --program) program=$2 ;;
        --out) out=$2 ;;
        *) fail "unknown option $1" ;;
    esac
    shift 2
done

[ -n "$arch" ] || case $(uname -m) in
    x86_64) arch=amd64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *) fail "say with --arch for which processor" ;;
esac
case $arch in
    amd64) target=x86_64-unknown-linux-gnu machine=3e ;;
    arm64) target=aarch64-unknown-linux-gnu machine=b7 ;;
    *) fail "there is no package for $arch" ;;
esac

# In a Debian version, what comes before the final one follows a `~`.
if [ -z "$version" ]; then
    version=$("$here/version.sh")
    # apt installs nothing if the version is the one that is there, and a
    # program somebody has just built is another one each time.
    [ -z "$program" ] || version=$version+local.$(date -u +%Y%m%d%H%M%S)
fi
[[ $version =~ ^[0-9][0-9A-Za-z.+~]*$ ]] || fail "$version is no version of a package"

built=no
if [ -z "$program" ]; then
    built=yes
    tools=target/packaging-tools
    if ! cmp --silent "$here/build-tools.txt" "$tools/installed.txt"; then
        rm -rf "$tools"
        python3 -m venv "$tools"
        "$tools/bin/pip" install --quiet --disable-pip-version-check --require-hashes \
            --only-binary :all: -r "$here/build-tools.txt"
        cp "$here/build-tools.txt" "$tools/installed.txt"
    fi
    rustup target add "$target"
    sha=$(git rev-parse --short=12 HEAD)
    [ -z "$(git status --porcelain --untracked-files=no)" ] || sha=$sha-changed
    PATH=$PWD/$tools/bin:$PATH CAVE_HOME_GIT_SHA=$sha CARGO_PROFILE_RELEASE_STRIP=symbols \
        CARGO_TARGET_DIR=$PWD/target/packaging \
        cargo zigbuild --release --package cave-home-binary --bin cave-home \
        --target "$target.$glibc"
    program=target/packaging/$target/release/cave-home
fi

# What the program says about itself, before it is packed.
[ "$(od -An -tx1 -j18 -N1 "$program" | tr -d ' ')" = "$machine" ] \
    || fail "$program is not for $arch"
needs=$(LC_ALL=C grep -aoE 'GLIBC_2\.[0-9]+' "$program" | sed 's/GLIBC_//' | sort -Vu | tail -n 1)
[ -n "$needs" ] || fail "$program does not say which glibc it needs"
# One that was built on a computer is for that computer: the package says which
# glibc it needs.
[ "$built" = no ] || [ "$(printf '%s\n' "$needs" "$glibc" | sort -V | tail -n 1)" = "$glibc" ] \
    || fail "$program needs glibc $needs, and the oldest system has $glibc"

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
put() { mkdir -p "$root/$(dirname "$3")" && install -m "$1" "$2" "$root/$3"; }
put 755 "$program" usr/bin/cave-home
put 644 "$here/deb/cave-home.service" usr/lib/systemd/system/cave-home.service
put 644 "$here/deb/cave-home.sysusers" usr/lib/sysusers.d/cave-home.conf
put 644 "$here/deb/settings" usr/share/cave-home/settings
for script in postinst prerm postrm; do
    put 755 "$here/deb/$script" "DEBIAN/$script"
done
mkdir -p "$root/usr/share/doc/cave-home"
python3 "$here/notices.py" "$target" > "$root/usr/share/doc/cave-home/copyright"
chmod 644 "$root/usr/share/doc/cave-home/copyright"
cat > "$root/DEBIAN/control" <<CONTROL
Package: cave-home
Version: $version
Architecture: $arch
Maintainer: The cave-home Authors
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= $needs), systemd (>= 252)
Section: net
Priority: optional
Homepage: https://github.com/LordGnomish/cave-home
Description: hub for a smart home, without a cloud
 Your devices connect to it and it follows the rules you write for them, on
 a computer of your own. It starts with the computer and keeps the home in
 /var/lib/cave-home.
CONTROL
find "$root" -type d -exec chmod 755 {} +

# The time of the commit, so that the same files make the same package.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
mkdir -p "$out"
# GitHub allows no `~` in the names of the files of a release.
package=$out/cave-home_${version//\~/-}_$arch.deb
# xz: every dpkg reads it.
dpkg-deb -Zxz --root-owner-group --build "$root" "$package" >/dev/null
echo "$package"
