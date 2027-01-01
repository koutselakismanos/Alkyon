//! Files in Spotlight, by their name and by the words inside them.
use super::{Act, Item, Kind, Launcher, Look, State};
use finder::{NameHit, Names, TextHit};
use gtk::{gio, glib};
use kit::search::FileSearch;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A list of names this fresh isn't read again when Spotlight opens.
const FRESH_US: i64 = 3_000_000;
/// Names are found in a blink, so they come almost as one types; words inside files wait for a pause.
const NAMES_WAIT: Duration = Duration::from_millis(30);
const INSIDE_WAIT: Duration = Duration::from_millis(110);

#[derive(Default)]
pub(super) struct Files {
    prefs: Option<FileSearch>,
    names: Option<Arc<Names>>,
    walked: i64,
    walking: bool,
    /// What's being looked for, and the flag that stops it.
    asked: String,
    stop: Arc<AtomicBool>,
    named: Vec<NameHit>,
    inside: Vec<TextHit>,
}

impl Files {
    fn on(&self) -> bool {
        self.prefs.as_ref().is_some_and(|p| p.on)
    }

    fn forget(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.asked.clear();
        self.named.clear();
        self.inside.clear();
    }

    pub(super) fn any(&self) -> bool {
        !self.named.is_empty()
    }
}

/// The folder a file is in, as one would say it: "Documents › Work".
fn place(path: &Path, home: &Path) -> String {
    let Some(dir) = path.parent() else { return String::new() };
    let Ok(rest) = dir.strip_prefix(home) else { return dir.to_string_lossy().into_owned() };
    let parts: Vec<_> = rest.iter().map(|p| p.to_string_lossy()).collect();
    match parts.as_slice() {
        [] => "Home".into(),
        [.., a, b] => format!("{a} › {b}"),
        [a] => a.to_string(),
    }
}

