# <img src="docs/alkyon.svg" width="220" alt="Alkyon">

Our version of [Digit](https://github.com/altugcetin/digit) by altugcetin, under its MIT [licence](LICENSE).
The commands, settings folder and app ids are still called `alkyon`, so Alkyon's updates fit and settings carry over.

**What is different:** four hot corners, recent files that can be dragged out of the dock, a full-screen Workspaces
view with window pictures, speaking instead of typing in any app, a key on every window while Super is held, macOS-style
default shortcuts, app switching, quick questions answered in the launcher, a kingfisher at login, one set of icons for
every app ([Colloid](https://github.com/vinceliuice/Colloid-icon-theme) by vinceliuice, GPL-3.0, downloaded when building,
with our own on top),
and [Tether](https://github.com/zackb/tether) for the iPhone in place of KDE Connect.

**Install or update** on Fedora 44 or newer, with Hyprland already installed:

```bash
curl -fsSLO https://raw.githubusercontent.com/koutselakismanos/Alkyon/main/install.sh && bash install.sh
```

`bash install.sh --glass` rebuilds Liquid glass after a Hyprland update. `bash install.sh --iphone` adds Tether. `bash install.sh --original` puts plain Digit back.

**Convert files:** right-click a file in Files and choose Convert To, or drop it on Convert in the notch's Tray. Pictures
(iPhone photos too), video, sound, Word, Excel, PowerPoint, PDF, Markdown, web pages and e-books. FFmpeg, ImageMagick,
LibreOffice, Pandoc and Poppler do the work on this computer; `bash install.sh --convert` adds just those.

**3D and CAD files:** press Space on a STEP, IGES, STL, 3MF, OBJ, GLB or DXF file, then drag to turn it.
With KiCad installed (`sudo dnf install kicad`), its boards and schematics open the same way.

**Glass panels:** the tray, dock, launcher and menus are frosted glass. Settings > Appearance > Panels also has Solid, and
Liquid, which bends what is behind the edges. Liquid is drawn by [HyprGlass](https://github.com/hyprnux/hyprglass).
On niri the panels stay solid.

**Quick ask:** type a short question in the launcher (Super+Space), or `ask` and anything, and press Enter. A small model
on the computer answers, or Claude through your own Claude Code: choose in Settings > Spotlight. The first question
offers to set it up.

**Helper:** the kingfisher on the desktop leads your Claude Code and Codex projects. Press or hold Super+J (or click the
bird) and say or type what you want. It chooses the projects, asks or tells them, and brings back one answer. Questions
can only read a project; what may change something waits four seconds so you can stop it, and permissions come to you.
Settings > Spotlight > Helper has who decides (Claude, Codex or a local model) and the rest.

**Bring in a newer Digit:** `git pull --no-rebase https://github.com/altugcetin/digit main`. Git keeps our changes and
names the files where the two clash. Alkyon's own README follows.

---

<div align="center">

<a href="https://digit.rocks/"><img src="docs/wordmark.svg" width="152" alt="alkyon"></a>

**A Wayland desktop for Hyprland and niri, built with Rust and GTK 4.**

[digit.rocks](https://digit.rocks/) &emsp; [Install](#install) &emsp; [Shortcuts](https://digit.rocks/shortcuts/) &emsp; [Customize](https://digit.rocks/customize/) &emsp; [Issues](https://issues.digit.rocks/) &emsp; [Discord](https://discord.gg/A9VF7gcgNN)

</div>

![Alkyon desktop with the notch, Control Center and Fastfetch open](docs/assets/desktop.png)

## Highlights

### [Automate your desktop with Modes](https://digit.rocks/#modes)

Set up Gaming mode to change your wallpaper, silence notifications
and switch to performance mode. Turn it off to bring your usual settings back.
Modes can also start on a schedule, on a Wi-Fi network or while an app is open.

![Gaming mode changes the wallpaper, accent and power profile, then restores them](docs/assets/modes.webp)

### [Send files from the notch](https://digit.rocks/#tray)

Drag a file to the notch and drop it on a nearby phone or computer to send it
via LocalSend or, for an iPhone, [Tether](https://github.com/zackb/tether). You can also leave files in the tray, switch
windows and drag them into another app.

![A file is dragged onto a phone in the notch and the transfer completes](docs/assets/notch.webp)

### [Sync RGB lighting with your accent](https://digit.rocks/#colors)

Choose an accent or let Alkyon pick one from your wallpaper. With
[OpenRGB](docs/install.md#optional-rgb-lighting), supported devices can follow
each change. GTK and Qt apps can use the same palette.

### [Lyrics on your wallpaper](https://digit.rocks/#lyrics)

Watch the words move in time with your music. Alkyon reads local lyric files
and can look up missing lyrics on [lrc.red](https://lrc.red).

![Animated lyrics over a green mountain landscape](docs/assets/lyrics.webp)

### [Customize your desktop and compositor in Settings](https://digit.rocks/#yours)

Pick a surface, icon style or corner shape from a few handpicked presets in
**Appearance**. In **Windows**, preview layouts and animations, or set the gaps
between windows and around the screen with a single click.

![Scrolling through visual presets in Appearance, then layouts, gaps and effects in Windows](docs/assets/settings.webp)

You can also arrange monitors, remap shortcuts and set window rules.
**Your compositor config stays untouched.** Alkyon saves changes to
[its own Hyprland or niri config](https://digit.rocks/#compositor) under
`~/.config/alkyon/`. You can switch back to your usual session at login.

Alkyon also includes a menu bar, Spotlight search (files by name or by the words
inside them), Control Center, a lock screen, Files, Store, screenshots and a screen
recorder with instant replay.

## Install

Choose your distribution below or [get commands for your compositor](https://digit.rocks/install/).

<details>
<summary><strong>Arch Linux</strong> (AUR)</summary>

```bash
yay -S alkyon-git
```

If you don't have a compositor yet, run `yay -S alkyon-git hyprland` or
`yay -S alkyon-git niri` instead.

</details>

<details>
<summary><strong>Fedora 44+</strong> (COPR)</summary>

```bash
sudo dnf copr enable elrondforwin/digit
sudo dnf install alkyon-git
```

If neither compositor is installed, the package pulls in Hyprland.
For niri, use `sudo dnf install alkyon-git niri` in the second step.

</details>

<details>
<summary><strong>openSUSE Tumbleweed</strong> (COPR)</summary>

```bash
sudo zypper addrepo --refresh https://copr.fedorainfracloud.org/coprs/elrondforwin/digit-opensuse/repo/opensuse-tumbleweed/elrondforwin-digit-opensuse-opensuse-tumbleweed.repo
sudo zypper install alkyon-git
```

If neither compositor is installed, the package pulls in Hyprland.
For niri, use `sudo zypper install alkyon-git niri` in the second step.

</details>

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
git clone https://github.com/altugcetin/digit.git
cd alkyon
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

[Modes](https://digit.rocks/customize/#modes) &emsp; [Hooks](https://digit.rocks/customize/#hooks) &emsp; [Command line](https://digit.rocks/customize/#cli) &emsp; [Security](docs/security.md)

## Contributing

[Chat on Discord](https://discord.gg/A9VF7gcgNN) · [Issue tracker](https://issues.digit.rocks/) · [Report a bug or suggest a feature](https://github.com/altugcetin/digit/issues/new/choose) · [Contribution guide](CONTRIBUTING.md) · [Security guidelines](SECURITY.md)

Alkyon is [MIT licensed](LICENSE). Fonts and third-party components retain their own licenses.
