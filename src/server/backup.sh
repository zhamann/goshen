step "Backing up $name"
load_settings
start_work
trap 'rm -rf "$work"' EXIT
build_tools
take_turn
mapfile -t databases < <(saved_databases)
[[ ${#databases[@]} -gt 0 ]] || fail "$name has nothing on this server to back up."
check_space
previous=$(cut -d' ' -f1 "$backups/last" 2> /dev/null || true)
while time=$(date -u +%Y-%m-%dT%H-%M-%SZ) && [[ $time == "$previous" ]]; do sleep 0.2; done
mkdir "$work/parts"

save_postgres() {
  local container=goshen-$name-$1
  docker exec "$container" pg_dump --username app --format custom app > "$2"
  docker exec --interactive "$container" pg_restore --list < "$2" > /dev/null
}

save_mysql() {
  in_mysql "$1" mysqldump --single-transaction --routines --triggers --events \
    --no-tablespaces --set-gtid-purged=OFF app < /dev/null | gzip > "$2"
  [[ $(gzip --decompress --stdout "$2" | tail --lines 1) == '-- Dump completed'* ]]
}

copy_folder() {
  local engine=$1 file start copy status=0
  local skipped=(--exclude ./.goshen-restore)
  mkdir /work/copies
  : > /work/copied
  export LC_ALL=C
  cd /files
  while IFS= read -r -d '' file; do
    start=''
    IFS= read -r -N 15 start < "$file" || true
    [[ $start == 'SQLite format 3' ]] || continue
    rm -f /work/copy
    if ! sqlite3 "$file" '.timeout 60000' '.backup /work/copy' ||
      [[ $(sqlite3 /work/copy 'PRAGMA quick_check') != ok ]]; then
      if [[ $engine == sqlite ]]; then
        echo "SQLite can't make a sound copy of $file." >&2
        return 1
      fi
      echo "SQLite can't read $file, so it's copied as it is." >&2
      continue
    fi
    copy=copies/${file#./}
    mkdir -p "/work/${copy%/*}"
    mv /work/copy "/work/$copy"
    chown --reference "$file" "/work/$copy"
    chmod --reference "$file" "/work/$copy"
    touch --reference "$file" "/work/$copy"
    printf '%s\0' "$copy" >> /work/copied
    skipped+=(--exclude "$file" --exclude "$file-wal" --exclude "$file-shm" --exclude "$file-journal")
  done < <(find . -path ./.goshen-restore -prune -o -type f -print0)
  tar --create --gzip --file "/work/parts/$engine.tar.gz" --numeric-owner \
    --anchored --no-wildcards "${skipped[@]}" --transform 's,^copies/,./,rSH' \
    --directory /files . --directory /work --null --files-from /work/copied || status=$?
  ((status <= 1))
  rm -r /work/copies /work/copied
}

parts=()
for database in "${databases[@]}"; do
  step "Copying $database"
  part=$database.$(suffix_of "$database")
  case $(engine_of "$database") in
    postgres) save_postgres "$database" "$work/parts/$part" ;;
    mysql) save_mysql "$database" "$work/parts/$part" ;;
    *) with_files_of "$database" copy_folder "$database" ;;
  esac
  parts+=("$part")
done
for database in $(live_databases); do
  [[ -n $(suffix_of "$database") ]] || step "Leaving out $database, which Goshen doesn't back up"
done
exec 9>&-

encrypt() {
  if [[ -n ${settings[1]} ]]; then
    run_tools --interactive --network none --read-only --user 65534:65534 "$tools" age --encrypt --recipient "${settings[1]}"
  else
    cat
  fi
}

copy=$time.tar${settings[1]:+.age}
step "Sending $copy to ${settings[0]}"
touch "$work/parts/complete"
tar --create --directory "$work/parts" "${parts[@]}" complete | encrypt |
  bucket rcat --s3-chunk-size 32M --s3-upload-concurrency 2 "$(folder)/$copy" ||
  fail "The copy didn't reach ${settings[0]}. Check that its key can write there, then run goshen backup again."
echo "$time ${databases[*]}" > "$backups/last.new"
mv "$backups/last.new" "$backups/last"
systemctl reset-failed "goshen-backup@$name.service" 2> /dev/null || true
echo "Backed up $name ($(du --summarize --human-readable "$work/parts" | cut -f1))."
