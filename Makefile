# Builds Alkyon and puts it in place: `make`, then `sudo make install`.
# Packages install with PREFIX=/usr and DESTDIR, so this is the one list of what goes where.

PREFIX ?= /usr/local
CARGO ?= cargo
CARGO_FLAGS ?= --locked
INSTALL ?= install
# Where the fonts are downloaded to and installed from; empty leaves them out.
FONTS ?= target/fonts
# The Alkyon icon theme, put together by `make icons`; left out when it isn't there.
ICON_THEME ?= target/icons/Alkyon

BINS := alkyon alkyonctl alkyon-settings alkyon-store alkyon-files alkyon-snap
APPS := Settings Store Files Snap
ICONS := $(notdir $(wildcard data/icons/hicolor/scalable/apps/*.svg))
FONT_FILES := $(shell cut -d' ' -f2 packaging/fonts.txt)
BIN = $(DESTDIR)$(PREFIX)/bin
SHARE = $(DESTDIR)$(PREFIX)/share
SESSIONS = $(DESTDIR)/usr/share/wayland-sessions
# A package's own files are left to the package.
PACKAGED = [ -z "$(DESTDIR)" ] && [ "$(PREFIX)" != /usr ] && [ -e /usr/bin/alkyon ]

all: build fonts icons

build:
	$(CARGO) build --release $(CARGO_FLAGS) -p alkyon-shell -p alkyonctl -p alkyon-settings -p alkyon-store -p alkyon-files -p alkyon-snap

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
	@if $(PACKAGED); then echo "Alkyon is installed from a package. Remove that first."; exit 1; fi
	@BINS="$(BINS)" APPS="$(APPS)" INSTALL="$(INSTALL)" bash packaging/install.sh "$(DESTDIR)" "$(PREFIX)" "$(FONTS)" "$(ICON_THEME)"
	@[ -n "$(DESTDIR)" ] || $(MAKE) --no-print-directory caches

uninstall:
	rm -f "$(SHARE)/backgrounds/alkyon-still.png"
	for b in $(BINS) alkyon-session alkyon-migrate alkyon-update; do rm -f "$(BIN)/$$b"; done
	rm -f "$(SHARE)/fish/vendor_conf.d/alkyon-done.fish"
	rm -f "$(SHARE)/thumbnailers/alkyon-pdf.thumbnailer" "$(SHARE)/thumbnailers/alkyon-video.thumbnailer"
	for f in $(APPS); do rm -f "$(SHARE)/applications/dev.alkyon.$$f.desktop"; done
	for f in $(ICONS); do rm -f "$(SHARE)/icons/hicolor/scalable/apps/$$f"; done
	rm -rf "$(SHARE)/icons/Alkyon" "$(SHARE)/alkyon/sounds"
	if [ -d "$(SHARE)/alkyon" ]; then rmdir --ignore-fail-on-non-empty "$(SHARE)/alkyon"; fi
	for f in $(FONT_FILES) 'ReadexPro[HEXP,wght].ttf' 'Rubik[wght].ttf'; do rm -f "$(SHARE)/fonts/alkyon/$$f"; done
	if [ -d "$(SHARE)/fonts/alkyon" ]; then rmdir --ignore-fail-on-non-empty "$(SHARE)/fonts/alkyon"; fi
	@if $(PACKAGED); then echo "The login sessions stay: they belong to Alkyon's package."; else $(MAKE) --no-print-directory uninstall-system; fi
	@[ -n "$(DESTDIR)" ] || $(MAKE) --no-print-directory caches

uninstall-system:
	rm -f "$(SESSIONS)/alkyon-hyprland.desktop" "$(SESSIONS)/alkyon-niri.desktop" "$(DESTDIR)/usr/lib/alkyon/device-support"
	rm -f "$(DESTDIR)/usr/local/lib/alkyon/hyprglass.so" "$(DESTDIR)/usr/local/lib/alkyon/hyprglass.version"
	if [ -d "$(DESTDIR)/usr/lib/alkyon" ]; then rmdir --ignore-fail-on-non-empty "$(DESTDIR)/usr/lib/alkyon"; fi
	@t="$(DESTDIR)/etc/profile.d/alkyon-done.sh"; if [ -f "$$t" ] && [ ! -L "$$t" ] && cmp -s data/shell/alkyon-done.sh "$$t"; then rm -f "$$t"; fi
	@t="$(DESTDIR)/etc/pam.d/alkyon"; if [ -f "$$t" ] && [ ! -L "$$t" ] && cmp -s data/pam/alkyon "$$t"; then rm -f "$$t"; fi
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
