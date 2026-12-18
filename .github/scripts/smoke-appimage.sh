set -euo pipefail
unset WAYLAND_DISPLAY
export XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_RUNTIME_DIR
XDG_CONFIG_HOME=$(mktemp -d)
XDG_DATA_HOME=$(mktemp -d)
XDG_CACHE_HOME=$(mktemp -d)
XDG_RUNTIME_DIR=$(mktemp -d)
export RUSTLE_LOG_DIR="$PWD/appimage-logs"
mkdir -p "$RUSTLE_LOG_DIR"

"$1" >appimage-startup.log 2>&1 &
app_pid=$!
trap 'kill "$app_pid" 2>/dev/null || true' EXIT

check_alive() {
    if ! kill -0 "$app_pid" 2>/dev/null; then
        status=0
        wait "$app_pid" || status=$?
        trap - EXIT
        echo "Application exited $1 (status $status, DISPLAY=$DISPLAY)" | tee appimage-status.log >&2
        tail -n 80 appimage-startup.log >&2
        exit 1
    fi
}

for attempt in {1..30}; do
    check_alive 'before showing a window'
    if xdotool search --onlyvisible --pid "$app_pid" >appimage-windows.log 2>appimage-x11.log; then
        sleep 5
        check_alive 'within five seconds of showing a window'
        exit 0
    fi
    sleep 1
done
check_alive 'before showing a window'
echo "No visible window after 30 seconds (pid=$app_pid, DISPLAY=$DISPLAY)" | tee appimage-status.log >&2
exit 1
