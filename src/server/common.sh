#!/usr/bin/env bash
set -euo pipefail

name=$1
root=/var/lib/goshen
site=$root/proxy/sites/$name.caddy

routed_container() {
  if [[ -f $site ]]; then sed -n 's/^\treverse_proxy \(.*\):[0-9]*$/\1/p' "$site"; fi
}

label() { docker container inspect --format "{{index .Config.Labels \"goshen.$2\"}}" "$1"; }

containers() { docker ps --all --filter "label=goshen.app=$name" --filter "label=goshen.role=$1" --format '{{.Names}}'; }

