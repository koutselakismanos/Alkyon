# Alkyon: security model

Alkyon runs as you, never as root. Whenever something needs more rights, a system
service or polkit asks for your password, and Alkyon itself never sees it. The one
exception is the lock screen, which has to check your password; it does that in a
separate process (see below).

## Settings

`alkyon-settings` changes the system, so it follows these rules without exception.

1. **Never root.** The app always runs as the logged-in user. It has no setuid bit, no `sudo`/`pkexec` wrapper and no helper daemon of its own.
2. **Privileged work goes through audited system services.** Packages are installed, removed and updated by PackageKit; firmware is read from fwupd. Both are D-Bus services that ask polkit for every privileged action, so authentication happens in the session's polkit agent and the app never sees a password.
3. **Trusted packages only.** Installs and driver switches set PackageKit's `only-trusted` flag: unsigned packages or untrusted repositories fail instead of installing.
4. **Preview before change.** Every removal, update and driver switch runs as a simulation first and shows the complete list of affected packages. Nothing changes until that list is confirmed.
5. **Protected core.** Removal is refused when the app or anything it would take with it belongs to the protected set (kernel, glibc, systemd, polkit, PackageKit, zypper/rpm, Mesa, NVIDIA driver packages, PipeWire, niri and others; see `crates/kit/src/guard.rs`). Removals that would pull in more than 40 packages are stopped too.
6. **No shells, no string commands.** External programs (`flatpak`, `alkyon`, a terminal) are started from argument lists. Flatpak application ids and PackageKit package ids are validated before use, and package ids are only ever ones PackageKit itself returned.
7. **One operation at a time.** A global lock prevents overlapping package transactions from the app.
8. **Rolling releases stay visible.** On Tumbleweed, Slowroll and MicroOS, system upgrades need `zypper dup`, which can ask about conflicts and vendor changes. The app opens it in a terminal so every question is seen and answered; the password goes to `sudo` there, never to the app.
9. **Desktop settings are plain files.** Alkyon's own options live in `~/.config/alkyon/config.toml`, written atomically (temporary file and rename).
10. **App theming is opt-in.** `theme_gtk` and `theme_qt` default to false. Alkyon does not change GTK/Qt configuration, desktop gsettings or toolkit session environment unless requested in Settings. The shell is the only toolkit theme writer; it snapshots original files and explicit gsettings values under `$XDG_STATE_HOME/alkyon/app-themes` (default `~/.local/state/alkyon/app-themes`) before enabling a toolkit, and restores them when disabled. Icon and window-button choices apply only on explicit changes in Settings.

### Optional device support

Settings and the shell request explicit consent before invoking the root-owned
`/usr/lib/alkyon/device-support` through `pkexec`. This one-shot executable ships
with Alkyon, has no setuid bit and uses the default polkit authorization.
Settings can enable or disable a compiled-in model key. On package removal,
the helper also accepts `cleanup` without arguments. This only removes regular
files whose paths and contents match the built-in rules.
It never executes a shell or reads rule content from the user's installation.
It checks the connected USB ID before enabling, refuses to overwrite custom
rules and removes only matching rule files. The rule grants active local
sessions raw HID access for that USB model. It applies to other applications
in those sessions too. Reconnect the receiver after disabling.


## Store

- **Flatpak** runs from an argument list. Flathub is added for your user, so its apps
  install without a password; a system-wide remote asks polkit.
- **Other distros:** system packages go through PackageKit with `only-trusted`, like Settings.
- **Arch:** packages are installed, removed and updated with `pkexec pacman`, so polkit
  asks for the password. pacman checks repository signatures as configured in
  `pacman.conf`. Package names starting with `-` are refused, and so is removing a
  package from the protected core above.
- **Local package files** (`.pkg.tar.*`, `.deb`, `.rpm`) opened in Store show what they
  are before installing. They are unsigned as a rule, so they install without the
  trusted-only check: `.deb` and `.rpm` through PackageKit, Arch packages with
  `pacman -U` (which accepts unsigned files by default). Only install files you trust.
- **AppImages** run as your user, like any program you download.

## Lock screen

