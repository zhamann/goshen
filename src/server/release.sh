domain=$2
port=$3
migrate=$4
databases=$5
removals=$6
redirects=$7
dockerfile=$8
build=$9
storage=${10}
workers=${11}
links=${12}

network=goshen-$name
release=$(date -u +%Y%m%d%H%M%S)
image=goshen/$name:$release
container=goshen-$name-$release
work=''
paused=()

step() { printf '==> %s\n' "$*"; }

fail() {
  printf '\n%s\n' "$*" >&2
  if [[ -n $(live_release) ]]; then echo "$name's live version stays as it was." >&2; fi
  exit 1
}

remove_leftovers() {
  local live candidate tag leftovers=()
  live=$(live_release)
  while read -r candidate; do
    is_part_of "$candidate" "$live" || leftovers+=("$candidate")
  done < <(released_containers)
  if [[ ${#leftovers[@]} -gt 0 ]]; then
    docker stop "${leftovers[@]}" > /dev/null
    docker rm "${leftovers[@]}" > /dev/null
  fi
  while read -r tag; do
    [[ $tag != "$live" ]] || continue
    docker image rm "goshen/$name:$tag" > /dev/null
  done < <(docker image ls --filter "reference=goshen/$name" --format '{{.Tag}}')
}

clean_up() {
  [[ -z $work ]] || rm -rf "$work"
  remove_leftovers
  leave_unlinked
  if [[ ${#paused[@]} -gt 0 && $previous == "$(live_release)" ]]; then docker start "${paused[@]}" > /dev/null; fi
}

wants() { grep -q "^$1 " <<< "$databases"; }

exec 9> "$root/deploy.lock"
flock --nonblock 9 || {
  step 'Waiting for another deploy to finish'
  flock --timeout 900 9 || {
    echo 'Another deploy is still running on this server. Try again when it finishes.' >&2
    exit 1
  }
}
trap clean_up EXIT
remove_leftovers

previous=$(live_release)
mapfile -t live < <(live_containers)
for database in $(live_databases); do
  if wants "$database"; then continue; fi
  clients=$(apps_using "$database" | paste -sd' ')
  [[ -z $clients ]] || fail "$name's $database is also used by $clients, so it has to stay."
  grep -q "^$database " <<< "$removals" ||
    fail "$name now uses $database, which this deploy would remove. Run goshen deploy again to decide what happens to its data."
done
while read -r database app <&3; do
  [[ -z $database ]] || check_link "$database" "$app"
done 3<<< "$links"

for host in $domain $redirects; do
  for other in "$root"/proxy/sites/*.caddy; do
    [[ -f $other && $other != "$site" ]] || continue
    if grep -qxF "$host {" "$other"; then fail "$host already belongs to $(basename "$other" .caddy) on this server."; fi
  done
done

step 'Sending the app'
work=$(mktemp -d "$root/release.XXXXXX")
sent=$work/sent
mkdir "$sent"
tar --extract --touch --no-same-owner --directory "$sent"
[[ -f $sent/complete ]] || fail "The app didn't arrive in full."
kept_variables=$root/apps/$name/variables
variables=$sent/variables
if [[ ! -e $variables && ! -L $variables ]]; then
  variables=$kept_variables
  if [[ -s $variables ]]; then step 'Keeping the variables from the last deploy'; fi
elif [[ -n ${GOSHEN_KEY_DEPLOY:-} ]]; then
  fail "A deploy key can't change $name's variables. Run goshen deploy from your computer to do that."
fi

if [[ -n $dockerfile ]]; then
  source=$(realpath "$sent")/source
  for file in "$dockerfile" "$dockerfile.dockerignore" .dockerignore; do
    [[ $(realpath --canonicalize-missing "$source/$file") == "$source"/* ]] ||
      fail "$file links to something outside the app."
  done
  step 'Building'
  build_arguments=()
  while IFS= read -r setting; do
    [[ -z $setting ]] || build_arguments+=(--build-arg "$setting")
  done <<< "$build"
  docker build --progress plain "${build_arguments[@]}" --tag "$image" --file "$source/$dockerfile" "$source" || fail "The build failed."
fi

if [[ -n $domain && -z $port ]]; then
  mapfile -t exposed < <(docker image inspect --format '{{json .Config}}' "$image" |
    grep -o '"ExposedPorts":{[^}]*}' | grep -oE '[0-9]+/tcp' | cut -d/ -f1)
  case ${#exposed[@]} in
    0) port=3000 ;;
    1) port=${exposed[0]} ;;
    *) fail "The Dockerfile exposes several ports: ${exposed[*]}. Set port under [web] in goshen.toml to the one that serves the site." ;;
  esac
fi

docker network inspect "$network" > /dev/null 2>&1 ||
  docker network create --label "goshen.app=$name" "$network" > /dev/null
[[ $(docker inspect --format '{{json .NetworkSettings.Networks}}' goshen-proxy) == *"\"$network\":"* ]] ||
  docker network connect "$network" goshen-proxy

while read -r database version series <&3; do
  case $database in
    '') ;;
    sqlite | storage)
      prepare_folder "$database" "$series"
      if [[ ${#live[@]} -gt 0 && ${#paused[@]} == 0 ]]; then
        paused=("${live[@]}")
        docker stop "${paused[@]}" > /dev/null
      fi
      ;;
    *) start_database "$database" "$version" "$series" ;;
  esac
done 3<<< "$databases"
while read -r database app <&3; do
  [[ -z $database ]] || join_shared "$database" "$app"
done 3<<< "$links"

run_app() (
  docker=$(command -v docker)
  arguments=()
  if [[ -f $variables ]]; then
    while IFS= read -r -d '' variable; do
      export "${variable?}"
      arguments+=(--env "${variable%%=*}")
    done < "$variables"
  fi
  while read -r database _ series; do
    [[ -z $database ]] || connect_database "$database" "$series"
  done <<< "$databases"
  while read -r database app; do
    [[ -z $database ]] || connect_shared "$database" "$app"
  done <<< "$links"
  [[ -z $port ]] || arguments+=(--env "PORT=$port")
  "$docker" run --network "$network" --security-opt no-new-privileges "${arguments[@]}" "$@"
)

database_names=$(cut -d' ' -f1 <<< "$databases" | paste -sd' ')
link_names=$(tr ' ' '=' <<< "$links" | paste -sd' ')
start() {
  local container=$1 role=$2
  shift 2
  run_app --detach --init --name "$container" --restart unless-stopped \
    --label "goshen.app=$name" --label "goshen.role=$role" --label "goshen.domain=$domain" \
    --label "goshen.databases=$database_names" --label "goshen.links=$link_names" \
    --log-opt max-size=10m --log-opt max-file=3 "$@" > /dev/null
}

has_stopped() {
  local running restarts
  read -r running restarts < <(docker inspect --format '{{.State.Running}} {{.RestartCount}}' "$1")
  [[ $running != true || $restarts != 0 ]]
}

fail_with_output() {
  echo "==> The app's last output"
  docker logs --tail 30 "$1" 2>&1
  fail "$2"
}

start_website() {
  local address status='' deadline=$((SECONDS + 60))
  start "$container" web "$image" || fail "$name couldn't start."
  address=$(docker inspect --format '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")
  while true; do
    if has_stopped "$container"; then fail_with_output "$container" "$name stopped right after it started."; fi
    status=$(curl --silent --output /dev/null --max-time 5 --write-out '%{http_code}' \
      --header "Host: $domain" "http://$address:$port/") || status=000
    if [[ $status != 000 && $status -lt 500 ]]; then return; fi
    if ((SECONDS >= deadline)); then
      [[ $status == 000 ]] ||
        fail_with_output "$container" "$name kept answering with an error ($status)."
      fail_with_output "$container" "Nothing answered on port $port. The app needs to listen on 0.0.0.0, on the port in PORT. If it uses its own port, set port under [web] in goshen.toml."
    fi
    sleep 1
  done
}

start_workers() {
  local worker command
  while read -r worker command <&3; do
    start "$container-$worker" worker --no-healthcheck --env TINI_KILL_PROCESS_GROUP=1 \
      --entrypoint sh "$image" -c "trap : TERM; $command" ||
      fail "The $worker worker couldn't start."
  done 3<<< "$workers"
  sleep 5
  while read -r worker _ <&3; do
    if has_stopped "$container-$worker"; then
      fail_with_output "$container-$worker" "The $worker worker stopped right after it started."
    fi
  done 3<<< "$workers"
}

if [[ -n $migrate ]]; then
  step 'Migrating'
  run_app --rm --entrypoint sh "$image" -c "$migrate" || fail "The migration failed."
fi

step 'Starting'
if [[ -n $domain ]]; then start_website; fi
if [[ -n $workers ]]; then start_workers; fi

step 'Going live'
[[ ! -f $site ]] || cp "$site" "$work/previous"
if [[ -n $domain ]]; then
  printf '%s {\n\treverse_proxy %s:%s\n}\n' "$domain" "$container" "$port" > "$work/site"
else
  echo "# $container has no website" > "$work/site"
fi
for host in $redirects; do
  printf '%s {\n\tredir https://%s{uri} permanent\n}\n' "$host" "$domain"
done >> "$work/site"
mv "$work/site" "$site"
if ! docker exec goshen-proxy caddy reload --config /etc/caddy/Caddyfile > "$work/reload" 2>&1; then
  cat "$work/reload" >&2
  if [[ -f $work/previous ]]; then mv "$work/previous" "$site"; else rm "$site"; fi
  fail "The proxy wouldn't take the new version."
fi
if [[ $variables != "$kept_variables" ]]; then
  install -d -m 700 "$root/apps/$name"
  install -m 600 "$variables" "$kept_variables"
fi
remove_leftovers
for database in $(containers database); do
  wants "$(label "$database" engine)" || {
    docker stop "$database" > /dev/null
    docker rm "$database" > /dev/null
  }
done
while read -r database series fate <&3; do
  if [[ $fate == delete ]]; then delete_data "$database" "$series"; fi
done 3<<< "$removals"
docker builder prune --force --filter until=168h > /dev/null
