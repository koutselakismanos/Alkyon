#!/usr/bin/env bash
# Test source upgrades without altering the build tree or the real installation.
set -euo pipefail
export LC_ALL=C
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/target/release" "$tmp/mock"
cp Makefile "$tmp/"
ln -s "$PWD/data" "$PWD/packaging" "$tmp/"
cd "$tmp"
export DESTDIR="$tmp/root" PREFIX=/opt/alkyon FONTS=
for b in alkyon alkyonctl alkyon-settings alkyon-store alkyon-files alkyon-snap alkyon-device-support; do
    echo previous > "target/release/$b"
    chmod +x "target/release/$b"
done
make -s install
grep -Fxq 'Exec=/opt/alkyon/bin/alkyon-session niri' "$DESTDIR/usr/share/wayland-sessions/alkyon-niri.desktop"
echo custom > "$DESTDIR/etc/pam.d/alkyon"
rm "$DESTDIR/opt/alkyon/bin/alkyonctl"
cp -a "$DESTDIR" "$tmp/previous"
for file in target/release/*; do echo updated > "$file"; done

expect_failure() {
    if "$@" > "$tmp/log" 2>&1; then
        echo "Expected an installation failure" >&2
        exit 1
    fi
    diff -r "$tmp/previous" "$DESTDIR"
}

mv target/release/alkyon-settings missing
expect_failure make -s install
grep -q 'alkyon-settings' "$tmp/log"
mv missing target/release/alkyon-settings
mkdir fonts
echo damaged > fonts/ReadexPro.ttf
expect_failure make -s install FONTS=fonts
grep -q 'ReadexPro.ttf' "$tmp/log"

cat > mock/install <<'EOF'
#!/bin/bash
if [[ $3 == target/release/alkyon-settings ]]; then exit 47; fi
exec install "$@"
EOF
chmod +x mock/install
expect_failure make -s install INSTALL="$tmp/mock/install"
grep -q 'Error 47' "$tmp/log"

rm mock/install
export REAL_MV=$(command -v mv)
cat > mock/mv <<'EOF'
#!/bin/bash
if [[ $3 == */new && $4 == */alkyon-settings ]]; then
    grep -qx updated "$DESTDIR/opt/alkyon/bin/alkyon" || exit 1
    if [[ ${INTERRUPT:-} == yes ]]; then
        kill -TERM "$PPID"
        exec "$REAL_MV" "$@"
    fi
    exit 48
fi
exec "$REAL_MV" "$@"
EOF
chmod +x mock/mv
expect_failure env PATH="$tmp/mock:$PATH" make -s install
grep -q 'Error 48' "$tmp/log"
expect_failure env INTERRUPT=yes PATH="$tmp/mock:$PATH" make -s install
grep -q 'Error 143' "$tmp/log"

make -s install
grep -qx updated "$DESTDIR/opt/alkyon/bin/alkyon"
grep -qx custom "$DESTDIR/etc/pam.d/alkyon"
test -z "$(find "$DESTDIR" -name '.alkyon-install.*' -print -quit)"

# Only unchanged, regular device rules belong to the source uninstaller.
rules=$DESTDIR/etc/udev/rules.d
mkdir -p "$rules"
cp data/udev/70-alkyon-barracuda.rules "$rules/"
echo custom > "$rules/70-alkyon-barracuda-x-0550.rules"
ln -s "$PWD/data/udev/70-alkyon-barracuda-x-0552.rules" "$rules/70-alkyon-barracuda-x-0552.rules"
make -s uninstall
test ! -e "$rules/70-alkyon-barracuda.rules"
grep -qx custom "$rules/70-alkyon-barracuda-x-0550.rules"
test -L "$rules/70-alkyon-barracuda-x-0552.rules"
grep -qx custom "$DESTDIR/etc/pam.d/alkyon"
