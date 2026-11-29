# syntax=docker/dockerfile:1
FROM debian:bookworm-slim

ENV DEBIAN_FRONTEND=noninteractive

# Install minimal systemd + Docker Engine (no gnupg needed: apt supports .asc keys directly)
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      dbus \
      iproute2 \
      iptables \
      kmod \
      libpam-systemd \
      procps \
      systemd \
      systemd-sysv \
    && install -m 0755 -d /etc/apt/keyrings \
    && curl -fsSL https://download.docker.com/linux/debian/gpg -o /etc/apt/keyrings/docker.asc \
    && chmod a+r /etc/apt/keyrings/docker.asc \
    && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/debian bookworm stable" \
      > /etc/apt/sources.list.d/docker.list \
    && apt-get update && apt-get install -y --no-install-recommends \
      containerd.io \
      docker-buildx-plugin \
      docker-ce \
      docker-ce-cli \
      docker-compose-plugin \
    && systemctl enable containerd.service docker.service \
    && systemctl mask \
      systemd-networkd.service \
      systemd-networkd-wait-online.service \
      systemd-resolved.service \
      console-getty.service \
      getty@.service \
    && apt-get purge -y --auto-remove curl \
    && rm -rf /var/lib/apt/lists/* /var/cache/apt/* /usr/share/doc/* /usr/share/man/* /tmp/*

# WSL 2 configuration (empty machine-id so each imported VM generates its own on first boot)
RUN : > /etc/machine-id \
    && printf '[boot]\nsystemd=true\n\n[user]\ndefault=root\n\n[interop]\nenabled=true\nappendWindowsPath=true\n\n[network]\ngenerateResolvConf=true\n' \
      > /etc/wsl.conf \
    && printf '[oobe]\ndefaultUid = 0\ndefaultName = docklet-machine\n' \
      > /etc/wsl-distribution.conf
