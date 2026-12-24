backups=$root/apps/$name/backups
work=$backups/work
tools=goshen-backups:1

fail() {
  printf '\n%s\n' "$*" >&2
  exit 1
}

load_settings() {
  [[ -s $backups/settings && -s $backups/key ]] ||
    fail "$name's backups aren't on. Add [backups] to goshen.toml and run goshen deploy."
  mapfile -t settings < "$backups/settings"
  mapfile -t key < "$backups/key"
}

start_work() {
  exec 8> "$backups/lock"
  flock --nonblock 8 || {
    step "Waiting for another backup or restore of $name to finish"
    flock 8
  }
  rm -rf "$work"
  mkdir -m 700 "$work"
}

build_tools() {
  docker image inspect "$tools" > /dev/null 2>&1 || docker build --quiet --tag "$tools" - > /dev/null << 'DOCKERFILE' ||
FROM alpine:3.25
RUN apk add --no-cache age bash coreutils findutils rclone sqlite tar
DOCKERFILE
    fail "Couldn't build the backup tools. Check that the server can reach Docker Hub and Alpine's packages, then try again."
}

run_tools() { docker run --rm --cap-drop ALL --security-opt no-new-privileges "$@"; }

bucket() (
  export RCLONE_S3_ENDPOINT=${settings[2]} RCLONE_S3_PROVIDER=${settings[4]} RCLONE_S3_REGION=${settings[5]}
  export RCLONE_S3_ACCESS_KEY_ID=${key[0]} RCLONE_S3_SECRET_ACCESS_KEY=${key[1]}
  run_tools --interactive --read-only --tmpfs /tmp --user 65534:65534 \
    --env RCLONE_S3_ENDPOINT --env RCLONE_S3_PROVIDER --env RCLONE_S3_REGION \
    --env RCLONE_S3_ACCESS_KEY_ID --env RCLONE_S3_SECRET_ACCESS_KEY --env RCLONE_S3_NO_CHECK_BUCKET=true \
    "$tools" rclone --config /dev/null --cache-dir /tmp --contimeout 15s --retries 1 --low-level-retries 3 "$@"
)

folder() { echo ":s3:${settings[3]}/$name"; }

with_work() {
  run_tools --network none --cap-add CHOWN --cap-add DAC_OVERRIDE --cap-add FOWNER --volume "$work:/work" "$@"
}

with_files_of() {
  local database=$1 task=$2
  shift 2
  with_work --volume "$(volume_for "$database"):/files" "$tools" \
    bash -euo pipefail -c "$(declare -f "$task"); $task \"\$@\"" bash "$@"
}

in_mysql() {
  local container=goshen-$name-$1 program=$2 password
  password=$(cat "$(password_file "$name" "$1" "$(label "$container" series)")")
  shift 2
  MYSQL_PWD=$password docker exec --interactive --env MYSQL_PWD "$container" "$program" --user root "$@"
}

suffix_of() {
  case $(engine_of "$1") in
    postgres) echo dump ;;
    mysql) echo sql.gz ;;
    sqlite | storage) echo tar.gz ;;
  esac
}

saved_databases() {
  local database
  for database in $(live_databases); do
    if [[ -n $(suffix_of "$database") ]]; then echo "$database"; fi
  done
}

volume_for() {
  {
    live_containers
    containers database
  } | xargs --no-run-if-empty docker container inspect --format '{{range .Mounts}}{{println .Name}}{{end}}' |
    grep "^goshen-$name-$1-" | sort --unique
}

check_space() {
  local database volume needed=0 used free
  for database in $(saved_databases); do
    volume=$(volume_for "$database")
    used=$(du --summarize --block-size 1M "$(docker volume inspect --format '{{.Mountpoint}}' "$volume")" | cut -f1)
    needed=$((needed + used))
  done
  free=$(df --output=avail --block-size 1M "$backups" | tail --lines 1)
  ((free > needed + 1024)) ||
    fail "The server has $((free))M free, and copying $name's data could take $((needed + 1024))M. Free up some space, then try again."
}
