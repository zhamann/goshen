volume_of() { echo "goshen-$name-$1-$2"; }

password_of() { cat "$root/apps/$name/$1-$2.password"; }

start_database() {
  local engine=$1 version=$2 series=$3
  local container=goshen-$name-$engine volume image=$engine:$version
  volume=$(volume_of "$engine" "$series")

  if docker container inspect "$container" > /dev/null 2>&1; then
    if [[ $(label "$container" version) == "$version" ]]; then
      docker start "$container" > /dev/null
      wait_for_database "$engine" "$container"
      return
    fi
    docker stop "$container" > /dev/null
    docker rm "$container" > /dev/null
  fi

  step "Starting $engine $version"
  docker pull --quiet "$image" > /dev/null || fail "Couldn't get $image. Check that this version exists."
  create_password "$engine" "$series"
  create_volume "$engine" "$series"
  run_database "$engine" "$series" "$container" "$volume" "$image" \
    --detach --name "$container" --network "$network" --network-alias "$engine" --restart unless-stopped \
    --label "goshen.app=$name" --label goshen.role=database --label "goshen.engine=$engine" \
    --label "goshen.series=$series" --label "goshen.version=$version" \
    --stop-timeout 60 --log-opt max-size=10m --log-opt max-file=3
  wait_for_database "$engine" "$container"
}

create_password() {
  local password=$root/apps/$name/$1-$2.password
  install -d -m 700 "$root/apps/$name"
  if [[ ! -s $password ]]; then
    (umask 077 && od -An -N24 -tx1 /dev/urandom | tr -d ' \n' > "$password")
  fi
}

create_volume() {
  docker volume create --label "goshen.app=$name" --label "goshen.engine=$1" \
    --label "goshen.series=$2" "$(volume_of "$1" "$2")" > /dev/null
}

run_database() (
  engine=$1 series=$2 container=$3 volume=$4 image=$5
  shift 5
  password=$(password_of "$engine" "$series")
  case $engine in
    postgres)
      export POSTGRES_PASSWORD=$password
      docker run "$@" --env POSTGRES_PASSWORD --env POSTGRES_USER=app --env POSTGRES_DB=app \
        --env "PGDATA=/var/lib/postgresql/$series/docker" --volume "$volume:/var/lib/postgresql" \
        --shm-size 256m "$image" > /dev/null
      ;;
    mysql)
      export MYSQL_PASSWORD=$password MYSQL_ROOT_PASSWORD=$password
      docker run "$@" --env MYSQL_PASSWORD --env MYSQL_ROOT_PASSWORD --env MYSQL_USER=app --env MYSQL_DATABASE=app \
        --volume "$volume:/var/lib/mysql" "$image" > /dev/null
      ;;
    redis)
      settings=$root/apps/$name/redis.conf
      printf 'requirepass %s\nappendonly yes\ndir /data\n' "$password" > "$settings"
      chmod 644 "$settings"
      docker run "$@" --volume "$volume:/data" --volume "$settings:/etc/redis.conf:ro" \
        "$image" redis-server /etc/redis.conf > /dev/null
      ;;
  esac
)

database_answers() {
  case $1 in
    postgres) docker exec "$2" pg_isready --quiet --username app --host 127.0.0.1 ;;
    mysql) docker exec "$2" mysqladmin ping --silent --host 127.0.0.1 ;;
    redis) [[ $(docker exec "$2" redis-cli ping) =~ PONG|NOAUTH ]] ;;
  esac > /dev/null 2>&1
}

wait_for_database() {
  local engine=$1 container=$2 deadline=$((SECONDS + 120))
  until database_answers "$engine" "$container"; do
    if ((SECONDS >= deadline)) || [[ $(docker inspect --format '{{.RestartCount}}' "$container") != 0 ]]; then
      echo "==> The last output from $engine"
      docker logs --tail 30 "$container" 2>&1
      fail "$engine didn't start."
    fi
    sleep 1
  done
}

connect_database() {
  local engine=$1 series=$2 password
  case $engine in
    postgres)
      password=$(password_of "$engine" "$series")
      export DATABASE_URL="postgres://app:$password@postgres:5432/app"
      arguments+=(--env DATABASE_URL)
      ;;
    mysql)
      password=$(password_of "$engine" "$series")
      export DATABASE_URL="mysql://app:$password@mysql:3306/app"
      arguments+=(--env DATABASE_URL)
      ;;
    redis)
      password=$(password_of "$engine" "$series")
      export REDIS_URL="redis://default:$password@redis:6379"
      arguments+=(--env REDIS_URL)
      ;;
    sqlite)
      arguments+=(--env DATABASE_URL=file:/data/app.db --volume "$(volume_of "$engine" "$series"):/data")
      ;;
    storage) arguments+=(--volume "$(volume_of "$engine" "$series"):$storage") ;;
  esac
}

prepare_folder() {
  local folder
  create_volume "$1" "$2"
  folder=$(docker volume inspect --format '{{.Mountpoint}}' "$(volume_of "$1" "$2")")
  if [[ -z $(ls -A "$folder") ]]; then chmod 777 "$folder"; fi
}

delete_data() {
  docker volume rm "$(volume_of "$1" "$2")" > /dev/null
  rm -f "$root/apps/$name/$1-$2.password"
}

