#!/usr/bin/env bash
set -euo pipefail

name=$1
root=/var/lib/goshen
site=$root/proxy/sites/$name.caddy

live_release() {
  if [[ -f $site ]]; then sed -n "/.*goshen-$name-\([0-9]\{14\}\).*/{s//\1/p;q}" "$site"; fi
}

is_part_of() { [[ -n $2 && ($1 == "goshen-$name-$2" || $1 == "goshen-$name-$2-"*) ]]; }

label() { docker container inspect --format "{{index .Config.Labels \"goshen.$2\"}}" "$1"; }

containers() { docker ps --all --filter "label=goshen.app=$name" --filter "label=goshen.role=$1" --format '{{.Names}}'; }

released_containers() {
  containers web
  containers worker
}

live_containers() {
  local release container
  release=$(live_release)
  released_containers | while read -r container; do
    if is_part_of "$container" "$release"; then echo "$container"; fi
  done
}

