//! Archives opened or made from the shell: the work runs aside, Files asks what has to be asked,
//! and how far it is shows on the desktop's icons.

use crate::app::{App, Peek};
use gtk::{gio, gio::prelude::*, glib};
use kit::archive::{self, Fail, Order, Secret};
use kit::motion::{self, Tween};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// An archive being taken apart or made, by the path of the archive.
struct Job {
    cancel: gio::Cancellable,
    /// How far it is, and how much its bar shows, both 0 to 1.
    level: Tween,
    shown: Tween,
    /// Over: only its bar is still on the way out.
    done: bool,
}

thread_local! {
    static JOBS: RefCell<HashMap<PathBuf, Job>> = RefCell::default();
}

/// Whether a double click takes `path` apart.
pub fn opens(path: &Path) -> bool {
    path.file_name().is_some_and(|n| archive::opens(&n.to_string_lossy())) && path.is_file()
}

/// How far the work on `path` is, while there is any.
pub fn progress(path: &Path) -> Option<f64> {
    JOBS.with(|j| j.borrow().get(path).filter(|j| !j.done).map(|j| j.level.target()))
}

/// The bar of `path` at `now`: how much it shows and how full it is.
pub fn bar(path: &Path, now: i64) -> Option<(f64, f64)> {
    JOBS.with(|j| j.borrow().get(path).map(|j| (j.shown.value(now), j.level.value(now))))
}

/// Whether every bar stands still at `now`.
pub fn settled(now: i64) -> bool {
    JOBS.with(|j| j.borrow().values().all(|j| j.level.settled(now) && j.shown.settled(now)))
}

pub fn stop(path: &Path) {
    JOBS.with(|j| {
        if let Some(job) = j.borrow().get(path) {
            job.cancel.cancel();
        }
    });
}

fn begin(path: &Path) -> gio::Cancellable {
    let cancel = gio::Cancellable::new();
    let job = Job { cancel: cancel.clone(), level: Tween::still(0.0), shown: Tween::still(0.0), done: false };
    JOBS.with(|j| j.borrow_mut().insert(path.to_path_buf(), job));
    cancel
}

/// Changes the job of `path` and has the desktop draw it.
fn change(path: &Path, f: impl FnOnce(&mut Job, i64)) {
    JOBS.with(|j| {
        if let Some(job) = j.borrow_mut().get_mut(path) {
            f(job, glib::monotonic_time());
        }
    });
    crate::deskicons::working();
}

fn report(path: &Path, part: f64) {
    change(path, |job, now| {
        job.level.go(part.clamp(0.0, 1.0), now, 200, motion::STANDARD);
        job.shown.go(1.0, now, 200, motion::STANDARD);
    });
}

fn end(path: &Path) {
    change(path, |job, now| {
        job.done = true;
        job.shown.after(0.0, now, 160, 240, motion::STANDARD);
    });
    let path = path.to_path_buf();
    glib::timeout_add_local_once(Duration::from_millis(420), move || {
        JOBS.with(|j| {
            let mut jobs = j.borrow_mut();
            // It may have been started again since.
            if jobs.get(&path).is_some_and(|j| j.done) {
                jobs.remove(&path);
            }
        });
        crate::deskicons::working();
    });
}

/// Runs `work` away from the window, with its progress shown for `path`.
async fn run<T: Send + 'static>(path: &Path, work: impl FnOnce(&dyn Fn(f64)) -> Result<T, Fail> + Send + 'static) -> Result<T, Fail> {
    let (tx, rx) = async_channel::unbounded::<f64>();
    let work = gio::spawn_blocking(move || {
        work(&|part| {
            let _ = tx.send_blocking(part);
        })
    });
    while let Ok(part) = rx.recv().await {
        report(path, part);
    }
    work.await.unwrap_or_else(|_| Err(Fail::Said("Something went wrong with that archive".into())))
}

fn note(app: &std::rc::Weak<App>, text: String) {
    if let Some(app) = app.upgrade() {
        app.request(Peek::Note { text });
    }
}

