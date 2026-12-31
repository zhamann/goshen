fate=$2
server=$3
published_image=$4
network=goshen-$name
kept=$root/apps/$name
removed=("Its containers, network and images")
left=()

remove_certificate() {
  if ! grep -qsxF "$1 {" "$root"/proxy/sites/*.caddy; then
    docker exec goshen-proxy sh -c 'rm -rf /data/caddy/certificates/*/"$1"' sh "$1"
  fi
}

remove_unused_image() {
  [[ -n $(docker ps --all --quiet --filter "ancestor=$1") ]] || docker image rm "$1" > /dev/null 2>&1 || true
}

take_turn

for database in $(containers database); do
  clients=$(apps_using "$(label "$database" engine)" | paste -sd' ')
  [[ -z $clients ]] || stop "$clients uses one of $name's databases. Nothing was changed."
done

step "Taking $name offline"
if [[ -f $site ]]; then
  mapfile -t domains < <(sed -n 's/^\([a-z0-9.-]\{1,\}\) {$/\1/p' "$site")
  mv "$site" "$site.deleted"
  if ! docker exec goshen-proxy caddy reload --config /etc/caddy/Caddyfile > /dev/null 2>&1; then
    mv "$site.deleted" "$site"
    stop "The proxy wouldn't let $name go. Nothing was changed. Run goshen init to check the server, then try again."
  fi
  rm "$site.deleted"
  for domain in "${domains[@]}"; do remove_certificate "$domain"; done
  if [[ ${#domains[@]} -gt 0 ]]; then
    removed+=("The HTTPS certificates and keys for ${domains[*]}")
    left+=(
      "The DNS records for ${domains[*]}"
      'Any login rules or other settings in front of the site, such as in Cloudflare'
    )
  fi
fi
remove_leftovers
leave_unlinked
for database in $(containers database); do
  image=$(docker container inspect --format '{{.Config.Image}}' "$database")
  remove_containers "$database"
  remove_unused_image "$image"
done
if docker network inspect "$network" > /dev/null 2>&1; then
  docker network disconnect "$network" goshen-proxy > /dev/null 2>&1 || true
  docker network rm "$network" > /dev/null
fi

if [[ -d $kept/github ]]; then
  keys=$(getent passwd "${SUDO_USER:-root}" | cut -d: -f6)/.ssh/authorized_keys
  if [[ -f $keys ]]; then sed --in-place --follow-symlinks "/ goshen-deploy-$name\$/d" "$keys"; fi
  rm -r "$kept/github"
  removed+=("Its access from GitHub, so the deploy key no longer works")
  left+=("Its workflow in .github/workflows, and the repo's secret on GitHub that starts with GOSHEN_DEPLOY_KEY")
fi

if [[ -d $kept/backups ]]; then
  bucket=$(head -n 1 "$kept/backups/settings")
  systemctl disable --quiet --now "goshen-backup@$name.timer"
  systemctl stop "goshen-backup@$name.service"
  systemctl clean --what=state "goshen-backup@$name.timer"
  rm -r "$kept/backups"
  removed+=("Its nightly backup, and the server's copy of the bucket's key")
  left+=("The copies in $bucket/$name. Its backups have stopped, but Goshen never deletes a copy. Lock and lifecycle rules on the bucket may cover that folder too")
fi

if [[ $fate == delete ]]; then
  step 'Deleting its data'
  docker volume ls --quiet --filter "label=goshen.app=$name" | while read -r volume; do
    docker volume rm "$volume" > /dev/null
  done
  rm -rf "$kept"
  [[ -z $published_image ]] || remove_unused_image "$published_image"
  removed+=("Its data and variables")
fi

printf '\n%s is off %s. Goshen removed:\n' "$name" "$server"
printf '  - %s\n' "${removed[@]}"
if [[ $fate == keep ]]; then
  printf "\nIts data and variables are still on the server. Run goshen deploy to bring it back.\n"
fi
if [[ ${#left[@]} -gt 0 ]]; then
  printf "\nIf you're done with %s, these are left for you to remove:\n" "$name"
  printf '  - %s\n' "${left[@]}"
fi
