//! Converts files for the notch's Convert card: one after the other, away from the window, with
//! how it goes kept where the sends keep theirs.

use crate::app::{App, Peek};
use crate::share::{self, Status, To};
use gtk::{gio, gio::prelude::*, glib};
use kit::convert::Format;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Job {
    cancel: gio::Cancellable,
    /// The file being made.
    name: String,
    since: Option<Instant>,
}

thread_local! {
    static JOB: RefCell<Job> = RefCell::new(Job::default());
}

pub fn busy() -> bool {
    matches!(share::status(&To::Convert), Some(Status::Sending(_)))
}

/// What the file being made is called, or the one made last.
pub fn making() -> String {
    JOB.with(|j| j.borrow().name.clone())
}

/// Whether it only just began: a double click on a format, which the card takes the place of,
/// isn't meant to stop it.
pub fn fresh() -> bool {
    JOB.with(|j| j.borrow().since.is_some_and(|t| t.elapsed() < Duration::from_millis(600)))
}

/// Stops after what's already made.
pub fn cancel(app: &Rc<App>) {
    JOB.with(|j| j.borrow().cancel.cancel());
    share::set_status(&Rc::downgrade(app), &To::Convert, None);
}

/// The name to show for what `src` becomes. The pages of a PDF go into a folder.
fn named(src: &Path, ext: &str) -> String {
    let stem = src.file_stem().unwrap_or_default().to_string_lossy();
    let pages = matches!(ext, "png" | "jpg") && src.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if pages { stem.into_owned() } else { format!("{stem}.{ext}") }
}

/// What went wrong with `total` files, if anything did.
fn outcome(total: usize, errors: &[String]) -> Option<String> {
    let first = errors.first()?;
    Some(if total == 1 { first.clone() } else { format!("{} of {total} couldn't be converted", errors.len()) })
}

/// A new file goes into the tray, and slides in where that shows.
fn arrived(app: &Rc<App>, made: PathBuf) {
    let notches = app.notches.borrow().clone();
    let before = crate::tray::paths();
    let from: Vec<f64> = notches.iter().map(|n| n.files_scrolled()).collect();
    crate::tray::add(vec![made]);
    for (notch, from) in notches.iter().zip(from) {
        notch.files_moved(&before, from);
    }
}

pub fn start(app: &Rc<App>, files: Vec<PathBuf>, format: Format) {
    let Some(first) = files.first().filter(|_| !busy()) else { return };
    let cancel = gio::Cancellable::new();
    JOB.with(|j| *j.borrow_mut() = Job { cancel: cancel.clone(), name: named(first, format.ext), since: Some(Instant::now()) });
    let weak = Rc::downgrade(app);
    share::set_status(&weak, &To::Convert, Some(Status::Sending(0.0)));
    glib::spawn_future_local(async move {
        let total = files.len();
        let mut errors = Vec::new();
        for (i, src) in files.into_iter().enumerate() {
            // Once stopped, the card belongs to whatever comes next.
            if cancel.is_cancelled() {
                return;
            }
            JOB.with(|j| j.borrow_mut().name = named(&src, format.ext));
            share::set_status(&weak, &To::Convert, Some(Status::Sending(i as f64 / total as f64)));
            let (tx, rx) = async_channel::unbounded::<f64>();
            let (from, stop) = (src.clone(), cancel.clone());
            let work = gio::spawn_blocking(move || {
                kit::convert::convert(&from, format.ext, &stop, &|part| {
                    let _ = tx.send_blocking(part);
                })
            });
            while let Ok(part) = rx.recv().await {
                if !cancel.is_cancelled() {
                    share::set_status(&weak, &To::Convert, Some(Status::Sending((i as f64 + part.clamp(0.0, 1.0)) / total as f64)));
                }
            }
            let result = work.await.unwrap_or_else(|_| Err(format!("Couldn't convert “{}”", src.file_name().unwrap_or_default().to_string_lossy())));
            match (result, weak.upgrade()) {
                (Ok(made), Some(app)) => arrived(&app, made),
                (Err(e), _) => errors.push(e),
                _ => {}
            }
        }
        let Some(app) = weak.upgrade().filter(|_| !cancel.is_cancelled()) else { return };
        let failed = outcome(total, &errors);
        // With the notch closed, the island says how it ended.
        let seen = app.notches.borrow().iter().any(|n| n.is_open());
        if !seen {
            app.request(Peek::Note { text: failed.clone().unwrap_or_else(|| format!("Converted to {}", format.short)) });
        }
        share::finish(weak, To::Convert, failed.map_or(Status::Sent, Status::Failed));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_failure_says_why_and_several_say_how_many() {
        let why = |n: usize| (0..n).map(|i| format!("Broken {i}")).collect::<Vec<_>>();
        assert_eq!(outcome(1, &[]), None);
        assert_eq!(outcome(5, &[]), None);
        assert_eq!(outcome(1, &why(1)).as_deref(), Some("Broken 0"));
        assert_eq!(outcome(5, &why(2)).as_deref(), Some("2 of 5 couldn't be converted"));
        assert_eq!(outcome(3, &why(3)).as_deref(), Some("3 of 3 couldn't be converted"));
    }

    #[test]
    fn the_card_names_the_file_being_made() {
        assert_eq!(named(Path::new("/a/Harbour.png"), "pdf"), "Harbour.pdf");
        assert_eq!(named(Path::new("/a/Report.final.docx"), "pdf"), "Report.final.pdf");
        assert_eq!(named(Path::new("/a/Scan.PDF"), "png"), "Scan");
        assert_eq!(named(Path::new("/a/Scan.pdf"), "docx"), "Scan.docx");
    }
}
