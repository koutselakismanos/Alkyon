#!/usr/bin/env bash
# Called by make icons. Puts together the "Alkyon" icon theme: our own icons over the app, file and
# folder icons of Colloid by vinceliuice (GPL-3.0), downloaded at one fixed commit, which Git checks.
# Only pictures are taken from it: none of its scripts run.
set -euo pipefail
out=$1
repo=https://github.com/vinceliuice/Colloid-icon-theme
commit=ceac6608ecd0e40025cbc2ebbd32bf0e0f4ebc6a
stamp="$commit $(cat "$0" data/icons/alkyon.theme data/icons/alkyon-*.svg data/icons/hicolor/scalable/apps/dev.alkyon.Store.svg | sha256sum | cut -d' ' -f1)"
[[ $(cat "$out/.made" 2>/dev/null || true) != "$stamp" ]] || exit 0

mkdir -p "${out%/*}"
work=$(mktemp -d "${out%/*}/.icons.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
echo "Downloading the Colloid icons"
git init -q "$work/src"
git -C "$work/src" fetch -q --depth 1 "$repo" "$commit"
git -C "$work/src" -c advice.detachedHead=false checkout -q FETCH_HEAD

new=$work/new
mkdir "$new"
for kind in apps places mimetypes devices; do
    mkdir "$new/$kind"
    cp -a "$work/src/src/$kind/scalable/." "$new/$kind/"
    cp -a "$work/src/links/$kind/scalable/." "$new/$kind/"
done
# Its links all point at a neighbour: anything else doesn't belong here.
find "$new" -type l -lname '*/*' -delete
own() { cp --remove-destination "$1" "$new/$2"; }
own data/icons/alkyon.theme index.theme
own data/icons/alkyon-trash.svg places/user-trash.svg
own data/icons/alkyon-trash-full.svg places/user-trash-full.svg
# Colloid's software shops carry the App Store's letter.
own data/icons/hicolor/scalable/apps/dev.alkyon.Store.svg apps/gnome-software.svg
find "$new" -xtype l -delete
# GTK blurs the pages' shadows far wider than they were drawn for and cuts them off in a box. A thin
# edge in the shadow's place looks the same everywhere and shows a white page on a light window.
find "$new/mimetypes" -type f -name '*.svg' -exec sed -i -z -E \
    's/(stdDeviation="([^"]*)".*)filter="url\([^)]*\)" opacity="\.15"/\1stroke="#000" stroke-width="\2" opacity=".3"/' {} +
find "$new" -type f ! -name '*.svg' ! -name index.theme -delete
own "$work/src/LICENSE" LICENSE-Colloid
echo "$stamp" > "$new/.made"
chmod -R u=rwX,go=rX "$new"
rm -rf -- "$out"
mv -T -- "$new" "$out"
