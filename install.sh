#!/bin/bash
# Installs Alkyon on Fedora 44 or newer, and Hyprland when neither it nor niri is there.
# Alkyon is our version of Digit (https://digit.rocks, MIT).
#   install.sh              build and install it, or update it
#   install.sh --update     what "alkyon update" runs in the new version: only what changed, no converters or glass
#   install.sh --original   the newest Digit without our changes
#   install.sh --convert    only adds the programs that convert files, about 500 MB to download when you have none.
#                           MP4 and iPhone photos need RPM Fusion (https://rpmfusion.org), which it adds as well
#   install.sh --glass      only builds HyprGlass (https://github.com/hyprnux/hyprglass, BSD) for the Liquid panels;
#                           run it again when a Hyprland update turns them back to Frosted
#   install.sh --iphone     only adds Tether (https://github.com/zackb/tether, MIT), which links an iPhone
# Inside a clone it builds that clone. On its own it downloads Alkyon first.
set -euo pipefail
repo=https://github.com/koutselakismanos/Alkyon
branch=${ALKYON_BRANCH:-main}
self=$(realpath "$0")
here=$(dirname "$self")
case ${1:-} in
    ''|--update|--original|--convert|--glass|--iphone) ;;
    *) echo "Usage: install.sh [--update | --original | --convert | --glass | --iphone]" >&2; exit 2 ;;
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

if [ "${1:-}" = --convert ]; then
    sudo dnf -y install ImageMagick ImageMagick-heic pandoc-cli poppler-utils \
        libreoffice-writer libreoffice-calc libreoffice-impress libreoffice-pdfimport
    command -v ffmpeg >/dev/null || sudo dnf -y install ffmpeg-free
    # Fedora leaves out the parts that write H.264 and read an iPhone's HEIC photos.
    rpm -q rpmfusion-free-release >/dev/null || sudo dnf -y install \
        "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm"
    sudo dnf -y install libheif-freeworld
    # RPM Fusion's own ffmpeg has them already.
    if rpm -q ffmpeg-free >/dev/null; then sudo dnf -y install libavcodec-freeworld; fi
    exit 0
fi

# Each compiler job can need about 1.5 GB: fewer at once on a small virtual machine.
jobs=$(awk '/^MemTotal/ {n = int($2 / 1572864); print n < 1 ? 1 : n}' /proc/meminfo)
jobs=$((jobs < $(nproc) ? jobs : $(nproc)))

if [ "${1:-}" = --glass ]; then
    version=$(Hyprland --version 2>/dev/null | sed -n '1s/[^0-9]*\([0-9]\+\.[0-9]\+\.[0-9]\+\).*/\1/p' || true)
    [ -n "$version" ] || { echo "Hyprland isn't installed, so there is nothing to build Liquid glass for." >&2; exit 1; }
    # hyprland-devel can come with a newer Hyprland: this takes the one that fits the Hyprland that is there.
    sudo dnf -y install --exclude=hyprland git make gcc-c++ hyprland-devel pixman-devel libdrm-devel wayland-devel
    src=${XDG_CACHE_HOME:-$HOME/.cache}/alkyon-glass
    mkdir -p "$src"
    cd "$src"
    git init -q
    git fetch -q --depth 1 https://github.com/hyprnux/hyprglass main
    # A plugin only fits the Hyprland it was made for: HyprGlass lists which of its versions goes with which.
    commit=$(git show FETCH_HEAD:hyprpm.toml | sed -n "s/.*\"\([0-9a-f]\{40\}\)\"\], # hyprland ${version//./\\.} -> .*/\1/p" | tail -n 1)
    [ -n "$commit" ] || { echo "HyprGlass has no version for Hyprland $version yet. Panels stay Frosted until it does." >&2; exit 1; }
    lib=/usr/local/lib/alkyon
    made="$commit for $(Hyprland --version 2>/dev/null | sha256sum | cut -c1-16)"
    if [ -f $lib/hyprglass.so ] && [ "$(cat $lib/hyprglass.version 2>/dev/null)" = "$made" ]; then
        echo "HyprGlass is already built for this Hyprland."
        exit 0
    fi
    git fetch -q --depth 1 https://github.com/hyprnux/hyprglass "$commit"
    git checkout -qf --detach "$commit"
    make -s clean
    echo "Building HyprGlass for Hyprland $version"
    make -s -j"$jobs"
    sudo install -D -m 755 hyprglass.so $lib/hyprglass.so
    echo "$made" | sudo tee $lib/hyprglass.version >/dev/null
    echo "Done. Choose Liquid in Settings > Appearance > Panels."
    exit 0
fi

if rpm -q digit digit-git >/dev/null 2>&1; then
    echo "Digit is installed as a package. Remove it first: sudo dnf remove digit digit-git" >&2; exit 1
