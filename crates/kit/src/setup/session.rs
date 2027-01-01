//! A launch through D-Bus or systemd can lose ALKYON_SESSION. Prefer the
//! compositor's startup config over stale markers from another login.
use super::Kind;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Default)]
struct Session {
    config: Option<PathBuf>,
    marker: Option<String>,
}

fn startup(args: &[u8], env: &[u8], kind: Kind) -> Session {
    let mut args = args.split(|b| *b == 0).skip(1);
    let mut config = None;
    while let Some(arg) = args.next() {
        let value = match arg {
            b"--config" | b"-c" => args.next(),
            _ => arg.strip_prefix(b"--config="),
        };
        if let Some(value) = value {
            config = Some(PathBuf::from(OsStr::from_bytes(value)));
            break;
        }
    }
    let var = |key: &[u8]| env.split(|b| *b == 0).find_map(|item| item.strip_prefix(key)).filter(|s| !s.is_empty());
    if kind == Kind::Niri && config.is_none() {
        config = var(b"NIRI_CONFIG=").map(|s| PathBuf::from(OsStr::from_bytes(s)));
    }
    Session { config, marker: var(b"ALKYON_SESSION=").and_then(|s| std::str::from_utf8(s).ok()).map(str::to_owned) }
}

fn inspect(kind: Kind) -> Option<Session> {
    let socket = match kind {
        Kind::Hyprland => crate::wm::hypr_dir()?.join(".socket.sock"),
        Kind::Niri => PathBuf::from(std::env::var_os("NIRI_SOCKET")?),
    };
    let stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
    let pid = rustix::net::sockopt::socket_peercred(&stream).ok()?.pid.as_raw_nonzero();
    drop(stream);
    let proc = PathBuf::from(format!("/proc/{pid}"));
    let args = std::fs::read(proc.join("cmdline")).ok()?;
    let env = std::fs::read(proc.join("environ"));
    let mut session = startup(&args, env.as_deref().unwrap_or_default(), kind);
    if env.is_err() && session.config.is_none() { return None; }
    if let Some(path) = &mut session.config && path.is_relative() {
        *path = std::fs::read_link(proc.join("cwd")).ok()?.join(&*path);
    }
    Some(session)
}

fn current(kind: Kind) -> Option<&'static Session> {
    static SESSION: OnceLock<Option<Session>> = OnceLock::new();
    SESSION.get_or_init(|| inspect(kind)).as_ref()
}

fn inherited_config() -> Option<PathBuf> {
    std::env::var_os("NIRI_CONFIG").filter(|s| !s.is_empty()).map(PathBuf::from)
}

fn matches(kind: Kind, session: &Session, marker: Option<&str>, desktop: Option<&str>) -> bool {
    let (name, file) = match kind {
        Kind::Hyprland => ("hyprland", crate::hyprconf::hypr().join("hyprland.lua")),
        Kind::Niri => ("niri", crate::niriconf::niri().join("config.kdl")),
    };
    if let Some(config) = &session.config {
        return config == &file;
    }
    if let Some(value) = session.marker.as_deref().or(marker) {
        return value == name;
    }
    desktop.and_then(|s| Path::new(s).file_stem()).is_some_and(|s| s == OsStr::new(&format!("alkyon-{name}")))
}

pub(crate) fn owns(kind: Kind) -> bool {
    if super::kind() != Some(kind) { return false; }
    let marker = std::env::var("ALKYON_SESSION").ok();
    if let Some(peer) = current(kind) {
        // A failed prepare can fall back to a plain compositor under the
        // same display-manager session name.
        return matches(kind, peer, None, None);
    }
    let mut inherited = Session::default();
    if kind == Kind::Niri { inherited.config = inherited_config(); }
    let desktop = std::env::var("DESKTOP_SESSION").or_else(|_| std::env::var("XDG_SESSION_DESKTOP")).ok();
    matches(kind, &inherited, marker.as_deref(), desktop.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compositor_config_beats_missing_or_stale_session_markers() {
        let hypr = Kind::Hyprland;
        let niri = Kind::Niri;
        let args = format!("Hyprland\0--config\0{}\0", crate::hyprconf::hypr().join("hyprland.lua").display());
        assert!(matches(hypr, &startup(args.as_bytes(), b"", hypr), None, None));
        let env = format!("NIRI_CONFIG={}\0", crate::niriconf::niri().join("config.kdl").display());
        assert!(matches(niri, &startup(b"niri\0--session", env.as_bytes(), niri), None, None));
        let other = startup(b"niri\0-c\0/tmp/other.kdl", env.as_bytes(), niri);
        assert!(!matches(niri, &other, Some("niri"), Some("alkyon-niri")));
        assert!(!matches(hypr, &Session::default(), None, Some("Hyprland")));
        assert!(matches(hypr, &Session::default(), None, Some("alkyon-hyprland")));
        assert!(!matches(niri, &Session::default(), None, Some("alkyon-hyprland")));
    }
}
