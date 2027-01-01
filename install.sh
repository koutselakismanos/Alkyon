#!/bin/bash
# Installs Alkyon on Fedora 44 or newer with Hyprland. Alkyon is our version of Digit (https://digit.rocks, MIT).
#   install.sh              build and install it, or update it
#   install.sh --original   the newest Digit without our changes
#   install.sh --iphone     only adds Tether (https://github.com/zackb/tether, MIT), which links an iPhone
# Inside a clone it builds that clone. On its own it downloads Alkyon first.
set -euo pipefail
repo=https://github.com/koutselakismanos/Alkyon
branch=${ALKYON_BRANCH:-main}
here=$(dirname "$(realpath "$0")")
case ${1:-} in
    ''|--original|--iphone) ;;
    *) echo "Usage: install.sh [--original | --iphone]" >&2; exit 2 ;;
esac
[ "$(id -u)" != 0 ] || { echo "Run this as yourself, not with sudo. It asks for your password when it needs it." >&2; exit 1; }

if [ "${1:-}" = --iphone ]; then
    echo "1/3  Tether, from its author's Fedora repository"
    sudo dnf -y install dnf5-plugins
    sudo dnf -y copr enable zackb/tether
    sudo dnf -y install tether avahi
    echo "2/3  Letting the iPhone find this computer on your network"
    sudo systemctl enable --now avahi-daemon
    if systemctl is-active -q firewalld; then
        sudo firewall-cmd -q --permanent --add-service=tether
        sudo firewall-cmd -q --reload
    fi
    echo "3/3  Starting it"
    systemctl --user enable --now tetherd.service
    echo "Done. Get \"Tether - Linux Companion\" on the iPhone, open Tether here, and pair them on the same Wi-Fi."
    echo "Notifications, messages and calls also need Bluetooth. Before pairing it, run what this prints: tether bt setup"
    exit 0
fi

if rpm -q digit digit-git >/dev/null 2>&1; then
    echo "Digit is installed as a package. Remove it first: sudo dnf remove digit digit-git" >&2; exit 1
fi
echo "1/4  Tools"
sudo dnf -y install git make gcc cargo gtk4-devel gtk4-layer-shell-devel wayland-devel pam-devel \
    wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk tar bzip2 \
    bubblewrap f3d f3d-python3 python3-ezdxf python3-cairo python3-pillow \
    python3-gobject python3-numpy
echo "2/4  Source"
if [ "${1:-}" = --original ]; then repo=https://github.com/altugcetin/digit; branch=main; fi
if [ "${1:-}" != --original ] && [ -f "$here/crates/shell/Cargo.toml" ]; then
    cd "$here"
else
    # What was compiled before stays in target/, so an update builds faster.
    src=${XDG_CACHE_HOME:-$HOME/.cache}/zen-digit
    mkdir -p "$src"
    cd "$src"
    git init -q
    git fetch -q --depth 1 "$repo" "$branch"
    git checkout -qf --detach FETCH_HEAD
    git clean -qfd -e target
fi
echo "3/4  Building $(git log -1 --format='%h, %cs' 2>/dev/null || true) (the first time takes a while)"
# Each compiler job can need about 1.5 GB: fewer at once on a small virtual machine.
jobs=$(awk '/^MemTotal/ {n = int($2 / 1572864); print n < 1 ? 1 : n}' /proc/meminfo)
CARGO_BUILD_JOBS=$((jobs < $(nproc) ? jobs : $(nproc))) make
echo "4/4  Installing"
sudo make install
# Other apps use the same icons, unless another set was chosen.
if [ "${1:-}" != --original ] && [ "$(gsettings get org.gnome.desktop.interface icon-theme 2>/dev/null)" = "'Adwaita'" ] \
    && ! grep -qs '^icon_theme' "${XDG_CONFIG_HOME:-$HOME/.config}/digit/config.toml"; then
    gsettings set org.gnome.desktop.interface icon-theme Alkyon || true
fi
echo "Done. Log out and back in, and choose \"Hyprland with Alkyon\"."
