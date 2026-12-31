list() { printf '[%s]' "$(sed "s/.*/'&', /" | tr -d '\n')"; }

proxy=$(docker container inspect --format '{{if .State.Running}}{{.Config.Image}}{{end}}' goshen-proxy 2> /dev/null || true)
if [[ -n $proxy ]]; then
  echo "setup = { ready = { proxy = '$proxy' } }"
else
  # shellcheck source=/dev/null
  system=$(. /etc/os-release && echo "$ID $VERSION_ID")
  listeners=$(ss -Hltnp 'sport = :80 or sport = :443' | sed -n "s/.*users:((\"\([^\"']*\)\".*/\1/p" | sort -u | list)
  echo "setup = { blank = { system = '$system', listeners = $listeners } }"
fi

variables=$root/apps/$name/variables
if [[ -f $variables ]]; then
  echo "variables = $(while IFS= read -r -d '' variable; do echo "${variable%%=*}"; done < "$variables" | list)"
fi

if command -v docker > /dev/null; then
  if [[ -n $(live_release) ]]; then
    domain=$(live_label domain)
    echo "app = { ${domain:+domain = \"$domain\"} }"
  fi
  for database in $(live_databases); do
    printf "[[used]]\nid = '%s'\nclients = %s\n" "$database" "$(apps_using "$database" | list)"
  done
  for database in $(containers database); do
    printf "[[running]]\nid = '%s'\nseries = '%s'\n" "$(label "$database" engine)" "$(label "$database" series)"
  done
  docker volume ls --filter "label=goshen.app=$name" \
    --format '{{.Label "goshen.engine"}} {{.Label "goshen.series"}} {{.Name}}' |
    while read -r engine series volume; do
      size=$(du --summarize --human-readable "$(docker volume inspect --format '{{.Mountpoint}}' "$volume")" | cut -f1)
      printf "[[volumes]]\nid = '%s'\nseries = '%s'\nsize = '%s'\n" "$engine" "$series" "$size"
    done
fi

backups=$root/apps/$name/backups
if systemctl is-enabled --quiet "goshen-backup@$name.timer" 2> /dev/null; then
  mapfile -t settings < "$backups/settings"
  printf "[backups]\nbucket = '%s'\n" "${settings[0]}"
  if [[ -n ${settings[1]} ]]; then echo "recipient = '${settings[1]}'"; fi
  if [[ -s $backups/last ]]; then
    read -r time databases < "$backups/last"
    echo "last = { time = '$time', databases = $(tr ' ' '\n' <<< "$databases" | list) }"
  fi
  if systemctl is-failed --quiet "goshen-backup@$name.service"; then echo 'is_failing = true'; fi
fi
