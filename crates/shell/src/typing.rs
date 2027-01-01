//! Keeps `alkyon correct` going, which fixes small mistakes and words typed in the wrong keyboard
//! language (see `correct`), and tells it which app is in front.

use crate::app::{App, Ending, Peek};
use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::{Rc, Weak};
use std::time::Duration;

struct Worker {
    process: gio::Subprocess,
    input: gio::OutputStream,
}

thread_local! {
    static APP: RefCell<Weak<App>> = const { RefCell::new(Weak::new()) };
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
    /// The settings it was last told.
    static TOLD: RefCell<Value> = const { RefCell::new(Value::Null) };
    static ALLOW: Cell<Option<bool>> = const { Cell::new(None) };
    /// Something else is typing, which needs no fixing.
    static PAUSED: Cell<u32> = const { Cell::new(0) };
    static TRIES: Cell<u32> = const { Cell::new(0) };
}

/// The colours and font for what shows at the cursor.
pub fn restyle(app: &App) {
    let (p, c) = (app.palette_at(i64::MAX / 2), |c: kit::palette::Rgb| json!([c.r, c.g, c.b]));
    tell(&json!({ "look": {
        "body": c(p.raised), "ink": c(p.ink_main), "meta": c(p.ink_meta), "accent": c(p.accent), "on_accent": c(p.on_accent),
        "font": app.cfg.font, "round": app.round(), "still": kit::motion::reduced(),
    } }));
}

/// Starts, tells or ends it as the settings say.
pub fn apply(app: &Rc<App>) {
    APP.set(Rc::downgrade(app));
    let t = crate::config::table();
    let (fix, layouts) = (kit::typing::fix(&t), kit::xkb::chosen(&t));
    // A paired iPhone sends login codes, which are offered at the cursor through it.
    let wanted = fix || layouts.len() > 1 || kit::tether::installed();
    let now = json!({ "fix": fix, "sentences": kit::typing::sentences(&t), "layouts": layouts });
    if !wanted {
        // Its input closes with it, and it ends.
        WORKER.with(|w| w.borrow_mut().take());
        TOLD.set(Value::Null);
        return;
    }
    if WORKER.with(|w| w.borrow().is_none()) {
        TRIES.set(0);
        start(app);
    }
    if TOLD.with(|t| *t.borrow() != now) && tell(&now) {
        TOLD.set(now);
    }
    ALLOW.set(None);
    restyle(app);
    front(app);
}

fn start(app: &Rc<App>) {
    let Ok(exe) = std::env::current_exe() else { return };
    let flags = gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE;
    let Ok(process) = crate::child::spawn(&[exe.as_os_str(), OsStr::new("correct")], flags) else { return };
    let (Some(input), Some(output)) = (process.stdin_pipe(), process.stdout_pipe()) else { return };
    WORKER.with(|w| *w.borrow_mut() = Some(Worker { process: process.clone(), input }));
    TOLD.set(Value::Null);
    ALLOW.set(None);
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let lines = gio::DataInputStream::new(&output);
        while let Ok(Some(line)) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if let Some(to) = v.get("flipped") {
                switch(to.as_u64());
            }
            if let Some(on) = v["offer"].as_bool() {
                hold(Key::Escape, on);
            }
            if let Some(on) = v["code_offer"].as_bool() {
                hold(Key::Tab, on);
            }
            if v["code_taken"].as_bool() == Some(true)
                && let Some(app) = weak.upgrade()
                && matches!(&*app.peek.borrow(), Some(Peek::Code { .. })) {
                app.dismiss(Ending::Closed);
            }
        }
        // It ended. Another input method has its place, the one of a shell just replaced for a
        // moment, or something went wrong; either way it's tried a few times more.
        hold(Key::Escape, false);
        hold(Key::Tab, false);
        if WORKER.with(|w| w.borrow_mut().take_if(|w| w.process == process).is_none()) {
            return;
        }
        let tries = TRIES.get() + 1;
        TRIES.set(tries);
        if tries > 4 {
            return;
        }
        glib::timeout_future(Duration::from_secs(1 << tries)).await;
        if let Some(app) = weak.upgrade() && WORKER.with(|w| w.borrow().is_none()) {
            start(&app);
            apply(&app);
        }
    });
}

