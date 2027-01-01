# Troubleshooting Alkyon

If you cannot reach the desktop, choose your previous session at the login
screen. Alkyon keeps its Hyprland and niri configuration separate. You can
diagnose a failed login from another session without uninstalling Alkyon.

- [Missing login entry](#missing-login-entry)
- [Black screen or missing shell](#black-screen-or-missing-shell)
- [Broken configuration](#broken-configuration)
- [Frozen lock screen](#frozen-lock-screen)
- [Graphics and scaling](#graphics-and-scaling)
- [Sound, Wi-Fi and Bluetooth](#sound-wi-fi-and-bluetooth)
- [Screen sharing and recording](#screen-sharing-and-recording)
- [App themes](#app-themes)
- [Reporting a problem](#reporting-a-problem)

## Start here

From a terminal in the affected session, run these as your regular user.

```sh
alkyon --version
alkyon doctor
```

**Settings → About → Copy diagnostics** copies the same text report.
Use `alkyon doctor --json` for scripts. Outside the affected session, the report
describes the session you are currently using. An unknown compositor or an
unreachable shell is expected on a text console.

| Result | Meaning |
| --- | --- |
| Shell reachable | Alkyon accepted a socket connection. Run `alkyon msg status` to check whether it answers. |
| Service on demand | D-Bus can start the service when requested. |
| Service unavailable | The service has no active or activatable name on that bus. |
| Service unknown | Alkyon could not determine the state. Check again inside the desktop session. |
| Program missing | The executable was absent from the reporting process's search path. [Optional tools](install.md#optional-packages) only affect particular features. |

## Missing login entry

Check the session files and the executable for the compositor you installed.

```sh
ls /usr/share/wayland-sessions/alkyon-*.desktop
command -v alkyon-session
command -v Hyprland
command -v niri
```

You only need one compositor. The login entries use `TryExec`, so a login
manager can hide the entry for a missing compositor. A source installation
with a custom prefix can use an absolute path for `alkyon-session`. Check the
`Exec` line if it is outside your search path. If the files are missing,
follow the [installation guide](install.md) for your original install method.

If the version looks old after an update, run `type -a alkyon alkyon-settings`
in Bash or Zsh. An [older local installation](install.md#coming-from-installsh)
can take precedence over the package.

## Black screen or missing shell

Alkyon sessions start the shell through `alkyonctl supervise`. The supervisor
(`alkyon-watch`) restarts the shell after an unexpected exit, waiting one
second after the first crash and two after the second. Three crashes within
60 seconds stop automatic recovery. A normal exit or SIGTERM stops the shell.
The supervisor leaves the independent lock process alone.

Check `alkyon doctor` for the last recorded shell crash and the
[shell log](#reporting-a-problem) for context. The report persists across
logins. A running shell that stops responding requires manual intervention.

1. If a terminal opens, run `alkyon msg status`. If it answers, avoid starting
   another shell. Check whether the problem affects every monitor.
2. If the shell is missing, check `pgrep -a -x alkyon`. Only if no instance is
   running and `pgrep -x alkyon-watch` is empty, try `alkyonctl supervise` in a
   terminal **inside the unlocked Alkyon session**. Use `alkyon` for a single run.
   Leave the terminal open to see startup errors.
3. If the session exits immediately, return to your previous desktop and
   [check the log](#reporting-a-problem). If the screen went blank after
   locking or resuming, follow [Frozen lock screen](#frozen-lock-screen).

If the problem started after editing compositor settings, run the commands
for your session from a terminal. Preparation refreshes Alkyon's generated
files and preserves your user overrides.

**Hyprland**

```sh
alkyon-settings --prepare-session hyprland
hyprctl configerrors
```

`hyprctl configerrors` queries the running Hyprland instance. Only use it
inside the affected session. If login fails, inspect the startup log instead.

**niri**

```sh
alkyon-settings --prepare-session niri
niri validate -c "${XDG_CONFIG_HOME:-$HOME/.config}/alkyon/niri/config.kdl"
```

## Broken configuration

At login, Alkyon prepares the compositor includes in a temporary directory.
If preparation fails, the launcher checks that the previous entry and its
required files are present and readable. If files are missing, it starts
the normal compositor session without Alkyon. This check cannot detect syntax
errors in custom files.

If you just edited `hyprland/user.lua` or `niri/user.kdl`, undo that change
first. These files live under `${XDG_CONFIG_HOME:-$HOME/.config}/alkyon` and
load after Alkyon's generated files.

When the shell loads valid preferences, it saves a private copy in
`config.toml.last-good`. If `config.toml` becomes invalid, Alkyon uses that copy
even after a restart. Settings and the Hyprland and niri generators read the
same fallback. Run `alkyon doctor` to check both files without printing values.

Choose **Open Config** to fix the file yourself or **Restore Backup** to
replace it with the last valid copy. Alkyon keeps the damaged file as
`config.toml.broken-<timestamp>`. Treat these files as private. Restore is
unavailable for symlinks or without a valid backup. Removing `config.toml`
starts Alkyon with defaults.

To test default preferences, log out of Alkyon and close its companion apps.
From another session, move **only** the preferences file aside. Skip this if
the file does not exist. If possible, turn off app theming before the test.

```sh
cd "${XDG_CONFIG_HOME:-$HOME/.config}/alkyon" &&
  backup=$(mktemp -d ./prefs-backup.XXXXXX) &&
  mv config.toml "$backup/config.toml" &&
  printf 'Backup saved in %s\n' "$backup"
```

Log back into Alkyon. This leaves custom compositor files, state and caches
in place. To restore your preferences, log out again, save any newly created
`config.toml` under a different name and move the original file back from the
printed backup directory.

## Frozen lock screen

A blank screen after a lock or resume can still mean the session is locked.
Check the keyboard layout and Caps Lock if the password prompt responds.
Never paste your password into a terminal command or issue.

If the shell is running, `alkyon msg status` reports `lock_state`. Wait for
`locked` before leaving the machine. A request can still be `starting`.
A `failed` result means the shell could not confirm the lock or lost its
connection to the locker. The compositor may still be holding the lock.

Restarting the shell reconnects to a running locker. If the locker dies
while locked, the shell tries to start a replacement on niri. On Hyprland,
Alkyon leaves the compositor's session lock recovery settings unchanged.

If the prompt has stopped responding, switch to a text console (for example,
Ctrl+Alt+F3) and log in as your user. Use `loginctl list-sessions` to identify
your graphical session. Check the shell log and your compositor's recovery
instructions. The [Wayland session lock protocol](https://wayland.app/protocols/ext-session-lock-v1)
leaves recovery after a locker crash to the compositor. Starting another
locker on a guessed display cannot guarantee access.

As a last resort, ending the affected graphical session or rebooting returns
you to a fresh login. **Unsaved work can be lost.** If the lock never engaged,
stay with the machine or log out before leaving it unattended.

## Graphics and scaling

For flicker, seams or a misplaced panel, record the resolution, refresh rate
and scale of each screen. Try 100% scale on the affected display, then restore
the original value. With multiple monitors, note whether moving the same
window to another display changes the symptom. See the
[known scaling report](compatibility.md#known-reports).

On NVIDIA systems, check the driver in `alkyon doctor`. If the problem started
after enabling Alkyon's NVIDIA variables, run `alkyon-settings --nvidia-env off`
and start a fresh Alkyon session. Restore the previous setting with
`alkyon-settings --nvidia-env on` and log in again. This changes session
variables only. It does not install a driver or select a GPU.

## Sound, Wi-Fi and Bluetooth

- **Sound** — Check the output and mute state in Control Center. If WirePlumber
  is installed, `wpctl status` lists devices and the default sink. On systemd
  systems, inspect `systemctl --user status pipewire pipewire-pulse wireplumber`.
  Some systems use PulseAudio directly.
- **Wi-Fi** — Check NetworkManager in `alkyon doctor`. If available,
  `nmcli device status` shows whether it manages the adapter. A connection
  managed by another network service may work without appearing in Alkyon.
- **Bluetooth** — Check Bluetooth in `alkyon doctor`. If BlueZ tools are
  installed, `bluetoothctl show` should list a controller and its power state.
  A running service alone does not confirm that an adapter is present.

Keep network names, addresses and paired device details out of public reports.

## Screen sharing and recording

If a browser never opens the sharing picker, check Desktop portal in
`alkyon doctor` and the [backend for your session](compatibility.md#sessions).
On systemd systems, inspect `systemctl --user status xdg-desktop-portal pipewire`.
After changing portal packages, log out and back in, then retry in a fresh
browser session. If only one window is blank, check its screen sharing rules.

For Alkyon's recorder, run `command -v gpu-screen-recorder` and
`alkyon msg record status`. If recording fails, check that the destination
folder is writable and has free space. Report whether the failure affects a
whole screen, a region or a window selected in the system picker.

## App themes

Check **Theme GTK apps** and **Theme Qt apps** in Settings. Verify the
[theme packages](install.md#optional-packages) for your distribution, then
reopen the affected app. Some apps supply their own styling. To revert,
disable the corresponding toggle while Alkyon is running. Keep the backups
in `${XDG_STATE_HOME:-$HOME/.local/state}/alkyon/app-themes` until you have
verified the result.

## Reporting a problem

For a compositor-started shell, check the most recent messages locally.

```sh
tail -n 80 "${XDG_CACHE_HOME:-$HOME/.cache}/alkyon/shell.log"
```

The previous log is `shell.log.old` in the same directory. A shell started
from a terminal may print errors there instead. If the shell never started,
the log may be absent or from an earlier session. Check timestamps.

[Choose an issue form](https://github.com/koutselakismanos/Alkyon/issues/new/choose).
Include the steps, expected result, diagnostics and last working version if
known. Review the report before sharing. Include only relevant log lines and
remove private paths, window titles, credentials and device identifiers.
Keep [security-sensitive details](../SECURITY.md) out of public issues.
