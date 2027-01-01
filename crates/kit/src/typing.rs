//! Fixing what is typed: its settings, the apps it stays out of and the words it leaves alone.

use gtk::glib;
use std::path::PathBuf;

/// Small mistakes are fixed as they are typed.
pub const FIX: &str = "typing_fix";
/// A sentence after another one starts with a capital.
pub const SENTENCES: &str = "typing_sentences";
/// The apps it stays out of besides the ones below, by their desktop entries.
pub const SKIP: &str = "typing_skip";

/// Terminals and code editors, where a changed word breaks things: parts of their app ids.
const NEVER: &[&str] = &[
    "term", "ghostty", "kitty", "foot", "konsole", "wezterm", "ptyxis", "console", "tilix", "guake", "yakuake", "st-256color",
    "code", "codium", "cursor", "windsurf", "zed", "jetbrains", "intellij", "idea", "pycharm", "webstorm", "clion", "goland", "rider", "rustrover", "android-studio",
    "vim", "nvim", "emacs", "helix", "kate", "geany", "sublime", "builder", "kdevelop", "qtcreator", "eclipse", "arduino", "lapce", "octave", "rstudio", "dbeaver",
    "virt-manager", "virt-viewer", "remmina", "gamescope", "steam_app",
];

pub fn fix(t: &toml::Table) -> bool {
    crate::prefs::flag(t, FIX, true)
}

pub fn sentences(t: &toml::Table) -> bool {
    crate::prefs::flag(t, SENTENCES, true)
}

/// Whether words are fixed in the app with the window id `id` and the desktop entry `entry`, where
/// `skip` are the user's own exceptions, as desktop entries.
pub fn allowed(id: &str, entry: &str, skip: &[String]) -> bool {
    let id = id.to_lowercase();
    // The name itself: the "org.codeberg." of an app's maker isn't about code.
    let name = id.rsplit('.').next().unwrap_or(&id);
    !skip.iter().any(|s| s.eq_ignore_ascii_case(entry) || s.trim_end_matches(".desktop").eq_ignore_ascii_case(&id)) && !NEVER.iter().any(|n| if n.len() < 5 { name.split(['-', '_', ' ']).any(|w| w == *n) || *n == "term" && name.contains(n) } else { name.contains(n) })
}

fn file() -> PathBuf {
    glib::user_data_dir().join("alkyon/typing-words.txt")
}

/// Another input method that runs, which leaves no room for this one: a session has only one.
pub fn rival() -> Option<String> {
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|p| {
        let name = std::fs::read_to_string(p.path().join("comm")).ok()?;
        ["fcitx5", "fcitx", "ibus-daemon", "kime", "hime"].contains(&name.trim()).then(|| name.trim().to_string())
    })
}

/// The words whose fixes were taken back, in small letters.
pub fn words() -> Vec<String> {
    std::fs::read_to_string(file()).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// When the words last changed.
pub fn changed() -> Option<std::time::SystemTime> {
    std::fs::metadata(file()).and_then(|m| m.modified()).ok()
}

fn store(words: &[String]) -> Result<(), String> {
    let text: String = words.iter().map(|w| format!("{w}\n")).collect();
    if let Some(dir) = file().parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    crate::atomic::write(&file(), text.as_bytes()).map_err(|e| e.to_string())
}

pub fn leave(word: &str) -> Result<(), String> {
    let word = word.trim().to_lowercase();
    let mut all = words();
    if word.is_empty() || word.contains(char::is_whitespace) || all.contains(&word) {
        return Ok(());
    }
    all.push(word);
    store(&all)
}

pub fn forget(word: &str) -> Result<(), String> {
    let all: Vec<String> = words().into_iter().filter(|w| w != word).collect();
    store(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_and_code_editors_are_left_alone() {
        for no in ["com.mitchellh.ghostty", "foot", "org.gnome.Terminal", "code", "code-oss", "dev.zed.Zed", "jetbrains-clion", "nvim", "xterm", "org.kde.kate", "cursor"] {
            assert!(!allowed(no, "", &[]), "{no}");
        }
        for yes in ["firefox", "org.mozilla.Thunderbird", "discord", "org.gnome.TextEditor", "org.kde.kwrite", "chromium-browser", "obsidian", "com.slack.Slack", "org.codeberg.notes", ""] {
            assert!(allowed(yes, "", &[]), "{yes}");
        }
        assert!(!allowed("discord", "", &["Discord.desktop".into()]));
    }
}
