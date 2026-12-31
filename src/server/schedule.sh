when=$2
wanted=$3
script=$4
timer=goshen-backup@$name.timer
sent_key=$(cat)

if [[ -z $wanted ]]; then
  systemctl disable --quiet --now "$timer"
  systemctl clean --what=state "$timer"
  rm -r "$backups"
  exit
fi

mapfile -t settings <<< "$wanted"
[[ -n $sent_key ]] || sent_key=$(cat "$backups/key" 2> /dev/null) ||
  fail "The server has no key for ${settings[0]}. Put one in .env.backups, then try again."
mapfile -t key <<< "$sent_key"
build_tools
bucket lsf "$(folder)" > /dev/null ||
  fail "Can't open ${settings[0]}. Check bucket in goshen.toml and the key in .env.backups."

umask 077
install -d -m 700 "${backups%/*}" "$backups"
if [[ $(cat "$backups/settings" "$backups/key" 2> /dev/null) != "$wanted"$'\n'"$sent_key" ]]; then
  rm -f "$backups/last"
fi
save() {
  printf '%s\n' "$2" > "$backups/$1.new"
  mv "$backups/$1.new" "$backups/$1"
}
save settings "$wanted"
save key "$sent_key"
save run "$script"

cat > /etc/systemd/system/goshen-backup@.service << 'UNIT'
[Unit]
Description=Goshen's backup of %i
Requires=docker.service
After=docker.service network-online.target
Wants=network-online.target

[Service]
Type=oneshot
Environment=HOME=/root
ExecStart=/usr/bin/bash /var/lib/goshen/apps/%i/backups/run %i
Nice=10
UNIT
cat > /etc/systemd/system/goshen-backup@.timer << 'UNIT'
[Unit]
Description=Goshen's nightly backup of %i

[Timer]
OnCalendar=*-*-* 03:00:00
RandomizedDelaySec=1h
FixedRandomDelay=true
Persistent=true

[Install]
WantedBy=timers.target
UNIT
chmod 644 /etc/systemd/system/goshen-backup@.{service,timer}
systemctl daemon-reload
systemctl enable --quiet --now "$timer"

if [[ $when == now || ! -s $backups/last ]] || systemctl is-failed --quiet "goshen-backup@$name.service"; then
  exec bash "$backups/run" "$name"
fi
