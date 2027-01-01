#!/usr/bin/env bash
# Build, install and restart Alkyon binaries without touching uncommitted work.
#   restart-shell.sh                 # alkyon only
#   restart-shell.sh settings files  # alkyon plus alkyon-settings and alkyon-files
#   NO_BUILD=1 restart-shell.sh      # install what target/release already has
# Only binaries already present in ~/.local/bin are replaced. The shell is
# restarted when `alkyon` is among them; companion apps pick up the new binary
# on their next launch.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
bin="$HOME/.local/bin"
names=(alkyon alkyonctl)
pkgs=(-p alkyon-shell -p alkyonctl)
for n in "$@"; do names+=("alkyon-$n"); pkgs+=(-p "alkyon-$n"); done

if [[ -z "${NO_BUILD:-}" ]]; then
    cargo build --release --offline "${pkgs[@]}" 2>&1 | tail -1
fi

for n in "${names[@]}"; do
    if [[ -e "$bin/$n" ]]; then
        # Never write over a running binary: copy beside it, then rename.
        install -m755 "target/release/$n" "$bin/$n.new"
        mv "$bin/$n.new" "$bin/$n"
        echo "installed $n"
    fi
done

if pgrep -x alkyon >/dev/null; then
    pkill -x alkyon
    for _ in $(seq 50); do pgrep -x alkyon >/dev/null || break; sleep 0.1; done
fi
# The previous supervisor exits after reaping the shell.
for _ in $(seq 50); do pgrep -x alkyon-watch >/dev/null || break; sleep 0.1; done
if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
    hyprctl eval "hl.exec_cmd(\"$bin/alkyonctl supervise\")" >/dev/null
elif command -v niri >/dev/null && [[ -n "${NIRI_SOCKET:-}" ]]; then
    niri msg action spawn -- "$bin/alkyonctl" supervise >/dev/null
else
    setsid -f "$bin/alkyonctl" supervise >/dev/null 2>&1
fi
for _ in $(seq 50); do "$bin/alkyon" msg status >/dev/null 2>&1 && break; sleep 0.1; done
pgrep -x alkyon >/dev/null && echo "alkyon running (pid $(pgrep -x alkyon))" || { echo "alkyon did not start" >&2; exit 1; }
