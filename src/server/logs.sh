wanted=$2
follow=$3

stop() {
  echo "$*" >&2
  exit 1
}

command -v docker > /dev/null || stop "This server isn't set up yet. Run goshen init first."

declare -A parts=()
databases=()
while read -r container; do
  part=${container#"goshen-$name-$(live_release)"}
  part=${part#-}
  parts[$container]=${part:-web}
done < <(live_containers)
running=("${!parts[@]}")
while read -r container; do
  parts[$container]=$(label "$container" engine)
  databases+=("$container")
done < <(containers database)
[[ ${#parts[@]} -gt 0 ]] || stop "$name isn't running on this server. Run goshen deploy to put it there, or goshen status to see what is."

shown=()
if [[ -n $wanted ]]; then
  for container in "${!parts[@]}"; do
    [[ ${parts[$container]} != "$wanted" ]] || shown+=("$container")
  done
  [[ ${#shown[@]} -gt 0 ]] ||
    stop "$name has nothing called $wanted. Choose from: $(printf '%s\n' "${parts[@]}" | sort | paste -sd' ')."
elif [[ ${#running[@]} -gt 0 ]]; then
  shown=("${running[@]}")
else
  shown=("${databases[@]}")
fi

print() {
  local container title=''
  for container in "${shown[@]}"; do
    [[ ${#shown[@]} == 1 ]] || title="${parts[$container]} | "
    docker logs --timestamps --tail 200 "$@" "$container" 2>&1 | sed --unbuffered "s/ / $title/" &
  done
  wait
}

shorten_times() { sed --unbuffered --regexp-extended 's/^([^ .]+)\.[0-9]+Z /\1Z /'; }

if [[ $follow == follow ]]; then
  exec 3<&0
  {
    cat
    kill 0
  } <&3 > /dev/null 2>&1 &
  print --follow > >(shorten_times) &
  wait $!
else
  print | sort --stable --key 1,1 | tail --lines 200 | shorten_times
fi
