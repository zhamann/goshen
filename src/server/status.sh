#!/usr/bin/env bash
set -euo pipefail

command -v docker > /dev/null || exit 0

kilobytes() { sed -n "s/^$1: *\([0-9]*\) kB\$/\1/p" /proc/meminfo; }

processor_time() {
  local user nice system idle waiting hard soft
  read -r _ user nice system idle waiting hard soft _ < /proc/stat
  local busy=$((user + nice + system + hard + soft))
  echo "$busy $((busy + idle + waiting))"
}

read -r busy_before time_before < <(processor_time)
docker stats --no-stream --format 'usage={{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}'
read -r busy time < <(processor_time)
elapsed=$((time - time_before))
printf 'processor=%s\t%s\n' "$((100 * (busy - busy_before) / (elapsed > 0 ? elapsed : 1)))" "$(nproc)"

(
  # shellcheck source=/dev/null
  . /etc/os-release
  echo "system=$PRETTY_NAME"
)
memory=$(kilobytes MemTotal)
printf 'memory=%s\t%s\n' "$(((memory - $(kilobytes MemAvailable)) * 1024))" "$((memory * 1024))"
read -r used available < <(df --block-size=1 --output=used,avail "$(docker info --format '{{.DockerRootDir}}')" | tail --lines 1)
printf 'disk=%s\t%s\n' "$used" "$((used + available))"

docker container inspect --format 'proxy={{.Config.Image}}' goshen-proxy 2> /dev/null || true
docker ps --all --format 'container={{.Names}}\t{{.Label "goshen.app"}}\t{{.Label "goshen.role"}}\t{{.Label "goshen.engine"}}\t{{.Label "goshen.series"}}\t{{.Label "goshen.domain"}}\t{{.Status}}'
grep --recursive --no-filename --only-matching --extended-regexp --include '*.caddy' \
  'goshen-[a-z0-9-]+-[0-9]{14}' /var/lib/goshen/proxy/sites 2> /dev/null | sed 's/^/live=/' || true
docker system df --format 'docker={{.Type}}\t{{.Size}}'
docker system df --verbose --format '{{range .Volumes}}volume={{.Label "goshen.app"}}\t{{.Label "goshen.engine"}}\t{{.Label "goshen.series"}}\t{{.Size}}\t{{.Links}}
{{end}}'

for backups in /var/lib/goshen/apps/*/backups; do
  app=$(basename "$(dirname "$backups")")
  systemctl is-enabled --quiet "goshen-backup@$app.timer" 2> /dev/null || continue
  last=$(cut -d' ' -f1 "$backups/last" 2> /dev/null || true)
  result=$(systemctl is-failed "goshen-backup@$app.service" || true)
  printf 'backup=%s\t%s\t%s\n' "$app" "$last" "$result"
done
