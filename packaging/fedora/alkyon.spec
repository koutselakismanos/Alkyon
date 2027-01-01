# Build with packaging/fedora/srpm.sh, which makes the two tarballs and fetches the fonts (packaging/fonts.txt).
# Line numbers are enough debug information; with all of it, compiling alkyon takes over 7 GB.
%global rustflags_debuginfo 1
# Cargo's own number for a release build, so more than one core works on alkyon.
%global rustflags_codegen_units 16
# openSUSE has no flags of its own for Rust.
%{!?build_rustflags:%global build_rustflags -Cdebuginfo=1 -Cstrip=none -Cforce-frame-pointers=yes}

# srpm.sh puts "snapshot" above this for alkyon-git, a build of any commit: its date and hash.
%global base 0.1.0

Name:           alkyon%{?snapshot:-git}
Version:        %{base}%{?snapshot:^%{snapshot}}
Release:        1%{?dist}
Summary:        A calm GTK4 desktop for Hyprland and niri

# Alkyon is MIT. The rest: the crates built into it, niri's icon (GPL) and the fonts (OFL, Apache).
License:        MIT AND Apache-2.0 AND Apache-2.0 WITH LLVM-exception AND ISC AND Unicode-3.0 AND (Apache-2.0 OR MIT) AND (Unlicense OR MIT) AND (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND (BSD-2-Clause OR Apache-2.0 OR MIT) AND GPL-3.0-or-later AND OFL-1.1
URL:            https://github.com/koutselakismanos/Alkyon
Source0:        alkyon-%{base}.tar.gz
# The crates in Cargo.lock, so the build needs no network.
Source1:        alkyon-%{base}-vendor.tar.zst
# Fedora has no Readex Pro or Material Symbols, and its Rubik is from 2020.
Source10:       ReadexPro.ttf
Source11:       OFL-ReadexPro.txt
Source12:       Rubik.ttf
Source13:       OFL-Rubik.txt
Source14:       MaterialSymbolsRounded.ttf
Source15:       MaterialSymbolsOutlined.ttf
Source16:       MaterialSymbolsSharp.ttf
Source17:       LICENSE-MaterialSymbols.txt

ExclusiveArch:  x86_64

BuildRequires:  cargo >= 1.97
BuildRequires:  rust >= 1.97
BuildRequires:  bash
BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  zstd
BuildRequires:  desktop-file-utils
BuildRequires:  pkgconfig(gtk4) >= 4.18
BuildRequires:  pkgconfig(gtk4-layer-shell-0) >= 1.2
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(xkbcommon)

# One of the two at a time; `dnf swap alkyon-git alkyon` changes over.
%if 0%{?snapshot:1}
Provides:       alkyon = %{version}-%{release}
Conflicts:      alkyon
%else
Conflicts:      alkyon-git
%endif

Requires(preun): /usr/bin/rpm
Requires:       hicolor-icon-theme
%if 0%{?suse_version}
Requires:       pam%{?_isa}
%else
Requires:       pam-libs%{?_isa}
%endif
Requires:       gvfs
Requires:       polkit
Requires:       upower
Requires:       playerctl
Requires:       wtype
Recommends:     hunspell-en-US
Recommends:     hunspell-en-GB
Recommends:     hunspell-el
Requires:       curl
Requires:       slurp
Requires:       xdg-desktop-portal-gtk

# A compositor: whichever is there already, and Hyprland when there is none. openSUSE has it,
# Fedora doesn't: without the lionheartp/Hyprland COPR, niri comes instead.
Recommends:     (hyprland or niri)
Suggests:       hyprland
Recommends:     (xdg-desktop-portal-gnome if niri)
Recommends:     (xwayland-satellite if niri)
Recommends:     (xdg-desktop-portal-hyprland if hyprland)
%if 0%{?suse_version}
# For X11 apps; Hyprland's package doesn't bring it here.
Recommends:     (xwayland if hyprland)
%else
Recommends:     (hyprland-guiutils if hyprland)
%endif

Recommends:     NetworkManager
Recommends:     bluez
Recommends:     pipewire-pulseaudio
Recommends:     wireplumber
Recommends:     PackageKit
Recommends:     flatpak
Recommends:     bubblewrap
Recommends:     f3d
Recommends:     f3d-python3
Recommends:     python3-ezdxf
Recommends:     python3-cairo
Recommends:     python3-pillow
Recommends:     python3-gobject
Recommends:     python3-numpy
Recommends:     /usr/bin/ffmpeg
Recommends:     ImageMagick
Recommends:     poppler-utils
Suggests:       pandoc
Suggests:       libreoffice
Recommends:     7zip
Recommends:     zip
Recommends:     unzip
Recommends:     tar
Recommends:     bzip2
Recommends:     wl-clipboard
Recommends:     kitty
Recommends:     cava
# Not in Fedora; comes along when an enabled repository has it.
Recommends:     gpu-screen-recorder
Recommends:     qt6ct
%if 0%{?suse_version}
Recommends:     power-profiles-daemon
Recommends:     PackageKit-backend-zypp
Recommends:     squashfs
Recommends:     libfuse2
Recommends:     gvfs-backends
Recommends:     breeze6-style
# pdftotext, for the words inside PDFs in Spotlight.
Recommends:     poppler-tools
%else
Recommends:     ppd-service
Recommends:     squashfs-tools
Recommends:     fuse-libs
Recommends:     gvfs-mtp
Recommends:     adw-gtk3-theme
Recommends:     plasma-breeze-qt6
Recommends:     plasma-breeze-common
Recommends:     poppler-utils
%endif

Suggests:       fwupd
Suggests:       tesseract
Suggests:       tether
Suggests:       libjxl-utils
Suggests:       gvfs-afc
Suggests:       gstreamer1-plugins-good
Suggests:       gstreamer1-plugin-libav
Suggests:       openrgb

%description
Alkyon is a desktop for the Hyprland and niri compositors: a notch, a dock,
Spotlight, Control Center, notifications and a lock screen, with its own
Settings, Files, Store and Screenshot apps. It adds "Hyprland with Alkyon" and
"niri with Alkyon" to the login screen and leaves your own compositor config
alone.

%prep
%autosetup -n alkyon-%{base} -a 1
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"
[source.vendored-sources]
directory = "vendor"
EOF

%build
export RUSTFLAGS='%{build_rustflags}'
ALKYON_BUILD_SOURCE=RPM make build CARGO_FLAGS='--frozen -j%{_smp_build_ncpus}'

%install
%make_install PREFIX=%{_prefix} FONTS=%{_sourcedir}

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/*.desktop

# Keep access rules across upgrades and swaps between alkyon and alkyon-git.
%preun
%if 0%{?snapshot:1}
other=alkyon
%else
other=alkyon-git
%endif
if [ "$1" -eq 0 ] && [ -x %{_prefix}/lib/alkyon/device-support ] && ! /usr/bin/rpm -q --quiet "$other"; then
    %{_prefix}/lib/alkyon/device-support cleanup || echo "Alkyon could not clean up all USB rules." >&2
fi

%files
%license LICENSE
%license %{_datadir}/fonts/alkyon/*.txt
%doc README.md
%{_bindir}/alkyon
%{_bindir}/alkyonctl
%{_bindir}/alkyon-files
%{_bindir}/alkyon-session
%{_bindir}/alkyon-settings
%{_bindir}/alkyon-snap
%{_bindir}/alkyon-store
%{_prefix}/lib/alkyon/
%{_datadir}/applications/dev.alkyon.*.desktop
%{_datadir}/backgrounds/alkyon-still.png
%{_datadir}/thumbnailers/alkyon-*.thumbnailer
%{_datadir}/fonts/alkyon/
%{_datadir}/icons/hicolor/scalable/apps/dev.alkyon.*.svg
%{_datadir}/wayland-sessions/alkyon-*.desktop
%config(noreplace) %{_sysconfdir}/pam.d/alkyon
