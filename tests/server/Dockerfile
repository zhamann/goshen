ARG UBUNTU=24.04
FROM ubuntu:$UBUNTU
RUN apt-get update -qq \
  && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
    ca-certificates dbus iproute2 openssh-server sudo systemd systemd-sysv \
  && useradd --create-home --shell /bin/bash admin \
  && echo 'admin ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/admin \
  && rm -f /usr/sbin/policy-rc.d \
  && systemctl enable ssh
COPY daemon.json /etc/docker/daemon.json
VOLUME ["/var/lib/containerd", "/var/lib/docker"]
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
