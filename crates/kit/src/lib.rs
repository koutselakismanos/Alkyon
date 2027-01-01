pub mod app_themes;
pub mod ask;
pub mod model;
pub mod thumbs;
pub mod barhide;
pub mod done;
pub mod helper;
pub mod hidden;
pub mod players;
pub mod qt_colors;
pub mod appearance;
pub mod cursors;
pub mod app;
pub mod archive;
pub mod atomic;
pub mod bluez;
pub mod receivers;
pub mod device_support;
pub mod calc;
pub mod calendars;
pub mod clock;
pub mod codes;
pub mod color;
pub mod control;
pub mod convert;
pub mod corners;
pub mod distro;
pub mod config;
pub mod doctor;
pub mod gpu;
pub mod logo;
pub mod drag;
pub mod effects;
pub mod folder;
pub mod gamescope;
pub mod glass;
pub mod fuzzy;
pub mod guard;
pub mod hyprconf;
pub mod niriconf;
pub mod notch;
pub mod setup;
pub mod keybinds;
pub mod modes;
pub mod motion;
pub mod optional;
pub mod rgb;
pub mod paint;
pub mod art;
pub mod palette;
pub mod pictures;
pub mod pixel;
pub mod pk;
pub mod power;
pub mod prefs;
pub mod wallfocus;
pub mod recent;
pub mod sounds;
pub mod trash;
pub mod typing;
pub mod screentime;
pub mod batterylog;
pub mod screens;
mod sandbox;
pub mod secret;
pub mod deskwidget;
pub mod scroll;
pub mod search;
pub mod send;
pub mod shape;
pub mod signals;
pub mod speech;
pub mod style;
pub mod svgicon;
pub mod switch;
pub mod tell;
pub mod tag;
pub mod ui;
pub mod niri;
pub mod nm;
pub mod nmconf;
pub mod wm;
pub mod winrules;
pub mod xkb;
pub mod terminal;
pub mod tether;
pub mod theme;
pub mod update;

/// Runs the test `name` in a process of its own, and says whether this is that process: GTK
/// belongs to one thread, and an abort there fails this test rather than every other one.
#[cfg(test)]
fn alone(name: &str) -> bool {
    const MARK: &str = "ALKYON_TEST_ALONE";
    if std::env::var(MARK).is_ok_and(|v| v == name) {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env(MARK, name).output().unwrap();
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    false
}

/// Goes in every binary, with a build.rs naming gtk4-layer-shell: the reference has to sit in
/// the binary's own object, or `--as-needed` drops that early library again.
#[macro_export]
macro_rules! layer_shell_first {
    () => {
        unsafe extern "C" {
            fn gtk_layer_get_protocol_version() -> u32;
        }
        #[used]
        static LAYER_SHELL_FIRST: unsafe extern "C" fn() -> u32 = gtk_layer_get_protocol_version;
    };
}
