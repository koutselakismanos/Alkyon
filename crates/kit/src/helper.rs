//! The helper: the small kingfisher on the desktop that passes what you say on to your Claude Code
//! and Codex projects. The keys and defaults both the shell and Settings read.

/// Whether the bird stays on the desktop; its shortcut works either way.
pub const SHOW: &str = "helper";
pub const SHOW_DEFAULT: bool = true;

/// Whether what is surely a question goes off without being shown first.
pub const DIRECT: &str = "helper_direct";
pub const DIRECT_DEFAULT: bool = true;

pub fn shown(t: &toml::Table) -> bool {
    crate::prefs::flag(t, SHOW, SHOW_DEFAULT)
}

pub fn direct(t: &toml::Table) -> bool {
    crate::prefs::flag(t, DIRECT, DIRECT_DEFAULT)
}
