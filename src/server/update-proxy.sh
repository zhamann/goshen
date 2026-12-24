image=$2
next=goshen-proxy-next

fail() {
  printf '\n%s\n' "$*" >&2
  exit 1
}

put_back() {
  docker rm --force "$next" > /dev/null 2>&1 || true
  docker start goshen-proxy > /dev/null
}

is_ready() { docker exec "$next" caddy reload --config /etc/caddy/Caddyfile > /dev/null 2>&1; }

take_turn
previous=$(docker container inspect --format '{{.Config.Image}}' goshen-proxy)
[[ $previous != "$image" ]] || exit 0

step "Updating the proxy to $image, which interrupts every site on the server for a moment"
docker pull --quiet "$image" > /dev/null || fail "Couldn't get $image."
if ! problem=$(docker run --rm --volume "$root/proxy:/etc/caddy:ro" "$image" caddy validate --config /etc/caddy/Caddyfile 2>&1); then
  fail "$problem"
fi

trap put_back EXIT
docker rm --force "$next" > /dev/null 2>&1 || true
create_proxy "$next" "$image"
docker stop --time 2 goshen-proxy > /dev/null
docker start "$next" > /dev/null
deadline=$((SECONDS + 20))
until is_ready; do
  if ((SECONDS >= deadline)); then
    docker logs --tail 30 "$next" >&2
    fail "The new proxy didn't start, so the old one is back."
  fi
  sleep 0.2
done
docker rm goshen-proxy > /dev/null
docker rename "$next" goshen-proxy
trap - EXIT
docker image rm "$previous" > /dev/null 2>&1 || true
