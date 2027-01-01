//! Long work that ends: commands in a terminal (their shell reports them). Also
//! the chime for every notification that says something finished.

use crate::app::App;
use gtk::{gio, glib};
use std::rc::Rc;

const CHIME: &[u8] = include_bytes!("../../../data/sounds/done.wav");
/// A command is long from here on.
const COMMAND: u64 = 30;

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
    fn the_chime_is_a_wave_file() {
        assert!(CHIME.starts_with(b"RIFF"));
    }
}