fn picture(path: &Path, dir: bool) -> Look {
    if dir {
        return Look::Icon(gio::ThemedIcon::new("folder").into());
    }
    // By its name alone: looking inside would wait for the disk.
    Look::Icon(gio::content_type_get_icon(&gio::content_type_guess(path.file_name(), None::<&[u8]>).0))
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl State {
    /// What was found so far. Apps whose name fits as well stay above files; `keyed` ("f …")
    /// puts files on top.
    pub(super) fn file_items(&self, query: &str, keyed: bool) -> Vec<Item> {
        if !self.files.on() || self.files.asked.is_empty() || !follows(&self.files.asked, query) {
            return Vec::new();
        }
        let home = glib::home_dir();
        let named = self.files.named.iter().map(|h| Item {
            kind: Kind::File,
            act: Act::File(h.path.clone()),
            title: name(&h.path),
            detail: place(&h.path, &home),
            sub: None,
            look: picture(&h.path, h.dir),
            score: if keyed { 2700 + h.score / 10 } else { h.score - 150 },
        });
        let inside = self.files.inside.iter().filter(|t| !self.files.named.iter().any(|n| n.path == t.path)).enumerate().map(|(rank, t)| Item {
            kind: Kind::Inside,
            act: Act::File(t.path.clone()),
            title: name(&t.path),
            detail: place(&t.path, &home),
            sub: Some((t.snippet.clone(), t.marks.clone())),
            look: picture(&t.path, false),
            score: if keyed { 2650 } else { 140 } - rank as i32,
        });
        named.chain(inside).collect()
    }
}

/// Typing on, or taking letters back: what was found stays until the new answer is there, so
/// the list doesn't blink with every letter.
fn follows(before: &str, now: &str) -> bool {
    now.starts_with(before) || before.starts_with(now)
}

impl Launcher {
    /// Spotlight opens: the names are read again, which takes a fraction of a second, while the
    /// list from before already answers.
    pub(super) fn files_open(&self, table: &toml::Table) {
        let prefs = kit::search::files(table);
        let options = {
            let mut s = self.0.borrow_mut();
            let f = &mut s.files;
            f.forget();
            if f.prefs.as_ref() != Some(&prefs) {
                (f.names, f.walked) = (None, 0);
            }
            f.prefs = Some(prefs.clone());
            if !prefs.on || f.walking || f.walked != 0 && glib::monotonic_time() - f.walked < FRESH_US {
                return;
            }
            f.walking = true;
            crate::fileindex::options(&prefs)
        };
        crate::fileindex::freshen();
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            let names = gio::spawn_blocking(move || Names::walk(&options)).await;
            let Some(state) = weak.upgrade() else { return };
            let again = {
                let mut s = state.borrow_mut();
                let open = s.open;
                let f = &mut s.files;
                f.walking = false;
                if f.prefs.as_ref() == Some(&prefs) && let Ok(names) = names {
                    (f.names, f.walked) = (Some(Arc::new(names)), glib::monotonic_time());
                }
                open && !f.asked.is_empty()
            };
            if again {
                let query = std::mem::take(&mut state.borrow_mut().files.asked);
                Launcher(state).files_ask(&query);
            }
        });
    }

    pub(super) fn files_ask(&self, query: &str) {
        let (stop, inside) = {
            let mut s = self.0.borrow_mut();
            let f = &mut s.files;
            if f.asked == query || !f.on() {
                return;
            }
            f.stop.store(true, Ordering::Relaxed);
            if query.chars().count() < 2 {
                f.forget();
                return;
            }
            if !follows(&f.asked, query) {
                f.forget();
            }
            f.asked = query.to_string();
            f.stop = Arc::default();
            (f.stop.clone(), f.prefs.as_ref().is_some_and(|p| p.inside))
        };
        let (weak, query) = (Rc::downgrade(&self.0), query.to_string());
        glib::spawn_future_local(async move {
            let live = || weak.upgrade().filter(|_| !stop.load(Ordering::Relaxed));
            glib::timeout_future(NAMES_WAIT).await;
            let Some(names) = live().map(|st| st.borrow().files.names.clone()) else { return };
            if let Some(names) = names {
                let (q, halt) = (query.clone(), stop.clone());
                let found = gio::spawn_blocking(move || names.find(&q, 24, &halt)).await.unwrap_or_default();
                let Some(st) = live() else { return };
                st.borrow_mut().files.named = found;
                Launcher(st).research();
            }
            if !inside {
                return;
            }
            glib::timeout_future(INSIDE_WAIT).await;
            if live().is_none() {
                return;
            }
            let halt = stop.clone();
            let found = gio::spawn_blocking(move || finder::search(&query, 12, &halt)).await.unwrap_or_default();
            let Some(st) = live() else { return };
            let changed = { let mut s = st.borrow_mut(); let had = !s.files.inside.is_empty(); s.files.inside = found; had || !s.files.inside.is_empty() };
            if changed {
                Launcher(st).research();
            }
        });
    }

    pub(super) fn files_close(&self) {
        self.0.borrow_mut().files.stop.store(true, Ordering::Relaxed);
    }
}

/// Opens a file with its app, or shows where it is.
pub(super) fn open(path: PathBuf, reveal: bool) {
    if reveal {
        let argv: [&std::ffi::OsStr; 4] = ["alkyon-files".as_ref(), "--select".as_ref(), "--".as_ref(), path.as_os_str()];
        let _ = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE);
        return;
    }
    use gtk::{gdk, prelude::*};
    let Some(display) = gdk::Display::default() else { return };
    let context = display.app_launch_context();
    crate::apps::prepare(context.upcast_ref());
    if gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&path).uri(), Some(&context)).is_err() {
        // Nothing opens this kind of file, so at least show it.
        open(path, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_said_by_their_last_two_folders() {
        let p = |s: &str| place(Path::new(s), Path::new("/home/a"));
        assert_eq!(p("/home/a/x.pdf"), "Home");
        assert_eq!(p("/home/a/Documents/x.pdf"), "Documents");
        assert_eq!(p("/home/a/Documents/Work/2026/x.pdf"), "Work › 2026");
        assert_eq!(p("/srv/x.pdf"), "/srv");
    }

    #[test]
    fn found_files_stay_only_while_typing_on() {
        assert!(follows("invo", "invoice") && follows("invoice", "invo"));
        assert!(!follows("invoice", "letter"));
    }
}
