image=$1
dockerfile=$2
packages=$3
browser=$4
engine=$5
week=$(date -u +%G-%V)
current=$(docker image inspect -f '{{index .Config.Labels "sai.browser.week"}}' "$image" 2>/dev/null || true)
if [ "$current" = "$week" ]; then
  exit 0
fi

echo "Preparing $browser on the VPS"
if printf '%s' "$dockerfile" | base64 -d | docker build --pull \
  --build-arg "PACKAGE_WEEK=$week" --build-arg "BROWSER_PACKAGES=$packages" \
  --label "sai.browser.week=$week" --label "sai.browser.engine=$engine" --tag "$image" -; then
  exit 0
fi

if docker image inspect "$image" >/dev/null 2>&1; then
  echo "$browser update failed. Using the existing browser image."
else
  exit 1
fi
