action=$2
copy=${3:-}

load_settings
build_tools
case $action in
  list)
    bucket lsf --files-only --format sp --separator ' ' "$(folder)" | numfmt --to iec
    exit
    ;;
  fetch)
    bucket cat "$(folder)/$copy"
    exit
    ;;
esac

in_postgres() {
  docker exec "goshen-$name-$1" psql --username app --dbname "$2" --quiet --no-align --tuples-only --command "$3"
}

part_of() { echo "$work/copy/$1.$(suffix_of "$1")"; }

tables="SELECT count(*) FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema"

load_postgres() {
  local found
  in_postgres "$1" postgres 'DROP DATABASE IF EXISTS app_restored WITH (FORCE)'
  in_postgres "$1" postgres 'CREATE DATABASE app_restored TEMPLATE template0'
  docker exec --interactive "goshen-$name-$1" pg_restore --username app --dbname app_restored \
    --no-owner --no-acl --exit-on-error < "$(part_of "$1")"
  found=$(in_postgres "$1" app_restored "$tables NOT IN ('pg_catalog', 'information_schema')")
  echo "$1 loads. Tables: $found"
}

replace_postgres() {
  in_postgres "$1" postgres 'DROP DATABASE IF EXISTS app WITH (FORCE)'
  in_postgres "$1" postgres 'ALTER DATABASE app_restored RENAME TO app'
}

fill_mysql() {
  in_mysql "$1" mysql --execute "DROP DATABASE IF EXISTS $2; CREATE DATABASE $2" < /dev/null
  gzip --decompress --stdout "$(part_of "$1")" | in_mysql "$1" mysql "$2"
}

load_mysql() {
  local found
  fill_mysql "$1" app_restored
  found=$(in_mysql "$1" mysql --skip-column-names --execute "$tables = 'app_restored'" < /dev/null)
  echo "$1 loads. Tables: $found"
}

unpack_folder() {
  rm -rf "$2"
  mkdir "$2"
  tar --extract --gzip --numeric-owner --file "/work/copy/$1.tar.gz" --directory "$2"
  if [[ $1 == sqlite && -f $2/app.db ]]; then
    [[ $(sqlite3 "$2/app.db" 'PRAGMA quick_check') == ok ]]
  fi
  echo "$1 loads. Files: $(find "$2" -type f | wc -l)"
}

replace_folder() {
  cd /files
  find . -mindepth 1 -maxdepth 1 ! -name .goshen-restore -exec rm -rf {} +
  chown --reference .goshen-restore .
  chmod --reference .goshen-restore .
  find .goshen-restore -mindepth 1 -maxdepth 1 -exec mv --target-directory . {} +
  rmdir .goshen-restore
}

forget_folder() { rm -rf /files/.goshen-restore; }

load() {
  local place=/files/.goshen-restore
  [[ $action != test ]] || place=/work/unpacked
  case $(engine_of "$1") in
    postgres) load_postgres "$1" ;;
    mysql) load_mysql "$1" ;;
    *) with_files_of "$1" unpack_folder "$1" "$place" ;;
  esac
}

replace() {
  case $(engine_of "$1") in
    postgres) replace_postgres "$1" ;;
    mysql) fill_mysql "$1" app ;;
    *) with_files_of "$1" replace_folder ;;
  esac
}

forget_trial() {
  case $(engine_of "$1") in
    postgres) in_postgres "$1" postgres 'DROP DATABASE IF EXISTS app_restored WITH (FORCE)' ;;
    mysql) in_mysql "$1" mysql --execute 'DROP DATABASE IF EXISTS app_restored' < /dev/null ;;
    *) with_files_of "$1" forget_folder ;;
  esac
}

restored=()
stopped=()
stage=preparing
finish() {
  local status=$? database
  if [[ $stage == replacing ]]; then
    rm -rf "$work"
    printf '\n%s\n' "$name's data is only partly replaced, so $name is stopped. Run goshen restore again." >&2
    return
  fi
  for database in "${restored[@]}"; do forget_trial "$database" > /dev/null 2>&1 || true; done
  rm -rf "$work"
  if [[ ${#stopped[@]} -gt 0 ]]; then docker start "${stopped[@]}" > /dev/null; fi
  if [[ $status != 0 && $stage == loading ]]; then
    printf '\n%s\n' "$copy doesn't load, so nothing was changed. Try another copy." >&2
  fi
}

start_work
trap finish EXIT
take_turn
check_space
step "Getting $copy"
mkdir "$work/copy"
if [[ $copy == *.age ]]; then cat; else bucket cat "$(folder)/$copy"; fi |
  with_work --interactive "$tools" tar --extract --no-same-owner --directory /work/copy ||
  fail "The copy didn't arrive in full. Nothing was changed."
[[ -f $work/copy/complete ]] || fail "$copy isn't a whole copy. Nothing was changed. Try another one."

for database in $(saved_databases); do
  part=$(part_of "$database")
  if [[ -f $part && ! -L $part ]]; then
    restored+=("$database")
  else
    step "Leaving $database as it is, because the copy doesn't have it"
  fi
done
[[ ${#restored[@]} -gt 0 ]] || fail "The copy has none of the databases or storage $name uses now. Nothing was changed."

step 'Checking that it loads'
stage=loading
for database in "${restored[@]}"; do load "$database"; done
stage=loaded
[[ $action != test ]] || exit 0

step "Replacing $name's data"
mapfile -t live < <(live_containers)
if [[ ${#live[@]} -gt 0 ]]; then
  stopped=("${live[@]}")
  docker stop "${stopped[@]}" > /dev/null
fi
stage=replacing
for database in "${restored[@]}"; do replace "$database"; done
stage=finished
