set -euo pipefail
export DISPLAY=:$((100 + RANDOM))
width=$1
height=$2
engine=$3
IFS= read -r url
runtime=$(mktemp -d)
export XDG_RUNTIME_DIR="$runtime"
export XAUTHORITY="$runtime/Xauthority"
touch "$XAUTHORITY"
chmod 600 "$XAUTHORITY"
cookie=$(od -An -N16 -tx1 /dev/urandom | tr -d '[:space:]')
printf 'add %s MIT-MAGIC-COOKIE-1 %s\n' "$DISPLAY" "$cookie" | xauth -q
socket="$runtime/vnc"
Xtigervnc "$DISPLAY" -auth "$XAUTHORITY" -geometry "${width}x${height}" -depth 24 -nolisten tcp \
  -rfbport -1 -rfbunixpath "$socket" -SecurityTypes None -SendPrimary=0 \
  >"$runtime/vnc.log" 2>&1 &
display=$!

ready=0
deadline=$((SECONDS + 10))
while [ "$SECONDS" -lt "$deadline" ]; do
  if [ -S "$socket" ] && timeout 1s xdpyinfo >/dev/null 2>&1; then
    ready=1
    break
  fi
  kill -0 "$display" 2>/dev/null || break
  sleep 0.1
done
if [ "$ready" -eq 0 ]; then
  echo "The browser display did not start" >&2
  tail -n 10 "$runtime/vnc.log" >&2
  exit 1
fi

openbox >/dev/null 2>&1 &
tigervncconfig -nowin >/dev/null 2>&1 &
case "$engine" in
  firefox)
    mkdir "$runtime/profile"
    cat >"$runtime/profile/user.js" <<'PREFS'
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("signon.rememberSignons", false);
PREFS
    command=(firefox-esr --no-remote --profile "$runtime/profile" --width "$width" --height "$height"
             --new-window "${url:-about:blank}")
    ;;
  webkit)
    export GDK_BACKEND=x11 GSK_RENDERER=cairo
    if ! bwrap --unshare-user --unshare-pid --unshare-net --ro-bind / / \
      --proc /proc /bin/true >/dev/null 2>&1; then
      export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
    fi
    command=(dbus-run-session -- epiphany --private-instance -- "${url:-about:blank}")
    ;;
  *)
    echo "Unknown browser: $engine" >&2
    exit 1
    ;;
esac
"${command[@]}" >"$runtime/browser.log" 2>&1 &
browser=$!
exec 3<&0
socat STDIO "UNIX-CONNECT:$socket" <&3 &
bridge=$!
status=0
wait -n -p finished "$bridge" "$browser" "$display" || status=$?
case "${finished:-}" in
  "$display")
    echo "The browser display stopped" >&2
    exit 1
    ;;
  "$browser")
    if [ "$status" -ne 0 ]; then
      echo "The browser exited with status $status" >&2
    fi
    ;;
esac
exit "$status"
