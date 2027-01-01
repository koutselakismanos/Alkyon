#!/usr/bin/env bash
# Called by make install. Stage on each destination filesystem so replacing a
# running program is a rename, even when /usr, /etc and PREFIX are separate.
set -euo pipefail
root=$1
prefix=$2
fonts=$3
icons=${4:-}
bin=$root$prefix/bin
share=$root$prefix/share
sessions=$root/usr/share/wayland-sessions
from=
if [[ $prefix != /usr ]]; then from=$prefix/bin/; fi
if [[ ! $prefix =~ ^/[a-zA-Z0-9_./+-]*$ ]]; then
    echo "Use an absolute PREFIX without spaces or quotes." >&2
    exit 1
fi

sources=() targets=() modes=()
add() {
    if [[ ! -f $2 || ! -s $2 || ! -r $2 ]]; then
        echo "Missing or unreadable $2. Run make first, without sudo." >&2
        exit 1
    fi
    if [[ -e $3 && ! -f $3 ]]; then
        echo "Expected a file at $3." >&2
        exit 1
    fi
    modes+=("$1")
    sources+=("$2")
    targets+=("$3")
}

# Source installs share login entries across prefixes. Package builds already
# have private build roots and need no system lock.
if [[ -z $root ]]; then
    exec 9</usr/share
    flock -n 9 || { echo "Another installation is in progress." >&2; exit 1; }
fi

if [[ ! -x target/release/alkyon ]]; then
    echo "Nothing is built yet. Run make first, without sudo." >&2
    exit 1
fi
for b in $BINS; do add 755 "target/release/$b" "$bin/$b"; done
add 755 target/release/alkyon-device-support "$root/usr/lib/alkyon/device-support"
add 755 data/session/alkyon-session "$bin/alkyon-session"
add 755 data/session/alkyon-migrate "$bin/alkyon-migrate"
# A package is updated by its package manager.
if [[ $prefix != /usr ]]; then add 755 data/session/alkyon-update "$bin/alkyon-update"; fi
add 644 data/wallpapers/Still.png "$share/backgrounds/alkyon-still.png"
for app in $APPS; do
    add 644 "data/applications/dev.alkyon.$app.desktop" "$share/applications/dev.alkyon.$app.desktop"
done
for icon in data/icons/hicolor/scalable/apps/*.svg; do
    add 644 "$icon" "$share/${icon#data/}"
done
for thumbnailer in data/thumbnailers/*.thumbnailer; do
    add 644 "$thumbnailer" "$share/thumbnailers/${thumbnailer##*/}"
done
add 644 data/shell/alkyon-done.sh "$root/etc/profile.d/alkyon-done.sh"
add 644 data/shell/alkyon-done.fish "$share/fish/vendor_conf.d/alkyon-done.fish"
if [[ -n $fonts ]]; then
    while read -r sum file url; do
        add 644 "$fonts/$file" "$share/fonts/alkyon/$file"
        echo "$sum  $fonts/$file" | sha256sum --check --quiet
    done < packaging/fonts.txt
fi
# Only a private copy of the repository has these.
for sound in data/sounds/mac/*.aif*; do
    if [[ -f $sound ]]; then add 644 "$sound" "$share/alkyon/sounds/${sound##*/}"; fi
done
if [[ ! -e $root/etc/pam.d/alkyon && ! -L $root/etc/pam.d/alkyon ]]; then
    add 644 data/pam/alkyon "$root/etc/pam.d/alkyon"
fi
for wm in hyprland niri; do
    add 644 "data/session/alkyon-$wm.desktop" "$sessions/alkyon-$wm.desktop"
done

stages=()
pending=0
cleanup() {
    local status=$? i dir target
    trap - EXIT
    trap '' INT TERM HUP
    set +e
    for ((i=${#stages[@]}-1; i>=0; i--)); do
        dir=${stages[i]}
        target=${targets[i]}
        # The rename consumed 'new' only if this file actually went live.
        if (( i < pending )) && [[ ! -e $dir/new ]]; then
            if [[ -e $dir/old || -L $dir/old ]]; then
                mv -fT -- "$dir/old" "$target" || {
                    echo "Could not restore $target. Previous file saved in $dir/old" >&2
                    continue
                }
            else
                rm -f -- "$target" || echo "Could not remove $target" >&2
            fi
        fi
        rm -rf -- "$dir"
    done
    exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

read -ra install_cmd <<< "$INSTALL"
for i in "${!targets[@]}"; do
    target=${targets[i]}
    mkdir -p -- "${target%/*}"
    dir=$(mktemp -d "${target%/*}/.alkyon-install.XXXXXXXX")
    stages+=("$dir")
    "${install_cmd[@]}" -m"${modes[i]}" -- "${sources[i]}" "$dir/new"
    if [[ $target == *.desktop && -n $from ]]; then
        sed -i "s|^Exec=alkyon-|Exec=${from}alkyon-|" "$dir/new"
    fi
    if [[ -e $target || -L $target ]]; then
        ln -PT -- "$target" "$dir/old"
    fi
done
for i in "${!targets[@]}"; do
    pending=$((i+1))
    mv -fT -- "${stages[i]}/new" "${targets[i]}"
done
pending=0

# The icon theme is thousands of files and links, so it goes in as one folder.
if [[ -n $icons && -f $icons/index.theme ]]; then
    mkdir -p -- "$share/icons"
    dir=$(mktemp -d "$share/icons/.alkyon-install.XXXXXXXX")
    stages+=("$dir")
    targets+=("$share/icons/Alkyon")
    cp -r --preserve=mode,links -- "$icons" "$dir/new"
    if [[ -e $share/icons/Alkyon ]]; then mv -T -- "$share/icons/Alkyon" "$dir/old"; fi
    if ! mv -T -- "$dir/new" "$share/icons/Alkyon"; then
        if [[ -e $dir/old ]]; then mv -T -- "$dir/old" "$share/icons/Alkyon"; fi
        exit 1
    fi
fi
