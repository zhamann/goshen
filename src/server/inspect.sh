(
  # shellcheck source=/dev/null
  . /etc/os-release
  echo "system=$ID $VERSION_ID"
)

if command -v docker > /dev/null; then
  docker container inspect --format '{{if .State.Running}}proxy={{.Config.Image}}{{end}}' goshen-proxy 2> /dev/null || true

  if [[ -n $(live_release) ]]; then echo "domain=$(live_label domain)"; fi
  for database in $(live_databases); do
    echo "uses=$database"
    for app in $(apps_using "$database"); do echo "client=$database $app"; done
  done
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

variables=$root/apps/$name/variables
if [[ -f $variables ]]; then
  while IFS= read -r -d '' variable; do echo "variable=${variable%%=*}"; done < "$variables"
fi

backups=$root/apps/$name/backups
if systemctl is-enabled --quiet "goshen-backup@$name.timer" 2> /dev/null; then
  echo "backups=$(head --lines 2 "$backups/settings" | paste -sd' ')"
  if [[ -s $backups/last ]]; then echo "backup=$(cat "$backups/last")"; fi
  if systemctl is-failed --quiet "goshen-backup@$name.service"; then echo backup-failed=yes; fi
fi

ss -Hltnp 'sport = :80 or sport = :443' | sed -n 's/.*users:(("\([^"]*\)".*/listener=\1/p' | sort -u
