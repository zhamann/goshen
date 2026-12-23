#!/usr/bin/env bash
set -euo pipefail

root=/var/lib/goshen
image=caddy:2.11.9-alpine

if command -v cloud-init > /dev/null; then cloud-init status --wait > /dev/null || true; fi

packages=()
command -v docker > /dev/null || packages+=(docker.io)
docker buildx version > /dev/null 2>&1 || packages+=(docker-buildx)
command -v curl > /dev/null || packages+=(curl)
if [[ ${#packages[@]} -gt 0 ]]; then
  echo "==> Installing ${packages[*]}"
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends -o DPkg::Lock::Timeout=300 ca-certificates "${packages[@]}" > /dev/null
fi

echo '==> Starting the proxy'
install -d -m 700 "$root"
install -d "$root/proxy/sites"
echo 'import sites/*.caddy' > "$root/proxy/Caddyfile"
docker pull --quiet "$image" > /dev/null
docker rm --force goshen-proxy > /dev/null 2>&1 || true
docker create --name goshen-proxy --restart unless-stopped \
  --publish 80:80 --publish 443:443 --publish 443:443/udp \
  --volume "$root/proxy:/etc/caddy:ro" --volume goshen-proxy-data:/data \
  --log-opt max-size=10m --log-opt max-file=3 "$image" > /dev/null
docker network ls --quiet --filter label=goshen.app | while read -r network; do
  docker network connect "$network" goshen-proxy
done
docker start goshen-proxy > /dev/null