fn tell(v: &Value) -> bool {
    // A line is far shorter than what a pipe holds, so this doesn't wait.
    let Some(input) = WORKER.with(|w| w.borrow().as_ref().map(|w| w.input.clone())) else { return false };
    input.write_all(format!("{v}\n").as_bytes(), gio::Cancellable::NONE).is_ok()
}

/// Another window has the keyboard, or the same one still: mistakes are fixed unless it's a
/// terminal, a code editor or an app the user left out.
pub fn front(app: &App) {
    if WORKER.with(|w| w.borrow().is_none()) {
        return;
    }
    let id = app.running.borrow().iter().find(|r| r.focused).map(|r| r.app_id.clone()).unwrap_or_default();
    let skip = kit::prefs::list(&crate::config::table(), kit::typing::SKIP);
    let list = app.apps.list();
    let known = app.apps.find(&id).and_then(|i| list.get(i)).map(|e| e.id.clone()).unwrap_or_default();
    let allow = PAUSED.get() == 0 && kit::typing::allowed(&id, &known, &skip);
    if ALLOW.get() != Some(allow) && tell(&json!({ "allow": allow })) {
        ALLOW.set(Some(allow));
    }
}

/// Keeps out of text that isn't typed by hand for as long as what it returns is kept.
pub fn pause() -> Pause {
    PAUSED.set(PAUSED.get() + 1);
    if ALLOW.get() == Some(true) && tell(&json!({ "allow": false })) {
        ALLOW.set(Some(false));
    }
    Pause
}

pub struct Pause;

impl Drop for Pause {
    fn drop(&mut self) {
        // The last letters may still be on their way to the app.
        glib::timeout_add_local_once(Duration::from_millis(300), || {
            PAUSED.set(PAUSED.get().saturating_sub(1));
            if let Some(app) = APP.with(|a| a.borrow().upgrade()) {
                front(&app);
            }
        });
    }
}

#[derive(Clone, Copy)]
enum Key {
    Escape,
    Tab,
}

/// Esc, and Tab, are ours only while there is something to pick, as the helper itself never gets
/// the keys.
fn hold(key: Key, on: bool) {
    // One after the other, so the last one counts.
    thread_local!(static ORDER: RefCell<Option<std::sync::mpsc::Sender<(Key, bool)>>> = const { RefCell::new(None) });
    ORDER.with(|o| {
        let mut o = o.borrow_mut();
        let to = o.get_or_insert_with(|| {
            let (to, from) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                // Nothing to take back before it was ever taken.
                let mut had = [false; 2];
                while let Ok((key, on)) = from.recv() {
                    let was = &mut had[key as usize];
                    if on != *was {
                        match key {
                            Key::Escape => kit::wm::take_escape(on),
                            Key::Tab => kit::wm::take_tab(on),
                        };
                        *was = on;
                    }
                }
            });
            to
        });
        let _ = to.send((key, on));
    });
}

/// Puts a login code, with who sent it, at the cursor, or takes it away.
pub fn suggest(code: Option<(&str, &str)>) {
    tell(&json!({ "code": code.map(|(code, from)| json!({ "code": code, "from": from })) }));
}

/// Tab was pressed at a login code.
pub fn take_code() {
    tell(&json!({ "take": true }));
}

/// Esc was pressed at the words to pick from: what was typed stays.
pub fn keep() {
    tell(&json!({ "keep": true }));
}

/// The last words as they'd be in the other keyboard language, and that language from here on.
pub fn flip() {
    glib::spawn_future_local(async {
        let current = gio::spawn_blocking(kit::wm::layouts).await.ok().flatten().map_or(0, |l| l.1);
        if !tell(&json!({ "flip": current })) {
            switch(None);
        }
    });
}

/// To layout `to`, or the next one where no words were changed.
fn switch(to: Option<u64>) {
    gio::spawn_blocking(move || {
        let Some((all, now)) = kit::wm::layouts().filter(|l| l.0.len() > 1) else { return };
        let to = to.map_or((now + 1) % all.len(), |to| to as usize);
        if to != now && to < all.len() {
            kit::wm::set_layout(to);
        }
    });
}
