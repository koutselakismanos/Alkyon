//! The helper: the small kingfisher on the desktop that passes what you say on to your Claude Code
//! and Codex projects. The keys and defaults both the shell and Settings read.

/// Whether the bird stays on the desktop; its shortcut works either way.
pub const SHOW: &str = "helper";
pub const SHOW_DEFAULT: bool = true;

/// Whether it sends what it has decided on by itself; off, all of it waits for "Send".
pub const AUTO: &str = "helper_auto";
pub const AUTO_DEFAULT: bool = true;

/// Who decides which projects to use: see [`LEADS`].
pub const LEAD: &str = "helper_lead";
/// Automatic is Claude, or Codex where Claude can't.
pub const LEADS: [(&str, &str); 4] = [("auto", "Automatic"), ("claude", "Claude"), ("codex", "Codex"), ("local", "This computer")];
/// The Ollama model that decides here. Quick ask's smaller one picks the right project too, but
/// takes what should be done for a question.
pub const LOCAL: &str = "qwen3.5:4b";

pub fn lead(t: &toml::Table) -> &'static str {
    let set = t.get(LEAD).and_then(toml::Value::as_str).unwrap_or_default();
    LEADS.iter().map(|l| l.0).find(|l| *l == set).unwrap_or(LEADS[0].0)
}

pub fn shown(t: &toml::Table) -> bool {
    crate::prefs::flag(t, SHOW, SHOW_DEFAULT)
}

pub fn auto(t: &toml::Table) -> bool {
    crate::prefs::flag(t, AUTO, AUTO_DEFAULT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_lead_is_automatic() {
        for (text, is) in [("", "auto"), ("helper_lead = 'local'", "local"), ("helper_lead = 'hal'", "auto"), ("helper_lead = 3", "auto")] {
            assert_eq!(lead(&text.parse().unwrap()), is, "{text}");
        }
    }
}
