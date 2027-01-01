//! Keeps the words inside files ready for Spotlight: `alkyon index` reads what's new, in a process
//! of its own so that what it reads can't harm the shell, and out of the way of everything else.
use gtk::{gio, glib};
use kit::search::FileSearch;
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::time::Duration;

/// Logging in is busy enough without it.
const FIRST: Duration = Duration::from_secs(90);
const EVERY: Duration = Duration::from_secs(15 * 60);
/// Opening Spotlight looks for what's new, but not every time.
const REST_US: i64 = 60_000_000;

thread_local! {
    static CHILD: RefCell<Option<gio::Subprocess>> = const { RefCell::new(None) };
    /// What to start once the running one has stopped: whether it starts over.
    static NEXT: Cell<Option<bool>> = const { Cell::new(None) };
    static ENDED: Cell<i64> = const { Cell::new(0) };
    static PREFS: RefCell<Option<FileSearch>> = const { RefCell::new(None) };
}

fn prefs() -> FileSearch {
    kit::search::files(&crate::config::table())
}

pub fn options(p: &FileSearch) -> finder::Options {
    finder::Options { home: glib::home_dir(), skip: p.skip.clone(), inside: p.inside }
}

/// `alkyon index`: brings the index up to date and ends.
pub fn run(rebuild: bool) {
    // SAFETY: setpriority takes no pointers; it lowers this process only.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
    // When memory runs out, this goes before anything that's in use.
    let _ = std::fs::write("/proc/self/oom_score_adj", "800");
    if let Err(e) = finder::update(&options(&prefs()), rebuild) {
        eprintln!("alkyon index: {e}");
        std::process::exit(1);
    }
}

pub fn watch() {
    PREFS.with(|p| *p.borrow_mut() = Some(prefs()));
    glib::timeout_add_local_once(FIRST, || start(false));
    glib::timeout_add_local(EVERY, || {
        start(false);
        glib::ControlFlow::Continue
    });
}

/// Spotlight opened.
pub fn freshen() {
    let ended = ENDED.get();
    if ended != 0 && glib::monotonic_time() - ended > REST_US {
        start(false);
    }
}

pub fn prefs_changed() {
    let now = prefs();
    let changed = PREFS.with(|p| p.borrow_mut().as_mut().is_some_and(|old| std::mem::replace(old, now.clone()) != now));
    if changed {
        stop_then(false);
    }
}

/// Stops a run that started with other settings, or that would be for nothing.
fn stop_then(rebuild: bool) {
    let running = CHILD.with(|c| c.borrow().clone());
    match running {
        Some(child) => {
            NEXT.set(Some(rebuild || NEXT.get() == Some(true)));
            child.force_exit();
        }
        None => start(rebuild),
    }
}

pub fn start(rebuild: bool) {
    if CHILD.with(|c| c.borrow().is_some()) {
        if rebuild {
            stop_then(true);
        }
        return;
    }
    // Turned off and already cleared away.
    if !prefs().inside && finder::status().is_none_or(|s| s.state == "off") {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let mut argv = vec![exe.as_os_str(), OsStr::new("index")];
    if rebuild {
        argv.push(OsStr::new("--rebuild"));
    }
    let Ok(child) = crate::child::spawn(&argv, gio::SubprocessFlags::STDOUT_SILENCE) else { return };
    CHILD.with(|c| *c.borrow_mut() = Some(child.clone()));
    glib::spawn_future_local(async move {
        let _ = child.wait_future().await;
        CHILD.with(|c| c.borrow_mut().take());
        ENDED.set(glib::monotonic_time());
        if let Some(rebuild) = NEXT.take() {
            start(rebuild);
        }
    });
}
