# SPDX-License-Identifier: Apache-2.0
# A Debian that starts with systemd, as a Raspberry Pi or a small PC does, with
# one person who may use sudo. The images of Debian for docker forbid that an
# installation starts something (policy-rc.d), a real Debian does not. Nothing of
# cave-home is in it.
ARG DEBIAN
FROM ${DEBIAN}
RUN apt-get update \
 && apt-get install -y --no-install-recommends systemd systemd-sysv libnss-systemd dbus sudo curl iproute2 nano \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --shell /bin/bash anna \
 && echo 'anna ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/anna \
 && rm -f /usr/sbin/policy-rc.d \
 && systemctl mask systemd-modules-load.service
STOPSIGNAL SIGRTMIN+3
