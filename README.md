# <img src="docs/alkyon.svg" width="220" alt="Alkyon">

Our version of [Digit](https://github.com/altugcetin/digit) by altugcetin, under its MIT [licence](LICENSE).
Settings made while it was still called `digit` are copied over at the first login; the old folders stay as they were.

**What is different:** four hot corners, recent files that can be dragged out of the dock, a full-screen Workspaces
view with window pictures, speaking instead of typing in any app, a key on every window while Super is held, macOS-style
default shortcuts, app switching, quick questions answered in the launcher, a kingfisher at login, one set of icons for
every app ([Colloid](https://github.com/vinceliuice/Colloid-icon-theme) by vinceliuice, GPL-3.0, downloaded when building,
with our own on top),
and [Tether](https://github.com/zackb/tether) for the iPhone in place of KDE Connect.

**Install or update** on Fedora 44 or newer:

```bash
curl -fsSLO https://raw.githubusercontent.com/koutselakismanos/Alkyon/main/install.sh && bash install.sh
```

Without Hyprland or niri it also installs Hyprland, from the COPR
[lionheartp/Hyprland](https://copr.fedorainfracloud.org/coprs/lionheartp/Hyprland/). One that is already there keeps its version.

If GitHub shows Alkyon as private, that address doesn't work. Sign in once and use this instead:

```bash
sudo dnf -y install gh && gh auth login --hostname github.com --git-protocol https --web && gh auth setup-git
gh api repos/koutselakismanos/Alkyon/contents/install.sh -H "Accept: application/vnd.github.raw" > install.sh && bash install.sh
```

**Update and go back:** Settings > Updates has a button for each. In a terminal:

```bash
alkyon update             # shows what is new, builds it and installs it
alkyon update --check     # only looks
alkyon downgrade          # back to the version before, without building
alkyon downgrade --list   # every version kept here; add one to the command to pick it
```

Two earlier versions stay in `~/.local/share/alkyon/versions`. Once a day Alkyon looks for a new one and tells you; nothing
is installed until you ask. Settings > Updates > Look for updates every day turns that off. Your settings are not changed
by going back.

`bash install.sh --glass` rebuilds Liquid glass after a Hyprland update. `bash install.sh --iphone` adds Tether. `bash install.sh --original` puts plain Digit back.

**Convert files:** right-click a file in Files and choose Convert and Edit, or drop it on Convert in the notch's Tray. Pictures
(iPhone photos too), video, sound, Word, Excel, PowerPoint, PDF, Markdown, web pages and e-books. FFmpeg, ImageMagick,
LibreOffice, Pandoc and Poppler do the work on this computer; `bash install.sh --convert` adds just those.

**3D and CAD files:** press Space on a STEP, IGES, STL, 3MF, OBJ, GLB or DXF file, then drag to turn it.
With KiCad installed (`sudo dnf install kicad`), its boards and schematics open the same way.

**Downloads and screenshots:** both fly into Recent Files on the dock and are listed there. While something downloads its
icon has a bar; point at it for the name and how far it is. Firefox tells how big a download is, so it gets a percent.
Settings > Desktop > Dock > Show new files arriving turns the flying off. Reduce motion, which is on by itself without a
graphics card, turns it off too.

**Glass panels:** the tray, dock, launcher and menus are frosted glass. Settings > Appearance > Panels also has Solid, and
Liquid, which bends what is behind the edges. Liquid is drawn by [HyprGlass](https://github.com/hyprnux/hyprglass).
On niri the panels stay solid.

**File search:** type roughly what you remember in the launcher, typos and all, or words that are inside the file.
Enter opens it, Ctrl+Enter shows it in its folder. Settings > Spotlight has what it reads; the index stays on your
computer.

**Quick ask:** type a short question in the launcher (Super+Space), or `ask` and anything, and press Enter. A small model
on the computer answers, or Claude through your own Claude Code: choose in Settings > Spotlight. The first question
offers to set it up.

**Helper:** the kingfisher on the desktop leads your Claude Code and Codex projects. Press or hold Super+J (or click the
bird) and say or type what you want. It chooses the projects, asks or tells them, and brings back one answer. Questions
can only read a project; what may change something waits four seconds so you can stop it, and permissions come to you.
It needs the `claude` or `codex` command on this computer, and offers to set Claude Code up when neither is there.
Settings > Spotlight > Helper has who decides (Claude, Codex or a local model) and the rest.

**Bring in a newer Digit:** run `scripts/bring-digit.sh` on a branch. It renames what is new in Digit and merges it,
and Git names the files where the two clash.

### Building from source

<details>
<summary>Dependencies and build commands for all three distributions</summary>

You'll need Rust 1.97+, GTK 4.18+, gtk4-layer-shell 1.2+ and Wayland development
libraries. The commands below install Hyprland. For niri, replace
`hyprland xdg-desktop-portal-hyprland` with
`niri xdg-desktop-portal-gnome xwayland-satellite`.

**Arch Linux**

```bash
sudo pacman -S --needed git base-devel rust gtk4 gtk4-layer-shell \
  wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk \
  hyprland xdg-desktop-portal-hyprland
```

**Fedora 44+** (skip the COPR for niri)

```bash
sudo dnf copr enable lionheartp/Hyprland
sudo dnf install git make gcc cargo gtk4-devel gtk4-layer-shell-devel wayland-devel libxkbcommon-devel \
  wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk \
  hyprland xdg-desktop-portal-hyprland
```

**openSUSE Tumbleweed**

```bash
sudo zypper install git make gcc cargo gtk4-devel gtk4-layer-shell-devel wayland-devel libxkbcommon-devel \
  wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk \
  hyprland xdg-desktop-portal-hyprland xwayland
```

Build as your regular user, then install to `/usr/local`.

```bash
git clone https://github.com/koutselakismanos/Alkyon.git
cd Alkyon
make
sudo make install
```

</details>

See the [installation guide](docs/install.md) for optional packages, updates and removal.
[Compare Hyprland and niri](docs/compatibility.md#sessions) or
[troubleshoot a problem](docs/troubleshooting.md).

## First login

Log out and select **Hyprland with Alkyon** or **niri with Alkyon** on the login screen.

| Shortcut | Action |
| --- | --- |
| `Super+Space` or `Alt+Space` | Search apps, windows and files with Spotlight |
| `Super` | Tap for workspaces; hold for a key on every window |
| `Super+Tab` | Switch apps |
| ``Super+` `` | Switch this app's windows |
| `Super+N` | Open the notch |
| `Alt+C` | Open Control Center to switch modes |
| `Super+Shift+W` | Choose a wallpaper |
| `Alt+,` | Open Settings |
| `Super+K` | Show your shortcuts |

To add your own compositor rules, edit `~/.config/alkyon/hyprland/user.lua` or
`~/.config/alkyon/niri/user.kdl`. Alkyon loads your file last and never overwrites it.

## Contributing

[Report a bug or suggest a feature](https://github.com/koutselakismanos/Alkyon/issues/new/choose) · [Contribution guide](CONTRIBUTING.md) · [Security](docs/security.md)

Alkyon is [MIT licensed](LICENSE). Fonts and third-party components retain their own licenses.
