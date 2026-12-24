(
  # shellcheck source=/dev/null
  . /etc/os-release
  echo "system=$ID $VERSION_ID"
)

if command -v docker > /dev/null; then
  if [[ -n $(docker ps --quiet --filter 'name=^goshen-proxy$') ]]; then echo proxy=running; fi

  mapfile -t live < <(live_containers)
  if [[ ${#live[@]} -gt 0 ]]; then
    echo "domain=$(label "${live[0]}" domain)"
    for engine in $(label "${live[0]}" databases); do echo "uses=$engine"; done
  fi
  for database in $(containers database); do
    echo "database=$(label "$database" engine) $(label "$database" series)"
  done
  docker volume ls --filter "label=goshen.app=$name" \
    --format '{{.Label "goshen.engine"}} {{.Label "goshen.series"}} {{.Name}}' |
    while read -r engine series volume; do
      size=$(du --summarize --human-readable "$(docker volume inspect --format '{{.Mountpoint}}' "$volume")" | cut -f1)
      echo "volume=$engine $series $size"
    done
fi

ss -Hltnp 'sport = :80 or sport = :443' | sed -n 's/.*users:(("\([^"]*\)".*/listener=\1/p' | sort -u
