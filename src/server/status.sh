#!/usr/bin/env bash
set -euo pipefail

proxy=$(docker container inspect --format '{{.Config.Image}}' goshen-proxy 2> /dev/null) || exit 0
echo "proxy = '$proxy'"

kilobytes() { sed -n "s/^$1: *\([0-9]*\) kB\$/\1/p" /proc/meminfo; }

processor_time() {
  local user nice system idle waiting hard soft
  read -r _ user nice system idle waiting hard soft _ < /proc/stat
  local busy=$((user + nice + system + hard + soft))
  echo "$busy $((busy + idle + waiting))"
}

read -r busy_before time_before < <(processor_time)
docker stats --no-stream --format '{{if ne .CPUPerc "--"}}usage.{{json .Name}} = { processor = {{.CPUPerc}}, memory = "{{index (split .MemUsage " / ") 0}}" }{{end}}' | sed 's/%, /, /'
read -r busy time < <(processor_time)
elapsed=$((time - time_before))
echo "processor = { percent = $((100 * (busy - busy_before) / (elapsed > 0 ? elapsed : 1))), cores = $(nproc) }"

(
  # shellcheck source=/dev/null
  . /etc/os-release
  echo "system = '$PRETTY_NAME'"
)
memory=$(kilobytes MemTotal)
echo "memory = { used = '$((memory - $(kilobytes MemAvailable)))KiB', total = '${memory}KiB' }"
read -r used available < <(df --block-size=1 --output=used,avail "$(docker info --format '{{.DockerRootDir}}')" | tail --lines 1)
echo "disk = { used = '${used}B', total = '$((used + available))B' }"
docker system df --format '{{if eq .Type "Images"}}images = "{{.Size}}"{{else if eq .Type "Build Cache"}}build_cache = "{{.Size}}"{{end}}'
live=$(grep --recursive --no-filename --only-matching --extended-regexp --include '*.caddy' \
  'goshen-[a-z0-9-]+-[0-9]{14}' /var/lib/goshen/proxy/sites 2> /dev/null | sed "s/.*/'&', /" | tr -d '\n' || true)
echo "live = [$live]"

docker ps --all --format '[[containers]]
name = {{json .Names}}
status = {{json .Status}}
{{with .Label "goshen.app"}}app = {{json .}}{{end}}
{{with .Label "goshen.domain"}}domain = {{json .}}{{end}}
{{if .Label "goshen.engine"}}data = { id = {{json (.Label "goshen.engine")}}, series = {{json (.Label "goshen.series")}} }{{end}}'
docker system df --verbose --format '{{range .Volumes}}{{if .Label "goshen.app"}}[[volumes]]
app = {{json (.Label "goshen.app")}}
data = { id = {{json (.Label "goshen.engine")}}, series = {{json (.Label "goshen.series")}} }
size = "{{.Size}}"
is_used = {{ne .Links "0"}}
{{end}}{{end}}'

for backups in /var/lib/goshen/apps/*/backups; do
  app=$(basename "$(dirname "$backups")")
  systemctl is-enabled --quiet "goshen-backup@$app.timer" 2> /dev/null || continue
  printf "[[backups]]\napp = '%s'\n" "$app"
  if [[ -s $backups/last ]]; then echo "last = '$(cut -d' ' -f1 "$backups/last")'"; fi
  if systemctl is-failed --quiet "goshen-backup@$app.service"; then echo 'is_failing = true'; fi
done
