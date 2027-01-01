#!/usr/bin/env bash
set -euo pipefail

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp" XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data"
export XDG_STATE_HOME="$tmp/state" XDG_CACHE_HOME="$tmp/cache" XDG_RUNTIME_DIR="$tmp/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
unset DISPLAY WAYLAND_DISPLAY NIRI_SOCKET HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS

bash .github/scripts/check-install-failures.sh

root="$tmp/root"
make install DESTDIR="$root" PREFIX=/usr FONTS=
bin="$root/usr/bin"
export PATH="$bin:$PATH"
test -x "$root/usr/lib/alkyon/device-support"
test -s "$root/etc/pam.d/alkyon"
test -s "$root/usr/share/backgrounds/alkyon-still.png"
desktop-file-validate "$root"/usr/share/applications/*.desktop
for session in hyprland niri; do
    file="$root/usr/share/wayland-sessions/alkyon-$session.desktop"
    # Display managers use DesktopNames, which the application validator rejects.
    grep -Fix "DesktopNames=$session" "$file"
    sed '/^DesktopNames=/d' "$file" > "$tmp/$session.desktop"
    desktop-file-validate "$tmp/$session.desktop"
    "$bin/alkyon-settings" --prepare-session "$session"
done
config="$XDG_CONFIG_HOME/alkyon"
luac -p "$config/hyprland/hyprland.lua"
for file in "$config"/hyprland/alkyon/*.lua; do luac -p "$file"; done
niri validate -c "$config/niri/config.kdl"

commit=$(git rev-parse HEAD | cut -c1-8)
"$bin/alkyon" --version | grep -F "($commit)"
"$bin/alkyon" doctor | grep -F 'Compositor: unknown'
"$bin/alkyon" doctor --json | jq -e --arg hash "$commit" '
    .commit == $hash and (.version | length > 0) and .displays == [] and
    .shell == "unreachable" and .tools["alkyon-settings"] == "found"'

# Exercise login fallback without starting a compositor or contacting systemd.
mkdir "$tmp/mock"
for program in start-hyprland niri-session; do
    cat > "$tmp/mock/$program" <<'EOF'
#!/bin/sh
printf '%s|%s|%s\n' "${ALKYON_SESSION:-}" "${NIRI_CONFIG:-}" "$*"
EOF
    chmod +x "$tmp/mock/$program"
done
printf '#!/bin/sh\nexit 0\n' > "$tmp/mock/systemctl"
chmod +x "$tmp/mock/systemctl"
launch() {
    PATH="$tmp/mock:$PATH" "$bin/alkyon-session" "$1"
}
# An invalid preference file and no backup must leave the generated files alone.
echo 'font = 42' > "$config/config.toml"
test "$(launch hyprland)" = "hyprland||-- --config $config/hyprland/hyprland.lua"
test "$(launch niri)" = "niri|$config/niri/config.kdl|"
rm "$config/hyprland/alkyon/alkyon-base.lua" "$config/niri/alkyon/alkyon-autostart.kdl"
test "$(launch hyprland)" = '||'
test "$(launch niri)" = '||'
rm "$config/config.toml"
for wm in hyprland niri; do
    rm -rf "$config/$wm"
    mkdir "$config/$wm"
    touch "$config/$wm/alkyon"
    test "$(launch "$wm")" = '||'
    test ! -e "$config/$wm/hyprland.lua"
    test ! -e "$config/$wm/config.kdl"
done

make uninstall DESTDIR="$root" PREFIX=/usr FONTS=
test -z "$(find "$root" ! -type d -print -quit)"
