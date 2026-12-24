fate=$2
network=goshen-$name
kept=$root/apps/$name

stop() {
  echo "$*" >&2
  exit 1
}

take_turn

for database in $(containers database); do
  clients=$(apps_using "$(label "$database" engine)" | paste -sd' ')
  [[ -z $clients ]] || stop "$clients uses one of $name's databases. Nothing was changed."
done

step "Taking $name offline"
if [[ -f $site ]]; then
  mv "$site" "$site.deleted"
  if ! docker exec goshen-proxy caddy reload --config /etc/caddy/Caddyfile > /dev/null 2>&1; then
    mv "$site.deleted" "$site"
    stop "The proxy wouldn't let $name go. Nothing was changed. Run goshen init to check the server, then try again."
  fi
  rm "$site.deleted"
fi
remove_leftovers
leave_unlinked
for database in $(containers database); do
  docker stop "$database" > /dev/null
  docker rm "$database" > /dev/null
done
if docker network inspect "$network" > /dev/null 2>&1; then
  docker network disconnect "$network" goshen-proxy > /dev/null 2>&1 || true
  docker network rm "$network" > /dev/null
fi

if [[ -d $kept/github ]]; then
  keys=$(getent passwd "${SUDO_USER:-root}" | cut -d: -f6)/.ssh/authorized_keys
  if [[ -f $keys ]]; then sed --in-place --follow-symlinks "/ goshen-deploy-$name\$/d" "$keys"; fi
  rm -r "$kept/github"
  echo "$name's deploy key no longer works. Delete its workflow and its GOSHEN_DEPLOY_KEY secret from GitHub too."
fi

if [[ -d $kept/backups ]]; then
  systemctl disable --quiet --now "goshen-backup@$name.timer"
  systemctl stop "goshen-backup@$name.service"
  rm -r "$kept/backups"
fi

if [[ $fate == delete ]]; then
  step 'Deleting its data'
  docker volume ls --quiet --filter "label=goshen.app=$name" | while read -r volume; do
    docker volume rm "$volume" > /dev/null
  done
  rm -rf "$kept"
fi
