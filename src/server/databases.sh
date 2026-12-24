volume_of() { echo "goshen-$name-$1-$2"; }

password_file() { echo "$root/apps/$1/$2-$3.password"; }

host_of() { echo "${1/./-}"; }

start_database() {
  local database=$1 version=$2 series=$3
  local container=goshen-$name-$database engine image app
  engine=$(engine_of "$database")
  image=$engine:$version

  if docker container inspect "$container" > /dev/null 2>&1; then
    if [[ $(label "$container" version) == "$version" ]]; then
      docker start "$container" > /dev/null
      wait_for_database "$engine" "$container"
      return
    fi
    docker stop "$container" > /dev/null
    docker rm "$container" > /dev/null
  fi

  step "Starting $database $version"
  docker pull --quiet "$image" > /dev/null || fail "Couldn't get $image. Check that this version exists."
  create_password "$database" "$series"
  create_volume "$database" "$series"
  run_database "$database" "$series" "$image" \
    --detach --name "$container" --network "$network" --network-alias "$(host_of "$database")" --restart unless-stopped \
    --label "goshen.app=$name" --label goshen.role=database --label "goshen.engine=$database" \
    --label "goshen.series=$series" --label "goshen.version=$version" \
    --stop-timeout 60 --log-opt max-size=10m --log-opt max-file=3
  for app in $(apps_using "$database"); do docker network connect "goshen-$app" "$container"; done
  wait_for_database "$engine" "$container"
}

create_password() {
  local password earlier
  password=$(password_file "$name" "$1" "$2")
  [[ ! -s $password ]] || return 0
  install -d -m 700 "$root/apps/$name"
  for earlier in "$root/apps/$name/$1"-*.password; do
    if [[ -s $earlier ]]; then
      cp -p "$earlier" "$password"
      return
    fi
  done
  (umask 077 && od -An -N24 -tx1 /dev/urandom | tr -d ' \n' > "$password")
}

create_volume() {
  docker volume create --label "goshen.app=$name" --label "goshen.engine=$1" \
    --label "goshen.series=$2" "$(volume_of "$1" "$2")" > /dev/null
}

run_database() (
  database=$1 series=$2 image=$3
  shift 3
  volume=$(volume_of "$database" "$series")
  password=$(cat "$(password_file "$name" "$database" "$series")")
  case $(engine_of "$database") in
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
      settings=$root/apps/$name/$database.conf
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

give_address() {
  local database=$1 host=$2 password=$3 prefix='' variable url
  if [[ $database == *.* ]]; then
    prefix=${database#*.}_
    prefix=${prefix//-/_}
  fi
  case $(engine_of "$database") in
    postgres) variable=DATABASE_URL url=postgres://app:$password@$host:5432/app ;;
    mysql) variable=DATABASE_URL url=mysql://app:$password@$host:3306/app ;;
    redis) variable=REDIS_URL url=redis://default:$password@$host:6379 ;;
  esac
  variable=${prefix^^}$variable
  export "$variable=$url"
  arguments+=(--env "$variable")
}

connect_database() {
  local database=$1 series=$2
  case $database in
    sqlite)
      arguments+=(--env DATABASE_URL=file:/data/app.db --volume "$(volume_of "$database" "$series"):/data")
      ;;
    storage) arguments+=(--volume "$(volume_of "$database" "$series"):$storage") ;;
    *) give_address "$database" "$(host_of "$database")" "$(cat "$(password_file "$name" "$database" "$series")")" ;;
  esac
}

shared_container() { echo "goshen-$2-$(engine_of "$1")"; }

connect_shared() {
  local database=$1 app=$2 container series
  container=$(shared_container "$database" "$app")
  series=$(label "$container" series)
  give_address "$database" "$container" "$(cat "$(password_file "$app" "$(engine_of "$database")" "$series")")"
}

check_link() {
  local database=$1 app=$2 engine container
  engine=$(engine_of "$database")
  container=$(shared_container "$database" "$app")
  [[ $(docker container inspect --format '{{.State.Running}}' "$container" 2> /dev/null) == true ]] ||
    fail "$app has no $engine database running on this server. Deploy $app with [$engine] in its goshen.toml first."
  [[ -z ${GOSHEN_KEY_DEPLOY:-} || " $(live_label links) " == *" $database=$app "* ]] ||
    fail "A deploy key can't connect $name to $app's $engine database. Run goshen deploy from your computer to do that."
}

join_shared() {
  local container
  container=$(shared_container "$1" "$2")
  [[ -n $(docker ps --quiet --filter "network=$network" --filter "name=^$container\$") ]] ||
    docker network connect "$network" "$container"
}

leave_unlinked() {
  local links link database container linked=' '
  links=$(live_label links)
  for link in $links; do
    database=${link%=*}
    linked+="$(shared_container "$database" "${link#*=}") "
  done
  docker ps --all --filter "network=$network" --filter label=goshen.role=database \
    --format '{{.Names}} {{.Label "goshen.app"}}' |
    while read -r container app; do
      [[ $app == "$name" || $linked == *" $container "* ]] ||
        docker network disconnect "$network" "$container"
    done
}

prepare_folder() {
  local folder
  create_volume "$1" "$2"
  folder=$(docker volume inspect --format '{{.Mountpoint}}' "$(volume_of "$1" "$2")")
  if [[ -z $(ls -A "$folder") ]]; then chmod 777 "$folder"; fi
}

delete_data() {
  docker volume rm "$(volume_of "$1" "$2")" > /dev/null
  rm -f "$(password_file "$name" "$1" "$2")"
}

