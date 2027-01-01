#!/bin/bash
# Run by install.sh with sudo: takes away what an install under the old name, Digit, put on the system.
set -euo pipefail
[ ! -e /usr/bin/digit ] || exit 0
cd "$(dirname "$0")/.."
share=/usr/local/share
rm -f /usr/share/wayland-sessions/digit-{hyprland,niri}.desktop $share/backgrounds/digit-still.png
rm -f $share/applications/dev.digit.*.desktop $share/icons/hicolor/scalable/apps/dev.digit.*.svg
rm -rf $share/fonts/digit /usr/lib/digit /usr/local/lib/digit
if cmp -s data/pam/alkyon /etc/pam.d/digit; then rm -f /etc/pam.d/digit; fi
# Device rules that Settings had installed keep working under their new names.
for old in /etc/udev/rules.d/70-digit-*.rules; do
    [ -f "$old" ] || continue
    new=${old/digit/alkyon}
    [ ! -f "data/udev/${new##*/}" ] || { install -m 644 "data/udev/${new##*/}" "$new"; rm -f "$old"; }
done
# A desktop that is still running needs its programs until you log out; the next update removes them.
if pgrep -x digit >/dev/null; then
    echo "Digit is still running, so its programs stay until the next update."
else
    rm -f /usr/local/bin/{digit,digitctl,digit-settings,digit-store,digit-files,digit-snap,digit-session}
fi
