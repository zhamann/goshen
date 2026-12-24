create_proxy() {
  local container=$1 image=$2
  docker create --name "$container" --restart unless-stopped \
    --publish 80:80 --publish 443:443 --publish 443:443/udp \
    --volume "$root/proxy:/etc/caddy:ro" --volume goshen-proxy-data:/data \
    --log-opt max-size=10m --log-opt max-file=3 "$image" > /dev/null
  docker network ls --quiet --filter label=goshen.app | while read -r network; do
    docker network connect "$network" "$container"
  done
}
