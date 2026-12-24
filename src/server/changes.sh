remove_leftovers() {
  local live candidate tag leftovers=()
  live=$(live_release)
  while read -r candidate; do
    is_part_of "$candidate" "$live" || leftovers+=("$candidate")
  done < <(released_containers)
  if [[ ${#leftovers[@]} -gt 0 ]]; then
    docker stop "${leftovers[@]}" > /dev/null
    docker rm "${leftovers[@]}" > /dev/null
  fi
  while read -r tag; do
    [[ $tag != "$live" ]] || continue
    docker image rm "goshen/$name:$tag" > /dev/null
  done < <(docker image ls --filter "reference=goshen/$name" --format '{{.Tag}}')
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

