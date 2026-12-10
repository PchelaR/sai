engine=$1
browser=$2

case "$engine" in
  firefox) pattern='^sai-browser:(firefox-)?[0-9a-f]{16}$' ;;
  webkit) pattern='^sai-browser:webkit-[0-9a-f]{16}$' ;;
  *) exit 1 ;;
esac

removed=0
containers=$(docker container ls -aq)
while IFS= read -r id; do
  [ -n "$id" ] || continue
  reference=$(docker container inspect --format '{{.Config.Image}}' "$id" 2>/dev/null) || continue
  [[ "$reference" =~ $pattern ]] || continue
  if ! docker container rm -f "$id" >/dev/null; then
    remaining=$(docker container ls -aq --filter "id=$id")
    [ -z "$remaining" ] || exit 1
  fi
  removed=1
done <<< "$containers"

images=$(docker image ls sai-browser --format '{{.Repository}}:{{.Tag}}')
while IFS= read -r reference; do
  [[ "$reference" =~ $pattern ]] || continue
  docker image rm "$reference" >/dev/null
  removed=1
done <<< "$images"

dangling=$(docker image ls -q --no-trunc --filter dangling=true --filter "label=sai.browser.engine=$engine")
while IFS= read -r id; do
  [ -n "$id" ] || continue
  docker image rm "$id" >/dev/null
  removed=1
done <<< "$dangling"

if [ "$removed" -eq 1 ]; then
  echo "Removed $browser containers and images from the VPS"
else
  echo "No $browser containers or images on the VPS"
fi