- `alkyon lock` runs in a separate process named `alkyon-lock`. It owns the
  [Wayland session lock](https://wayland.app/protocols/ext-session-lock-v1)
  and can run without the shell. Restarting the shell leaves the locker running.
  The shell reconnects to a per-display status socket with no unlock command.
- Only the compositor's lock confirmation counts as locked. If session locking
  is unavailable, Alkyon reports failure. A preview never secures the session.
- The locker passes your password to a short-lived PAM helper (`alkyon auth`)
  through a pipe. Both wipe their password buffers. The helper disables core
  dumps and has a 30-second deadline. Alkyon looks for the `alkyon`, `swaylock`
  and `login` PAM service files in that order. No external locker is launched.
- With **Unlock GNOME Keyring** on, which is the default, the same helper then hands a
  password that was right to your own `gnome-keyring-daemon`, over its control
  socket and as GNOME's PAM module does, so the login keyring opens too. The
  socket and the process behind it must be yours. The password is in no argument,
  environment variable or log, and a preview never sends it. A keyring that
  refuses it or doesn't answer in 2 seconds stays closed, and the screen unlocks
  all the same.
- **Lock at login**, off by default, locks as the shell first starts in a session,
  before it draws anything. It is weaker than a login screen: see
  [Lock at login](#lock-at-login).
- With lock on sleep enabled, Alkyon cancels its own suspend request if the
  compositor hasn't confirmed the lock. For sleep requested elsewhere, the
  shell uses a [logind delay inhibitor](https://systemd.io/INHIBITOR_LOCKS/).
  The system can still suspend when the delay expires. The shell retries on
  resume if confirmation was missing.

### Lock at login

**This doesn't replace a display manager that asks for your password.** With automatic
login the session is already open, and Alkyon locks it from the inside. That keeps a
passer-by out. To protect the computer from someone with time alone with it, turn automatic
login off, and encrypt the disk.

- **There is a gap before the lock.** The compositor runs first, with its shortcuts and
  whatever it starts itself, until it confirms the lock. That is usually under a second, but up
  to about 15 while a lock fails and is tried again. Someone at the keyboard, or a USB device
  that types, can use it to open a program.
- **The shell has to start.** If Alkyon can't start, or crashes three times within a minute,
  nothing locks the session. The same goes for a compositor that starts without Alkyon.
- **The setting has to be readable.** If neither `config.toml` nor its last valid copy can be
  read, Alkyon uses its defaults, where this is off.
- **If the lock isn't confirmed** after three tries, Alkyon asks logind how the session was
  opened. After a login known to ask who you are (SDDM, GDM or LightDM without automatic login)
  the desktop opens and says that the lock failed. Any other session ends, including greetd's,
  which doesn't tell the two apart. Only if neither the compositor nor logind can end it does
  the desktop open unlocked, and it says so.
- **A crash doesn't skip it.** The session counts as locked only once the compositor confirmed
  it. A shell that crashes before that locks when it starts again.
- **Unlock GNOME Keyring** checks that your user runs the daemon, not which program it is. A
  malicious program already running as you could take its place and receive the password. Locking
  the screen later doesn't lock the keyring again.

### If the lock screen fails

A crashed locker can leave the session locked. Recovery depends on the
compositor. See [Frozen lock screen](troubleshooting.md#frozen-lock-screen)
for console access and recovery options.

## Speak to type

- Speech is recognised on this computer, in a separate process (`alkyon hear`).
- The sound is kept only in memory. It is never written to disk or sent anywhere.
- The engine and the model are downloaded once, over HTTPS, from sherpa-onnx's releases on
  GitHub, and checked against fixed SHA-256 checksums before they are installed.
- The text is typed without Enter or other control characters.

## Fixing what is typed

- Small mistakes and words in the wrong keyboard language are fixed by a separate process (`alkyon correct`),
  which is the session's input method. Apps tell it the text around the cursor of the field in use; it
  never gets the keys that are pressed.
- That text stays in memory and is replaced by the next. It is never written to disk, logged or sent.
- Password fields, and fields an app marks as private, are left alone.
- While there are words to pick from, Hyprland hands Esc to the shell instead of the app, for one press.
- When you take a fix back with Backspace, or keep a word with Esc, that one word is kept in
  `~/.local/share/alkyon/typing-words.txt`, so it isn't changed again. Settings > Keyboard shows these words.

## Helper

The helper (`crates/shell/src/helper.rs`) gives what you say to Claude Code and Codex projects on this computer.

- It runs your own `claude` and `codex` commands with your sign-in. It has no keys and reads none.
- A question goes to a copy of the conversation that can only read: Claude gets its Read, Grep and Glob tools alone, Codex
  its read-only sandbox.
- A request runs with the permissions that project already has in Claude Code or Codex. What those would ask about is
  asked in the bubble, and only a click on **Allow once** there allows it.
- What decides between projects has no tools in Claude, and a read-only sandbox in Codex. It gets what you said, your
  projects' names and latest titles, and the answers of the projects it asked, so one project's answer can reach another
  project and the other company. An answer written to mislead it could make it propose a request you didn't want. Such a
  request is shown for four seconds before it goes, and never goes while the bubble is closed. Turn
  **Settings > Spotlight > Helper > Send by itself** off to have everything wait for you.

## Polkit agent

Alkyon registers its own polkit authentication agent for the login session (`crates/shell/src/polkit.rs`).

- Only polkitd may start or cancel a request: the D-Bus sender is checked against the owner of `org.freedesktop.PolicyKit1`.
- The dialog takes the keyboard exclusively (layer-shell exclusive mode), so no other client receives what is typed, and it shows which process asked and for which action.
- The password is handed to polkit's own helper (`/run/polkit/agent-helper.socket`, or the setuid helper as a fallback) and never to polkitd or any other process by Alkyon. It is never written to disk or logs, and its buffer is overwritten right after it is sent.
- Three failed attempts end the request. Escape or Cancel dismisses it, and nothing runs.
- Set `polkit = false` in `config.toml` to leave authentication to another agent.

## Network

Alkyon has no account, no telemetry and no server of its own. This is what it sends, and
when. Whoever is asked also sees your IP address, as with any web request.

| What | Where | When | Off with |
|---|---|---|---|
| Title and artist of the song that plays | `lrc.red` | The Lyrics widget is on (it's off by default) and has no answer kept, nor the Sonora player, when it plays, a time for each word | **Look up online** in the widget's options, or the widget itself |
| Your city's name, then its coordinates | `open-meteo.com` | A city is set for the weather | Leaving the city empty |
| A request for the calendar, with the user name and password if you gave them | The addresses you subscribed to | Calendars are added, when you open the notch or the calendar, at most every 15 minutes (sooner after a failure) | Removing them in **Settings > Calendars** |
| A request for the cover | The address the player gives for it | A player shows art from the web | Hiding that player |
| A request for the speech engine and model | GitHub | You press **Download** under **Settings > Keyboard > Speak to type** | Not pressing it |
| A request for the picture | The address it was dragged from | You drop a picture from a browser on the tray | |
| Searches and requests for apps and updates | Your distribution's repositories, Flathub, the AUR, and GitHub or the address in an AppImage for its updates | You use Store or look for updates in Settings | |
| A question you ask | Claude, through your own Claude Code | **Settings > Spotlight > Answers from** is Claude (it's This computer by default), and you press Enter on a question; or you pick Continue in Claude | Answers from: This computer, which asks a model running here |
| What you tell the helper, your projects' names and latest titles, and their answers | Claude or OpenAI, through your own Claude Code or Codex | You say or type something to the helper | **Who decides**: This computer. The projects it uses still run in Claude Code or Codex |
| This computer's name, and the files you chose | Devices on your network, over LocalSend or Tether | You open the share panel, and send | |

A calendar's password is kept in `~/.local/share/alkyon/calendars.toml`, which only your user
can read. It isn't encrypted: other programs you run can read it, and so can anyone who can
read the disk, unless that is encrypted. Give Alkyon a user that can only read the calendar, or
an app password, where the server has them. `config.toml` has the address and the user name.
Some addresses are a secret by themselves, such as Google's private ones, so be careful with
who gets that file too. `curl` is told the address and password over a pipe, not in its
arguments, and doesn't take the password to another server when it's sent on, or from `https`
to `http`. An `http` address sends the password readable to anyone on the way; Settings says
so when you type one.

Lyrics are asked for by name, so only what is a song by one of these is asked for, in any player:

- It's a sound file on this computer (mp3, flac, ogg…). No other file ever is.
- It names an album.
- It's on a site for music (YouTube Music, Spotify, SoundCloud, Apple Music, Deezer, TIDAL,
  Bandcamp, Qobuz, Amazon Music). Chromium-based browsers don't tell the site.
- Its title says so ("Official Music Video", "Lyrics"), or its channel is a VEVO or "- Topic" one.

And what's asked for is kept narrow:

- Nothing longer than 10 minutes, and nothing whose length isn't known, but for sites for
  music in browsers that don't tell it. No Shorts on YouTube, where the browser tells the page.
- An answer is kept in `~/.cache/alkyon/lyrics`, so a song isn't asked for each time it
  plays. One without a time for each word is asked for again after
  14 days.
- Skipping through songs asks for 10 at most, and then for one every two seconds.
- Only addresses on `https://lrc.red/` are followed from its answers.
- Answers are read as text and never run. Requests use HTTPS only, with a limit on time and size.

## Files

- **Thumbnails** from other apps' thumbnailers run inside `bwrap`, with no network, a
  read-only `/usr` and `/etc`, a clean environment and access only to the one file
  being previewed. Without `bwrap` installed, those thumbnails are skipped.
- **Words inside files**, for Spotlight, are read by `alkyon index`, a process of its own.
  `pdftotext` reads PDFs in the same kind of sandbox, one file at a time; without `bwrap`
  or `pdftotext` PDFs are left out. The index is in `~/.cache/alkyon/search`, readable only by
  you, and holds the words of your files, and the whole text of PDF and Office files. Turning
  off Search inside files deletes it.
- **3D and CAD files** are read by F3D, and DXF drawings by ezdxf, and KiCad files by `kicad-cli`, in the same kind of sandbox,
  which hands back pixels only. In Quick Look it may also use the graphics card (`/dev/dri` and
  a read-only `/sys`). OBJ, glTF, FBX, Collada, 3DS and KiCad files name other files next to them, so for
  those the sandbox sees their folder, read-only.
- **"Show in folder"** requests from other apps (`org.freedesktop.FileManager1`) are
  answered only while Alkyon runs. The paths they send are opened as files, never run.
