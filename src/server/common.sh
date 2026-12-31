#!/usr/bin/env bash
set -euo pipefail

name=$1
root=/var/lib/goshen
site=$root/proxy/sites/$name.caddy

step() { printf '==> %s\n' "$*"; }

stop() {
  echo "$*" >&2
  exit 1
}

take_turn() {
  exec 9> "$root/deploy.lock"
  flock --nonblock 9 || {
    step 'Waiting for another deploy or backup to finish'
    flock --timeout 900 9 ||
      stop 'Another deploy or backup is still running on this server. Try again when it finishes.'
  }
}

live_release() {
  if [[ -f $site ]]; then sed -n "/.*goshen-$name-\([0-9]\{14\}\).*/{s//\1/p;q}" "$site"; fi
}

is_part_of() { [[ -n $2 && ($1 == "goshen-$name-$2" || $1 == "goshen-$name-$2-"*) ]]; }

label() { docker container inspect --format "{{index .Config.Labels \"goshen.$2\"}}" "$1"; }

containers() { docker ps --all --filter "label=goshen.app=$name" --filter "label=goshen.role=$1" --format '{{.Names}}'; }

remove_containers() {
  docker stop "$@" > /dev/null
  docker rm "$@" > /dev/null
}

released_containers() {
  containers web
  containers worker
}

engine_of() { echo "${1%%.*}"; }

volume_of() { echo "goshen-$name-$1-$2"; }

password_file() { echo "$root/apps/$1/$2-$3.password"; }

live_containers() {
  local release container
  release=$(live_release)
  released_containers | while read -r container; do
    if is_part_of "$container" "$release"; then echo "$container"; fi
  done
}

live_label() {
  local live
  mapfile -t live < <(live_containers)
  if [[ ${#live[@]} -gt 0 ]]; then label "${live[0]}" "$1"; fi
}

live_databases() {
  local container
  if [[ -n $(live_containers) ]]; then
    live_label databases | tr ' ' '\n'
  elif [[ -n $(live_release) ]]; then
    for container in $(containers database); do label "$container" engine; done
  fi
}

shared_container() { echo "goshen-$2-$(engine_of "$1")"; }

apps_using() {
  local app links link
  docker ps --all --filter label=goshen.links --format '{{.Label "goshen.app"}} {{.Label "goshen.links"}}' |
    while read -r app links; do
      for link in $links; do
        if [[ $(engine_of "${link%=*}") == "$1" && ${link#*=} == "$name" ]]; then echo "$app"; fi
      done
    done | sort -u
}

