//! Plays the bundled sound once when the startup animation begins.

use gtk::glib;
use std::path::PathBuf;

const STARTUP: &[u8] = include_bytes!("../../../../data/sounds/startup.ogg");

/// The sound, set down where a player can read it. Yours from the sounds folder comes first. None when that fails: the
/// animation is silent then.
pub fn ready() -> Option<PathBuf> {
    if let Some(own) = kit::sounds::find(kit::sounds::STARTUP) {
        return Some(own);
    }
    let path = glib::user_runtime_dir().join("alkyon-startup.ogg");
    kit::atomic::write(&path, STARTUP).inspect_err(|e| eprintln!("alkyon: no startup sound: {e}")).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bundled_sound_is_an_ogg_file() {
        assert!(super::STARTUP.starts_with(b"OggS"));
    }
}
