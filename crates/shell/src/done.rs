//! Long work that ends: commands in a terminal (their shell reports them) and downloads. Also
//! the chime for every notification that says something finished.

use crate::app::App;
use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

const CHIME: &[u8] = include_bytes!("../../../data/sounds/done.wav");
/// A command is long from here on.
const COMMAND: u64 = 30;
/// The name downloads report under; the dock marks Recent Files with it.
pub const DOWNLOADS: &str = "Downloads";

pub fn chime() {
    if !kit::sounds::on(&kit::prefs::read()) {
        return;
    }
    if let Some(own) = kit::sounds::find(kit::sounds::DONE) {
        return kit::sounds::play_file(&own);
    }
    let path = glib::user_runtime_dir().join("alkyon-done.wav");
    if !path.exists() && kit::atomic::write(&path, CHIME).is_err() {
        return;
    }
    kit::sounds::play_file(&path);
}

/// Programs you sit in: leaving one is not something finishing.
const SESSIONS: [&str; 22] = ["vim", "nvim", "vi", "nano", "hx", "emacs", "less", "more", "man", "ssh", "mosh", "top", "htop", "btop", "tmux", "screen", "zellij", "watch", "tail", "claude", "codex", "lazygit"];
/// A session only when started on their own: `python` is a prompt, `python build.py` is work.
const PROMPTS: [&str; 8] = ["python", "python3", "node", "bash", "zsh", "fish", "sh", "sqlite3"];

fn worth_saying(command: &str) -> bool {
    let mut words = command.split_whitespace().skip_while(|w| matches!(*w, "sudo" | "env" | "time" | "nice") || w.contains('=') || w.starts_with('-'));
    let Some(first) = words.next() else { return false };
    let program = first.rsplit('/').next().unwrap_or(first);
    !SESSIONS.contains(&program) && !(PROMPTS.contains(&program) && words.next().is_none())
}

fn took(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

fn line(command: &str) -> String {
    let flat = command.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 60 { flat } else { format!("{}…", flat.chars().take(59).collect::<String>()) }
}

/// `alkyon msg done <status> <seconds> <shell pid> <command…>`.
pub async fn command(app: &Rc<App>, words: &[String]) -> String {
    let number = |i: usize| words.get(i).and_then(|w| w.parse::<u64>().ok());
    let (Some(status), Some(seconds), Some(pid)) = (number(0), number(1), number(2)) else { return "done <status> <seconds> <pid> <command>".into() };
    let command = words.get(3..).unwrap_or_default().join(" ");
    // 130: stopped with Ctrl+C, which you saw.
    if seconds < COMMAND || status == 130 || !worth_saying(&command) {
        return "ok".into();
    }
    let window = gio::spawn_blocking(move || {
        let family = crate::quit::ancestors(pid as u32);
        let windows = kit::wm::windows();
        family.iter().find_map(|p| {
            let mut own = windows.iter().filter(|w| w.pid == Some(*p)).peekable();
            own.peek()?;
            let own: Vec<_> = own.collect();
            Some((own[0].app_id.clone(), own.iter().any(|w| w.focused)))
        })
    })
    .await
    .ok()
    .flatten();
    if window.as_ref().is_some_and(|(_, focused)| *focused) {
        return "ok".into();
    }
    let id = window.map(|w| w.0).unwrap_or_default();
    let list = app.apps.list();
    let entry = app.apps.find(&id).and_then(|i| list.get(i));
    let name = entry.map_or("Terminal".to_string(), |e| e.name.clone());
    let desktop = entry.map_or(String::new(), |e| e.id.trim_end_matches(".desktop").to_string());
    let summary = if status == 0 { "Finished" } else { "Failed" };
    kit::done::notify(&name, &desktop, summary, &format!("{} · {}", line(&command), took(seconds)));
    "ok".into()
}

/// A browser's name for a file it is still writing.
fn partial(name: &str) -> bool {
    [".part", ".crdownload", ".partial", ".download"].iter().any(|end| name.ends_with(end))
}

/// Partial files and when each was first seen.
#[derive(Default)]
struct Downloads(HashMap<String, Instant>);

impl Downloads {
    fn seen(&mut self, name: &str, now: Instant) {
        if partial(name) {
            self.0.entry(name.to_string()).or_insert(now);
        }
    }

    /// A rename: the finished file's name, when it was a download that took a while.
    fn renamed(&mut self, from: &str, to: &str, now: Instant) -> Option<String> {
        let since = self.0.remove(from)?;
        if partial(to) {
            self.0.insert(to.to_string(), since);
            return None;
        }
        (now.duration_since(since) >= kit::done::LONG).then(|| to.to_string())
    }

    fn gone(&mut self, name: &str) {
        self.0.remove(name);
    }
}

thread_local! {
    static WATCH: RefCell<Option<gio::FileMonitor>> = const { RefCell::new(None) };
}

/// Watches the downloads folder, never the home folder standing in for a missing one.
pub fn start() {
    let Some(dir) = glib::user_special_dir(glib::UserDirectory::Downloads).filter(|d| *d != glib::home_dir() && d.is_dir()) else { return };
    let Ok(monitor) = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    let state = RefCell::new(Downloads::default());
    monitor.connect_changed(move |_, file, other, event| {
        use gio::FileMonitorEvent as E;
        let name = |f: &gio::File| f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default();
        let now = Instant::now();
        let mut state = state.borrow_mut();
        match event {
            E::Created | E::Changed | E::MovedIn => state.seen(&name(file), now),
            E::Renamed => {
                if let Some(done) = other.and_then(|to| state.renamed(&name(file), &name(to), now)) {
                    kit::done::notify(DOWNLOADS, "", "Download finished", &done);
                }
            }
            E::Deleted | E::MovedOut => state.gone(&name(file)),
            _ => {}
        }
    });
    monitor.set_rate_limit(Duration::from_millis(800).as_millis() as i32);
    WATCH.with(|w| *w.borrow_mut() = Some(monitor));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_you_sit_in_are_not_announced() {
        assert!(worth_saying("cargo build --release"));
        assert!(worth_saying("sudo dnf -y upgrade"));
        assert!(worth_saying("python3 build.py"));
        assert!(worth_saying("RUST_LOG=debug /usr/bin/make"));
        assert!(!worth_saying("sudo vim /etc/fstab"));
        assert!(!worth_saying("ssh nas"));
        assert!(!worth_saying("python3"));
        assert!(!worth_saying(""));
    }

    #[test]
    fn a_long_download_is_announced_once_it_has_its_own_name() {
        let (mut d, start) = (Downloads::default(), Instant::now());
        let later = start + Duration::from_secs(40);
        d.seen("a.part", start);
        d.seen("a.part", later);
        assert_eq!(d.renamed("a.part", "a.iso", later), Some("a.iso".into()));
        assert_eq!(d.renamed("a.part", "a.iso", later), None);
        d.seen("x.crdownload", start);
        assert_eq!(d.renamed("x.crdownload", "y.crdownload", later), None);
        assert_eq!(d.renamed("y.crdownload", "y.zip", later), Some("y.zip".into()));
        d.seen("quick.part", start);
        assert_eq!(d.renamed("quick.part", "quick.txt", start + Duration::from_secs(2)), None);
        d.seen("no.part", start);
        d.gone("no.part");
        assert_eq!(d.renamed("no.part", "no", later), None);
    }

    #[test]
    fn the_chime_is_a_wave_file() {
        assert!(CHIME.starts_with(b"RIFF"));
    }
}