fi
gui=${ALKYON_GUI:-}
# Settings asks for the password in a window, and reads what is going on from these lines.
as_root() { if [ -n "$gui" ]; then pkexec "$@"; else sudo "$@"; fi; }
stage() { if [ -n "$gui" ]; then printf 'stage\t%s\n' "$1"; else echo "$2"; fi; }
stage tools "1/4  Tools"
tools=(git make gcc cargo gtk4-devel gtk4-layer-shell-devel wayland-devel pam-devel \
    wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk tar bzip2 \
    bubblewrap 7zip zip unzip poppler-utils f3d f3d-python3 python3-ezdxf python3-cairo python3-pillow \
    python3-gobject python3-numpy libxkbcommon-devel hunspell-en-US hunspell-en-GB hunspell-el)
if [ "${1:-}" != --update ]; then
    sudo dnf -y install "${tools[@]}"
    if ! command -v Hyprland >/dev/null && ! command -v niri >/dev/null; then
        echo "Hyprland, from the COPR lionheartp/Hyprland: Fedora has none of its own"
        sudo dnf -y install dnf5-plugins
        sudo dnf -y copr enable lionheartp/Hyprland
        sudo dnf -y install hyprland xdg-desktop-portal-hyprland
    elif command -v Hyprland >/dev/null && ! rpm -q xdg-desktop-portal-hyprland >/dev/null; then
        # Liquid glass only fits the Hyprland it was built for, so the one that is there stays as it is.
        sudo dnf -y install --exclude=hyprland xdg-desktop-portal-hyprland \
            || echo "xdg-desktop-portal-hyprland, which shares the screen with other apps, has no version here for your Hyprland. Everything else works without it."
    fi
else
    # Asked for only when this version needs something new.
    missing=()
    for tool in "${tools[@]}"; do rpm -q --whatprovides "$tool" >/dev/null 2>&1 || missing+=("$tool"); done
    [ ${#missing[@]} = 0 ] || as_root dnf -y install "${missing[@]}" || { echo "What this version needs wasn't installed, so nothing changed." >&2; exit 1; }
fi
# Files shows a frame of each video with it.
command -v ffmpeg >/dev/null || as_root dnf -y install ffmpeg-free || echo "Videos show no preview in Files until ffmpeg is installed." >&2
stage source "2/4  Source"
if [ "${1:-}" = --original ]; then repo=https://github.com/altugcetin/digit; branch=main; fi
if [ "${1:-}" != --original ] && [ -f "$here/crates/shell/Cargo.toml" ]; then
    cd "$here"
else
    # What was compiled before stays in target/, so an update builds faster.
    src=${XDG_CACHE_HOME:-$HOME/.cache}/alkyon-src
    mkdir -p "$src"
    cd "$src"
    git init -q
    git fetch -q --depth 1 "$repo" "$branch"
    git checkout -qf --detach FETCH_HEAD
    git clean -qfd -e target
fi
stage build "3/4  Building $(git log -1 --format='%h, %cs' 2>/dev/null || true) (the first time takes a while)"
# Settings reads how far it is from Cargo's own bar.
[ -z "$gui" ] || export CARGO_TERM_PROGRESS_WHEN=always CARGO_TERM_PROGRESS_WIDTH=100
CARGO_BUILD_JOBS=$jobs make || { echo "The new version couldn't be built, so nothing changed." >&2; exit 1; }
# Kept, so "alkyon downgrade" can put it back later without building.
if [ "${1:-}" != --original ]; then bash data/session/alkyon-update keep; fi
stage install "4/4  Installing"
as_root make -s -C "$PWD" install || { echo "It wasn't installed, so nothing changed." >&2; exit 1; }
if [ "${1:-}" = --update ]; then exit 0; fi
if [ "${1:-}" != --original ]; then sudo bash packaging/remove-digit.sh; fi
# Other apps use the same icons, unless another set was chosen.
if [ "${1:-}" != --original ] && [ "$(gsettings get org.gnome.desktop.interface icon-theme 2>/dev/null)" = "'Adwaita'" ] \
    && ! grep -qs '^icon_theme' "${XDG_CONFIG_HOME:-$HOME/.config}/alkyon/config.toml" "${XDG_CONFIG_HOME:-$HOME/.config}/digit/config.toml"; then
    gsettings set org.gnome.desktop.interface icon-theme Alkyon || true
fi
if [ "${1:-}" != --original ]; then
    echo "The programs that convert files (big the first time)"
    bash "$self" --convert || echo "Not every format can be converted yet. Try again with: bash install.sh --convert"
    bash "$self" --glass || echo "Liquid glass isn't there this time. Everything else is, with Frosted panels."
fi
name=Alkyon
if [ "${1:-}" = --original ]; then name=Digit; fi
wm=Hyprland
command -v Hyprland >/dev/null || wm=niri
echo "Done. Log out and back in, and choose \"$wm with $name\"."
