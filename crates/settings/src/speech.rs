//! "Speak to type" on the Keyboard page: downloading what it needs, removing it and how words
//! show while you talk. A download goes on when the page is left; each newly built page picks it
//! up where it is.

use crate::ui;
use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

#[derive(Clone)]
struct Job {
    /// Downloaded, in percent; 100 while the last part is unpacked.
    percent: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

thread_local! {
    static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
    /// Where the rows are shown, and their status line while downloading. Search builds the
    /// page a second time, so there can be more than one.
    static SHOWN: RefCell<Vec<(glib::WeakRef<gtk::Box>, glib::WeakRef<gtk::Label>)>> = const { RefCell::new(Vec::new()) };
}

pub fn section(body: &gtk::Box) {
    body.append(&ui::heading("Speak to type"));
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    fill(&holder);
    body.append(&holder);
}

fn status(job: &Job) -> String {
    match job.percent.load(Ordering::Relaxed) {
        _ if job.stop.load(Ordering::Relaxed) => "Cancelling…".into(),
        100.. => "Unpacking…".into(),
        p => format!("Downloading… {p}%"),
    }
}

/// The row's status line, the label with class "sub" beside its glyph.
fn sub_of(row: &gtk::Box) -> Option<gtk::Label> {
    let mut child = row.first_child();
    while let Some(c) = child {
        let mut inner = c.first_child();
        while let Some(x) = inner {
            if x.has_css_class("sub") {
                return x.downcast().ok();
            }
            inner = x.next_sibling();
        }
        child = c.next_sibling();
    }
    None
}

fn fill(holder: &gtk::Box) {
    while let Some(c) = holder.first_child() {
        holder.remove(&c);
    }
    let card = ui::card();
    holder.append(&card);
    if !kit::speech::supported() {
        let (row, _) = ui::row(Some("mic"), "Speak to type", "Needs a 64-bit Intel, AMD or ARM processor");
        card.append(&row);
        return;
    }
    let job = JOB.with(|j| j.borrow().clone());
    let ready = job.is_none() && kit::speech::ready();
    let sub = match &job {
        Some(job) => status(job),
        None if ready => match kit::keybinds::shown("dictate") {
            Some(keys) => format!("{keys} starts it. Hold the keys while you talk, or tap them and tap again when done"),
            None => "Give it keys under Shell".into(),
        },
        None => format!("Write with your voice in any app. Your voice never leaves this computer. 25 languages, {} MB to download", (kit::speech::size() + 500_000) / 1_000_000),
    };
    let (row, end) = ui::row(Some("mic"), "Speak to type", &sub);
    if let Some(job) = &job {
        let cancel = ui::button("Cancel", "");
        cancel.set_sensitive(!job.stop.load(Ordering::Relaxed));
        let stop = job.stop.clone();
        cancel.connect_clicked(move |b| {
            stop.store(true, Ordering::Relaxed);
            b.set_sensitive(false);
        });
        end.append(&cancel);
    } else if ready {
        let remove = ui::button("Remove", "");
        remove.connect_clicked(|b| {
            ui::confirm(ui::root(b), "Remove speak to type?", "The downloaded speech engine and model are deleted. You can download them again.", &[], "Remove", "danger", || {
                if let Err(e) = kit::speech::remove() {
                    ui::fail(&e);
                }
                redraw();
            });
        });
        end.append(&remove);
    } else {
        let get = ui::button("Download", "accent");
        get.connect_clicked(|_| start());
        end.append(&get);
    }
    let line = glib::WeakRef::new();
    if job.is_some() {
        line.set(sub_of(&row).as_ref());
    }
    card.append(&row);
    let words = crate::desktop::toggle(&card, "subtitles", "Show words while you talk", "Uses more of the processor", kit::speech::LIVE, kit::speech::live(&crate::prefs::read()));
    words.set_sensitive(ready);
    SHOWN.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|(h, _)| h.upgrade().is_some_and(|h| h != *holder));
        s.push((holder.downgrade(), line));
    });
}

/// Draws the rows again everywhere, once the click that changed them is over.
fn redraw() {
    crate::search::forget();
    glib::idle_add_local_once(|| {
        let holders: Vec<gtk::Box> = SHOWN.with(|s| s.borrow().iter().filter_map(|(h, _)| h.upgrade()).collect());
        for holder in holders {
            fill(&holder);
        }
    });
}

fn start() {
    if JOB.with(|j| j.borrow().is_some()) {
        return;
    }
    let job = Job { percent: Arc::default(), stop: Arc::default() };
    JOB.with(|j| *j.borrow_mut() = Some(job.clone()));
    redraw();
    let shown = job.clone();
    glib::timeout_add_local(Duration::from_millis(200), move || {
        // Over once this download is.
        if !JOB.with(|j| j.borrow().as_ref().is_some_and(|j| Arc::ptr_eq(&j.stop, &shown.stop))) {
            return glib::ControlFlow::Break;
        }
        let text = status(&shown);
        SHOWN.with(|s| {
            for label in s.borrow().iter().filter_map(|(_, l)| l.upgrade()) {
                label.set_text(&text);
            }
        });
        glib::ControlFlow::Continue
    });
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(move || kit::speech::download(|p| job.percent.store((p * 100.0) as u32, Ordering::Relaxed), &job.stop)).await;
        let stopped = JOB.with(|j| j.borrow_mut().take()).is_some_and(|j| j.stop.load(Ordering::Relaxed));
        match result.unwrap_or_else(|_| Err("The download stopped unexpectedly".into())) {
            Ok(()) => ui::done("Speak to type is ready"),
            Err(e) if !stopped => ui::fail(&e),
            Err(_) => {}
        }
        redraw();
    });
}
