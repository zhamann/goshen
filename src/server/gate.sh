#!/usr/bin/env bash
set -euo pipefail

name=$1
folder=$(dirname "$0")
mapfile -d $'\x1f' -t request < <(printf '%s' "$2")

refuse() {
  echo "This key can only deploy $name, and $*." >&2
  exit 1
}

check_lines() {
  local line
  while IFS= read -r line; do
    [[ -z $line || $line =~ ^($2)$ ]] || refuse "\"$line\" isn't something it can send"
  done <<< "$1"
}

host='[a-z0-9-]+(\.[a-z0-9-]+)+'
app='[a-z][a-z0-9-]*'
served="(postgres|mysql|redis)(\.$app)?"
database="($served|sqlite|storage)"
version='[0-9]+(\.[0-9]+)*'

case ${request[0]:-} in
  inspect)
    exec bash "$folder/inspect" "$name"
    ;;
  release)
    [[ ${#request[@]} == 12 ]] || refuse 'this request is from another version of Goshen. Run goshen connect again'
    [[ ${request[1]} =~ ^($host)?$ ]] || refuse "the domain isn't one"
    [[ -n ${request[1]}${request[4]}${request[10]} ]] || refuse 'there is nothing to run'
    [[ ${request[2]} =~ ^[0-9]*$ ]] || refuse "the port isn't a number"
    check_lines "${request[4]}" "$database $version $version"
    check_lines "${request[5]}" "$database $version keep"
    [[ ${request[6]} =~ ^($host( $host)*)?$ ]] || refuse "the redirects aren't domains"
    check_lines "${request[8]}" '[A-Za-z_][A-Za-z0-9_]*=.*'
    [[ ${request[9]} =~ ^((/[A-Za-z0-9._-]+)+)?$ ]] || refuse "storage isn't a folder"
    check_lines "${request[10]}" "$app .+"
    check_lines "${request[11]}" "$served $app"
    GOSHEN_KEY_DEPLOY=true exec bash "$folder/release" "$name" "${request[@]:1}"
    ;;
  *) refuse 'nothing else' ;;
esac
