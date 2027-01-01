#!/usr/bin/env bash
# Check both COPR variants with the target distribution's RPM macros.
set -euo pipefail
export LC_ALL=C
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
spec=packaging/fedora/alkyon.spec
bash -n packaging/install.sh
sh -n packaging/fedora/srpm.sh

case "${1:-}" in
    fedora) pam=pam-libs; hypr=hyprland-guiutils ;;
    opensuse) pam=pam; hypr=xwayland ;;
    *) echo "Usage: $0 fedora|opensuse" >&2; exit 2 ;;
esac

require() {
    grep -Fxq -- "$2" "$tmp/$1" || { echo "Missing from $package $1: $2" >&2; exit 1; }
}

# Keep all package queries and cleanup operations inside the fixture.
export LOG="$tmp/cleanup"
cat > "$tmp/helper" <<'EOF'
#!/bin/sh
echo "$*" >> "$LOG"
EOF
cat > "$tmp/query" <<'EOF'
#!/bin/sh
test "$*" = "-q --quiet $OTHER" && test "$SWAP" = yes
EOF
chmod +x "$tmp/helper" "$tmp/query"

base=$(rpmspec -q --srpm --qf '%{VERSION}' "$spec")
snapshot=20260101000000.gitabcdef0
for package in alkyon alkyon-git; do
    echo "Checking $package on $1"
    opts=(--define 'debug_package %{nil}')
    version=$base
    export OTHER=alkyon-git
    if [[ $package == alkyon-git ]]; then
        opts+=(--define "snapshot $snapshot")
        version="$base^$snapshot"
        export OTHER=alkyon
    fi
    query() { rpmspec "${opts[@]}" -q "$@" "$spec"; }
    query --qf '%{NAME}\n' > "$tmp/name"
    require name "$package"
    query --srpm --qf '%{VERSION}\n' > "$tmp/version"
    require version "$version"
    query --srpm --qf '[%{SOURCE}\n]' > "$tmp/sources"
    require sources "alkyon-$base.tar.gz"
    require sources "alkyon-$base-vendor.tar.zst"
    while read -r _ file _; do require sources "$file"; done < packaging/fonts.txt
    query --conflicts > "$tmp/conflicts"
    require conflicts "$OTHER"
    query --requires > "$tmp/requires"
    query --recommends > "$tmp/recommends"
    require requires "$pam$(rpm --eval '%{?_isa}')"
    require requires xdg-desktop-portal-gtk
    require recommends '(hyprland or niri)'
    require recommends '(xdg-desktop-portal-gnome if niri)'
    require recommends '(xwayland-satellite if niri)'
    require recommends '(xdg-desktop-portal-hyprland if hyprland)'
    require recommends "($hypr if hyprland)"
    if grep -E '^(hyprland|niri|hyprland-guiutils|xwayland-satellite|xdg-desktop-portal-(gnome|hyprland))([[:space:]]|$)' "$tmp/requires" "$tmp/recommends"; then
        echo "Compositor dependencies must stay conditional" >&2
        exit 1
    fi

    rpmspec "${opts[@]}" -P "$spec" > "$tmp/spec"
    sed -n '/^%files$/,$p' "$tmp/spec" > "$tmp/files"
    for binary in alkyon alkyonctl alkyon-session alkyon-files alkyon-snap alkyon-settings alkyon-store; do
        require files "/usr/bin/$binary"
    done
    require files '/usr/lib/alkyon/'
    require files '/usr/share/wayland-sessions/alkyon-*.desktop'
    require files '%config(noreplace) /etc/pam.d/alkyon'

    query --qf '%{PREUN}\n' | sed "s|/usr/lib/alkyon/device-support|$tmp/helper|g; s|/usr/bin/rpm|$tmp/query|g" > "$tmp/preun"
    sh -n "$tmp/preun"
    : > "$LOG"
    SWAP=no sh "$tmp/preun" 1
    SWAP=yes sh "$tmp/preun" 0
    test ! -s "$LOG" || { echo "Upgrade or swap removed device rules" >&2; exit 1; }
    SWAP=no sh "$tmp/preun" 0
    test "$(cat "$LOG")" = cleanup || { echo "Uninstall did not clean up device rules" >&2; exit 1; }
done
