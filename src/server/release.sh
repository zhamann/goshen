domain=$2
port=$3
migrate=$4
databases=$5
removals=$6
redirects=$7
dockerfile=$8
build=$9

network=goshen-$name
release=$(date -u +%Y%m%d%H%M%S)
image=goshen/$name:$release
container=goshen-$name-$release
work=''
paused=''

step() { printf '==> %s\n' "$*"; }

fail() {
  printf '\n%s\n' "$*" >&2
  if [[ -n $(routed_container) ]]; then echo "$name's live version stays as it was." >&2; fi
  exit 1
}

remove_unrouted() {
  local routed candidate tag
  routed=$(routed_container)
  while read -r candidate; do
    [[ $candidate != "$routed" ]] || continue
    docker stop "$candidate" > /dev/null
    docker rm "$candidate" > /dev/null
  done < <(containers web)
  while read -r tag; do
    [[ goshen-$name-$tag != "$routed" ]] || continue
    docker image rm "goshen/$name:$tag" > /dev/null
  done < <(docker image ls --filter "reference=goshen/$name" --format '{{.Tag}}')
}

clean_up() {
  [[ -z $work ]] || rm -rf "$work"
  remove_unrouted
  if [[ -n $paused && $paused == "$(routed_container)" ]]; then docker start "$paused" > /dev/null; fi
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
remove_unrouted

previous=$(routed_container)
if [[ -n $previous ]]; then
  for engine in $(label "$previous" databases); do
    wants "$engine" || grep -q "^$engine " <<< "$removals" ||
      fail "$name now uses $engine, which this deploy would remove. Run goshen deploy again to decide what happens to its data."
  done
fi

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
source=$(realpath "$sent")/source
for file in "$dockerfile" "$dockerfile.dockerignore" .dockerignore; do
  [[ $(realpath --canonicalize-missing "$source/$file") == "$source"/* ]] ||
    fail "$file links to something outside the app."
done
kept_variables=$root/apps/$name/variables
variables=$sent/variables
if [[ ! -e $variables && ! -L $variables ]]; then
  variables=$kept_variables
  if [[ -s $variables ]]; then step 'Keeping the variables from the last deploy'; fi
elif [[ -n ${GOSHEN_KEY_DEPLOY:-} ]]; then
  fail "A deploy key can't change $name's variables. Run goshen deploy from your computer to do that."
fi

step 'Building'
build_arguments=()
while IFS= read -r setting; do
  [[ -z $setting ]] || build_arguments+=(--build-arg "$setting")
done <<< "$build"
docker build --progress plain "${build_arguments[@]}" --tag "$image" --file "$source/$dockerfile" "$source" || fail "The build failed."

if [[ -z $port ]]; then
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

while read -r engine version series <&3; do
  case $engine in
    '') ;;
    sqlite)
      prepare_sqlite "$series"
      if [[ -n $previous ]]; then
        paused=$previous
        docker stop "$previous" > /dev/null
      fi
      ;;
    *) start_database "$engine" "$version" "$series" ;;
  esac
done 3<<< "$databases"

run_app() (
  docker=$(command -v docker)
  arguments=()
  if [[ -f $variables ]]; then
    while IFS= read -r -d '' variable; do
      export "${variable?}"
      arguments+=(--env "${variable%%=*}")
    done < "$variables"
  fi
  while read -r engine _ series; do
    [[ -z $engine ]] || connect_database "$engine" "$series"
  done <<< "$databases"
  "$docker" run --network "$network" --security-opt no-new-privileges "${arguments[@]}" --env "PORT=$port" "$@"
)

if [[ -n $migrate ]]; then
  step 'Migrating'
  run_app --rm --entrypoint sh "$image" -c "$migrate" || fail "The migration failed."
fi

step 'Starting'
engines=$(cut -d' ' -f1 <<< "$databases" | paste -sd' ')
run_app --detach --init --name "$container" --restart unless-stopped \
  --label "goshen.app=$name" --label goshen.role=web --label "goshen.domain=$domain" \
  --label "goshen.databases=$engines" \
  --log-opt max-size=10m --log-opt max-file=3 "$image" > /dev/null || fail "$name couldn't start."

deadline=$((SECONDS + 60))
while true; do
  read -r running restarts address < <(docker inspect --format \
    '{{.State.Running}} {{.RestartCount}} {{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")
  problem=''
  if [[ $running != true || $restarts != 0 ]]; then
    problem="$name stopped right after it started."
  else
    status=$(curl --silent --output /dev/null --max-time 5 --write-out '%{http_code}' \
      --header "Host: $domain" "http://$address:$port/") || status=000
    if [[ $status != 000 && $status -lt 500 ]]; then break; fi
    if ((SECONDS >= deadline)); then
      if [[ $status == 000 ]]; then
        problem="Nothing answered on port $port. The app needs to listen on 0.0.0.0, on the port in PORT. If it uses its own port, set port under [web] in goshen.toml."
      else
        problem="$name kept answering with an error ($status)."
      fi
    fi
  fi
  if [[ -n $problem ]]; then
    echo "==> The app's last output"
    docker logs --tail 30 "$container" 2>&1
    fail "$problem"
  fi
  sleep 1
done

step 'Going live'
[[ ! -f $site ]] || cp "$site" "$work/previous"
printf '%s {\n\treverse_proxy %s:%s\n}\n' "$domain" "$container" "$port" > "$work/site"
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
remove_unrouted
for database in $(containers database); do
  wants "$(label "$database" engine)" || {
    docker stop "$database" > /dev/null
    docker rm "$database" > /dev/null
  }
done
while read -r engine series fate <&3; do
  if [[ $fate == delete ]]; then delete_data "$engine" "$series"; fi
done 3<<< "$removals"
docker builder prune --force --filter until=168h > /dev/null
