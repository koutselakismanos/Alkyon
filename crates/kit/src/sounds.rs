//! The small sounds for things you do: a screenshot, the Trash, the volume, the charger. Each one
//! plays only when its file is in the sounds folder, or was installed from data/sounds/mac.

use gtk::{gio, glib};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The switch for all of them, the finished-work chime too. On by default.
pub const KEY: &str = "ui_sounds";

pub const SCREENSHOT: &str = "screenshot";
pub const TRASH: &str = "trash";
pub const EMPTY_TRASH: &str = "empty-trash";
pub const VOLUME: &str = "volume";
pub const CHARGER: &str = "charger";
/// These two replace a sound Alkyon has.
pub const DONE: &str = "done";
pub const STARTUP: &str = "startup";

const KINDS: [&str; 7] = ["wav", "aiff", "aif", "flac", "ogg", "oga", "mp3"];
/// A held volume key repeats faster than the sound can be told apart.
const VOLUME_GAP: Duration = Duration::from_millis(90);

pub fn dir() -> PathBuf {
    glib::user_data_dir().join("alkyon/sounds")
}

pub fn on(t: &toml::Table) -> bool {
    crate::prefs::flag(t, KEY, true)
}

/// The file for `name`: yours from the sounds folder, else an installed one.
pub fn find(name: &str) -> Option<PathBuf> {
    find_in(&dir(), name).or_else(|| glib::system_data_dirs().iter().find_map(|d| find_in(&d.join("alkyon/sounds"), name)))
}

fn find_in(dir: &Path, name: &str) -> Option<PathBuf> {
    KINDS.iter().map(|kind| dir.join(format!("{name}.{kind}"))).find(|p| p.is_file())
}

/// Plays `name` if sounds are on and it has a file. From any thread.
pub fn play(name: &str) {
    let Some(file) = find(name) else { return };
    if on(&crate::prefs::read()) {
        play_file(&file);
    }
}

/// The volume's sound, at the new volume. Skipped while the last one is still starting.
pub fn volume() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let Ok(mut last) = LAST.lock() else { return };
        if last.is_some_and(|t| t.elapsed() < VOLUME_GAP) { return; }
        *last = Some(Instant::now());
    }
    play(VOLUME);
}

/// Plays it with PipeWire's player, or PulseAudio's where that is missing.
pub fn play_file(path: &Path) {
    let players: [&[&str]; 2] = [&["pw-play", "--media-role=Notification", "--latency=20ms"], &["paplay", "--property=media.role=event", "--latency-msec=20"]];
    let flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;
    for player in players {
        let argv: Vec<_> = player.iter().map(OsStr::new).chain([path.as_os_str()]).collect();
        if gio::Subprocess::newv(&argv, flags).is_ok() { return; }
    }
    eprintln!("alkyon: no sound: neither pw-play nor paplay is there");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_is_found_by_its_name_in_any_kind() {
        let dir = std::env::temp_dir().join(format!("alkyon-sounds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(find_in(&dir, TRASH), None);
        std::fs::write(dir.join("empty-trash.aif"), b"").unwrap();
        assert_eq!(find_in(&dir, TRASH), None);
        std::fs::write(dir.join("trash.aiff"), b"").unwrap();
        assert_eq!(find_in(&dir, TRASH), Some(dir.join("trash.aiff")));
        assert_eq!(find_in(&dir, EMPTY_TRASH), Some(dir.join("empty-trash.aif")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sounds_are_on_until_switched_off() {
        assert!(on(&toml::Table::new()));
        assert!(!on(&"ui_sounds = false".parse().unwrap()));
    }
}