/// What Files prints after asking `what` about `paths`, or nothing when the person closed it.
/// The card takes the keyboard, and the desktop takes it back after, as with Quick Look.
async fn sheet(app: &std::rc::Weak<App>, what: &[&str], output: Option<&str>, paths: &[PathBuf]) -> Option<String> {
    let mut argv: Vec<&OsStr> = ["alkyon-files", "--sheet"].iter().chain(what).map(OsStr::new).collect();
    if let Some(output) = output {
        argv.extend([OsStr::new("--output"), OsStr::new(output)]);
    }
    argv.push("--".as_ref());
    argv.extend(paths.iter().map(|p| p.as_os_str()));
    let asked = async {
        let child = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE)?;
        let (out, _) = child.communicate_utf8_future(None).await?;
        Ok::<_, glib::Error>(out.filter(|_| child.is_successful()).map(String::from))
    };
    let answer = asked.await.unwrap_or_else(|e| {
        note(app, format!("Couldn't ask: {e}"));
        None
    });
    if let Some(path) = paths.first() {
        crate::deskicons::take_back(path);
    }
    answer
}

/// Takes `path` apart beside it, asking for its password when it has one, and hands what came out
/// to `done`. Asked again while it runs, nothing happens.
pub fn extract(app: &Rc<App>, path: PathBuf, done: impl FnOnce(PathBuf) + 'static) {
    if progress(&path).is_some() {
        return;
    }
    let cancel = begin(&path);
    let app = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let mut password = None;
        let made = loop {
            let (from, stop, secret) = (path.clone(), cancel.clone(), password.take());
            match run(&path, move |progress| archive::extract(&from, secret, &stop, progress)).await {
                Ok(made) => break Some(made),
                Err(Fail::Locked { wrong }) => {
                    change(&path, |job, now| job.shown.go(0.0, now, 160, motion::STANDARD));
                    let output = crate::deskicons::output_of(&path).or_else(crate::compositor::focused_output);
                    let what: &[&str] = if wrong { &["extract", "--again"] } else { &["extract"] };
                    let Some(answer) = sheet(&app, what, output.as_deref(), std::slice::from_ref(&path)).await else { break None };
                    password = Some(Secret::new(answer.strip_suffix('\n').unwrap_or(&answer)));
                }
                Err(Fail::Said(e)) => {
                    note(&app, e);
                    break None;
                }
                Err(Fail::Stopped) => break None,
            }
        };
        end(&path);
        if let Some(made) = made {
            done(made);
        }
    });
}

/// Extracts `path` and shows what came out in Files, for where archives open off the desktop.
pub fn extract_and_show(app: &Rc<App>, path: PathBuf) {
    extract(app, path, |made| {
        let argv: [&OsStr; 4] = ["alkyon-files".as_ref(), "--select".as_ref(), "--".as_ref(), made.as_os_str()];
        if let Err(e) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
            eprintln!("alkyon: show in Files: {e}");
        }
    });
}

/// Makes the archives `order` wants of `files`, one after the other, and hands each to `done`.
pub fn compress(app: &Rc<App>, files: Vec<PathBuf>, order: Order, done: impl Fn(PathBuf) + 'static) {
    let Some(dir) = files.first().and_then(|f| f.parent()).map(Path::to_path_buf) else { return };
    let app = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        for (group, stem) in order.groups(&files) {
            let out = match archive::reserve(&dir, &stem, order.kind) {
                Ok(out) => out,
                Err(e) => return note(&app, e),
            };
            let cancel = begin(&out);
            let secret = (!order.password.is_empty()).then(|| Secret::new(&order.password));
            let to = out.clone();
            let result = run(&out, move |progress| archive::compress(&group, &to, secret, &cancel, progress)).await;
            end(&out);
            match result {
                Ok(()) => done(out),
                // Stopped means all of it, not only this one.
                Err(Fail::Stopped) => return,
                Err(Fail::Said(e)) => note(&app, e),
                Err(Fail::Locked { .. }) => {}
            }
        }
    });
}

/// Has Files ask how to compress `files`, and hands the answer to `done`.
pub fn order(app: &Rc<App>, output: &str, files: Vec<PathBuf>, done: impl FnOnce(Order) + 'static) {
    let app = Rc::downgrade(app);
    let output = output.to_owned();
    glib::spawn_future_local(async move {
        if let Some(order) = sheet(&app, &["compress"], Some(&output), &files).await.and_then(|a| Order::read(&a)) {
            done(order);
        }
    });
}
