# Builds Digit and puts it in place: `make`, then `sudo make install`.
# Packages install with PREFIX=/usr and DESTDIR, so this is the one list of what goes where.

PREFIX ?= /usr/local
CARGO ?= cargo
CARGO_FLAGS ?= --locked
INSTALL ?= install
# Where the fonts are downloaded to and installed from; empty leaves them out.
FONTS ?= target/fonts
# The Alkyon icon theme, put together by `make icons`; left out when it isn't there.
ICON_THEME ?= target/icons/Alkyon

BINS := digit digitctl digit-settings digit-store digit-files digit-snap
APPS := Settings Store Files Snap
ICONS := $(notdir $(wildcard data/icons/hicolor/scalable/apps/*.svg))
FONT_FILES := $(shell cut -d' ' -f2 packaging/fonts.txt)
BIN = $(DESTDIR)$(PREFIX)/bin
SHARE = $(DESTDIR)$(PREFIX)/share
SESSIONS = $(DESTDIR)/usr/share/wayland-sessions
# A package's own files are left to the package.
PACKAGED = [ -z "$(DESTDIR)" ] && [ "$(PREFIX)" != /usr ] && [ -e /usr/bin/digit ]

all: build fonts icons

build:
	$(CARGO) build --release $(CARGO_FLAGS) -p digit-shell -p digitctl -p digit-settings -p digit-store -p digit-files -p digit-snap

fonts:
	@mkdir -p "$(FONTS)"
	@while read -r sum name url; do \
		echo "$$sum  $(FONTS)/$$name" | sha256sum --check --status 2>/dev/null && continue; \
		echo "Downloading $$name"; \
		curl -fsSL --proto '=https' -o "$(FONTS)/$$name.part" "$$url" || exit 1; \
		echo "$$sum  $(FONTS)/$$name.part" | sha256sum --check --quiet || exit 1; \
		mv -f "$(FONTS)/$$name.part" "$(FONTS)/$$name"; \
	done <packaging/fonts.txt

icons:
	@bash packaging/icons.sh "$(ICON_THEME)"

install:
	@if $(PACKAGED); then echo "Digit is installed from a package. Remove that first."; exit 1; fi
	@BINS="$(BINS)" APPS="$(APPS)" INSTALL="$(INSTALL)" bash packaging/install.sh "$(DESTDIR)" "$(PREFIX)" "$(FONTS)" "$(ICON_THEME)"
	@[ -n "$(DESTDIR)" ] || $(MAKE) --no-print-directory caches

uninstall:
	rm -f "$(SHARE)/backgrounds/digit-still.png"
	for b in $(BINS) digit-session; do rm -f "$(BIN)/$$b"; done
	rm -f "$(SHARE)/fish/vendor_conf.d/alkyon-done.fish"
	for f in $(APPS); do rm -f "$(SHARE)/applications/dev.digit.$$f.desktop"; done
	for f in $(ICONS); do rm -f "$(SHARE)/icons/hicolor/scalable/apps/$$f"; done
	rm -rf "$(SHARE)/icons/Alkyon"
	for f in $(FONT_FILES) 'ReadexPro[HEXP,wght].ttf' 'Rubik[wght].ttf'; do rm -f "$(SHARE)/fonts/digit/$$f"; done
	if [ -d "$(SHARE)/fonts/digit" ]; then rmdir --ignore-fail-on-non-empty "$(SHARE)/fonts/digit"; fi
	@if $(PACKAGED); then echo "The login sessions stay: they belong to Digit's package."; else $(MAKE) --no-print-directory uninstall-system; fi
	@[ -n "$(DESTDIR)" ] || $(MAKE) --no-print-directory caches

uninstall-system:
	rm -f "$(SESSIONS)/digit-hyprland.desktop" "$(SESSIONS)/digit-niri.desktop" "$(DESTDIR)/usr/lib/digit/device-support"
	rm -f "$(DESTDIR)/usr/local/lib/digit/hyprglass.so" "$(DESTDIR)/usr/local/lib/digit/hyprglass.version"
	if [ -d "$(DESTDIR)/usr/lib/digit" ]; then rmdir --ignore-fail-on-non-empty "$(DESTDIR)/usr/lib/digit"; fi
	@t="$(DESTDIR)/etc/profile.d/alkyon-done.sh"; if [ -f "$$t" ] && [ ! -L "$$t" ] && cmp -s data/shell/alkyon-done.sh "$$t"; then rm -f "$$t"; fi
	@t="$(DESTDIR)/etc/pam.d/digit"; if [ -f "$$t" ] && [ ! -L "$$t" ] && cmp -s data/pam/digit "$$t"; then rm -f "$$t"; fi
	@changed=no; for f in data/udev/*.rules; do \
		t="$(DESTDIR)/etc/udev/rules.d/$${f##*/}"; \
		if [ -f "$$t" ] && [ ! -L "$$t" ] && cmp -s "$$f" "$$t"; then rm -f "$$t" || exit 1; changed=yes; fi; \
	done; \
	if [ "$$changed" = yes ] && [ -z "$(DESTDIR)" ] && [ -S /run/udev/control ]; then /usr/bin/udevadm control --reload-rules; fi

caches:
	@if command -v fc-cache >/dev/null; then fc-cache "$(SHARE)/fonts" || :; fi
	@if command -v update-desktop-database >/dev/null; then update-desktop-database -q "$(SHARE)/applications" || :; fi
	@if [ -e "$(SHARE)/icons/hicolor/icon-theme.cache" ] && command -v gtk4-update-icon-cache >/dev/null; then gtk4-update-icon-cache -qtf "$(SHARE)/icons/hicolor" || :; fi
	@if [ -d "$(SHARE)/icons/Alkyon" ] && command -v gtk4-update-icon-cache >/dev/null; then gtk4-update-icon-cache -qtf "$(SHARE)/icons/Alkyon" || :; fi

.PHONY: all build fonts icons install uninstall uninstall-system caches
