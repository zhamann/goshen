#!/usr/bin/env bash
set -euo pipefail

name=$1
public_key=$2

folder=/var/lib/goshen/apps/$name/github
install -d -m 700 "${folder%/*}" "$folder"
printf '%s' "$3" > "$folder/gate"
printf '%s' "$4" > "$folder/inspect"
printf '%s' "$5" > "$folder/release"

user=${SUDO_USER:-root}
home=$(getent passwd "$user" | cut -d: -f6)
keys=$home/.ssh/authorized_keys
if [[ ! -e $keys ]]; then
  install -d -m 700 -o "$user" -g "$(id -g "$user")" "$home/.ssh"
  install -m 600 -o "$user" -g "$(id -g "$user")" /dev/null "$keys"
fi

as_root=''
[[ $user == root ]] || as_root='sudo -n '
sed --in-place --follow-symlinks "/ goshen-deploy-$name\$/d" "$keys"
[[ -z $(tail -c 1 "$keys") ]] || echo >> "$keys"
gate="${as_root}bash $folder/gate $name \\\"\$SSH_ORIGINAL_COMMAND\\\""
echo "restrict,command=\"$gate\" $public_key goshen-deploy-$name" >> "$keys"

cut -d' ' -f1,2 /etc/ssh/ssh_host_*_key.pub
