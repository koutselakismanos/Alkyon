//! Speak to type: hold its keys and talk, or tap them, talk and tap again, and what was said is
//! typed into the app in front. A pill at the bottom shows that it listens and the words so far.
//! `alkyon hear` does the listening; it starts with the first use and goes after a while without.

use crate::app::App;
use crate::draw::{self, Face};
use crate::paint::Paint;
use crate::providers;
use gtk::{cairo, gdk, gio, glib, graphene, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Keys held for longer than this end it when they are let go; a shorter press leaves it on.
pub const HELD: Duration = Duration::from_millis(450);
/// It ends by itself after this long without a voice.
const QUIET: Duration = Duration::from_secs(60);
/// How long the model stays in memory after its last use.
const KEEP: Duration = Duration::from_secs(180);
/// The level above which there is a voice.
pub const VOICE: f64 = 0.01;

const H: f64 = 52.0;
const LEAST: f64 = 190.0;
const MOST: f64 = 620.0;
/// Room around the pill for its shadow.
const EDGE: f64 = 44.0;
const DISC: f64 = 36.0;
const CLOSE: f64 = 28.0;
const PAD: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Listening,
    /// Talking is over; the last words are being read and then typed.
    Writing,
    /// Something to say before it goes.
    Note,
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    paint: Paint,
    take: u64,
    phase: Phase,
    open: bool,
    words: String,
    note: String,
    began: Instant,
    voice: Instant,
    /// The window in front when talking ended, which is where the words belong.
    target: Option<Option<u64>>,
    fade: Tween,
    width: Tween,
    level: Tween,
    glow: Tween,
    region: Cell<i32>,
}

type Shared = Rc<RefCell<State>>;

/// What a listener other than the typing gets to hear.
pub enum Heard {
    Level(f64),
    /// The words so far.
    Words(String),
    /// All that was said; empty when that was nothing.
    Text(String),
    Trouble(String),
}

type Ear = Rc<dyn Fn(Heard)>;

struct Worker {
    process: gio::Subprocess,
    input: gio::OutputStream,
}

thread_local! {
    static ONE: RefCell<Option<Shared>> = const { RefCell::new(None) };
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
    static TAKE: Cell<u64> = const { Cell::new(0) };
    /// Who the take is for when it isn't to be typed.
    static EAR: RefCell<Option<(u64, Ear)>> = const { RefCell::new(None) };
    /// The shortcut's keys are down, as far as the compositor has said.
    static DOWN: Cell<bool> = const { Cell::new(false) };
}

fn current() -> Option<Shared> {
    ONE.with(|one| one.borrow().clone())
}

fn phase() -> Option<Phase> {
    current().filter(|st| st.borrow().open).map(|st| st.borrow().phase)
}

pub fn command(app: &Rc<App>, verb: &str) -> &'static str {
    match (verb, phase()) {
        ("status", Some(Phase::Listening)) => "listening",
        ("status", Some(Phase::Writing)) => "writing",
        ("status", _) => if kit::speech::ready() { "off" } else { "not installed" },
        ("toggle", _) => { toggle(app); "ok" }
        ("start", Some(Phase::Listening | Phase::Writing)) => "ok",
        ("start", _) => { start(app); "ok" }
        ("stop", _) => { finish(); "ok" }
        ("cancel", _) => { cancel(); "ok" }
        _ => "dictate start | stop | toggle | cancel | status",
    }
}

/// One press starts it and the next ends it, where letting the keys go isn't told.
pub fn toggle(app: &Rc<App>) {
    match phase() {
        Some(Phase::Listening) => finish(),
        Some(Phase::Writing) => {}
        _ => start(app),
    }
}

pub fn down(app: &Rc<App>) {
    DOWN.set(true);
    toggle(app);
}

pub fn up(_: &Rc<App>) {
    DOWN.set(false);
    if current().is_some_and(|st| { let s = st.borrow(); s.open && s.phase == Phase::Listening && s.began.elapsed() >= HELD }) {
        finish();
    }
}

fn start(app: &Rc<App>) {
    if crate::lock::active() || crate::lock::confirmed() {
        return;
    }
    if !kit::speech::ready() {
        crate::config::settings("keyboard/speak-to-type", &app.cfg);
        return;
    }
    let take = TAKE.get() + 1;
    TAKE.set(take);
    lend(Heard::Text(String::new()));
    let how = if kit::speech::live(&crate::config::table()) { "live" } else { "quiet" };
    let heard = worker().and_then(|()| tell(&format!("start {take} {how}")));
    let app = app.clone();
    glib::spawn_future_local(async move {
        let output = gio::spawn_blocking(kit::wm::focused_output).await.ok().flatten();
        if TAKE.get() != take {
            return;
        }
        show(&app, output, take);
        if let Err(e) = heard {
            note(take, &e);
        } else if app.mic_muted.get() == Some(true) {
            let _ = tell("cancel");
            note(take, "The microphone is muted");
        }
    });
}

/// Takes the listener away and tells it why.
fn lend(last: Heard) {
    let ear = EAR.with(|e| e.borrow_mut().take());
    if let Some((_, ear)) = ear {
        ear(last);
    }
}

/// Listens for `ear` instead of typing, until [`enough`] or [`never_mind`].
pub fn listen(app: &Rc<App>, ear: impl Fn(Heard) + 'static) -> Result<(), String> {
    if app.mic_muted.get() == Some(true) {
        return Err("The microphone is muted".into());
    }
    if phase().is_some() {
        cancel();
    }
    lend(Heard::Text(String::new()));
    let take = TAKE.get() + 1;
    TAKE.set(take);
    // What it heard decides what happens, so the words are always shown.
    worker().and_then(|()| tell(&format!("start {take} live")))?;
    EAR.with(|e| *e.borrow_mut() = Some((take, Rc::new(ear))));
    Ok(())
}

pub fn enough() {
    if EAR.with(|e| e.borrow().is_some()) {
        let _ = tell("finish");
    }
}

pub fn never_mind() {
    if EAR.with(|e| e.borrow_mut().take()).is_some() {
        TAKE.set(TAKE.get() + 1);
        let _ = tell("cancel");
        rest();
    }
}

fn finish() {
    let Some(st) = current() else { return };
    let take = {
        let mut s = st.borrow_mut();
        if !s.open || s.phase != Phase::Listening {
            return;
        }
        s.phase = Phase::Writing;
        s.level.go(0.0, glib::monotonic_time(), 200, motion::STANDARD);
        s.take
    };
    let _ = tell("finish");
    fit(&st);
    glib::spawn_future_local(async move {
        let target = gio::spawn_blocking(|| kit::wm::focused_window().map(|w| w.id)).await.ok().flatten();
        if let Some(st) = current().filter(|st| st.borrow().take == take) {
            st.borrow_mut().target = Some(target);
        }
    });
}

fn cancel() {
    // A start still on its way gives up too.
    TAKE.set(TAKE.get() + 1);
    let _ = tell("cancel");
    hide();
}

/// Starts `alkyon hear` unless it runs.
fn worker() -> Result<(), String> {
    if WORKER.with(|w| w.borrow().is_some()) {
        return Ok(());
    }
    let failed = "Speak to type couldn't start".to_string();
    let exe = std::env::current_exe().map_err(|_| failed.clone())?;
    let flags = gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
    let process = crate::child::spawn(&[exe.as_os_str(), OsStr::new("hear")], flags).map_err(|_| failed.clone())?;
    let (Some(input), Some(output)) = (process.stdin_pipe(), process.stdout_pipe()) else { return Err(failed) };
    WORKER.with(|w| *w.borrow_mut() = Some(Worker { process: process.clone(), input }));
    glib::spawn_future_local(async move {
        let lines = gio::DataInputStream::new(&output);
        while let Ok(Some(line)) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
            if let Ok(v) = serde_json::from_str(&line) {
                take_in(&v);
            }
        }
        let ours = WORKER.with(|w| w.borrow_mut().take_if(|w| w.process == process).is_some());
        if ours {
            lend(Heard::Trouble("Listening stopped. Try again".into()));
        }
        if ours && let Some(st) = current().filter(|st| { let s = st.borrow(); s.open && s.phase != Phase::Note }) {
            let take = st.borrow().take;
            note(take, "Speak to type stopped. Try again");
        }
    });
    Ok(())
}

fn tell(line: &str) -> Result<(), String> {
    // A line is far shorter than what a pipe holds, so this doesn't wait.
    let input = WORKER.with(|w| w.borrow().as_ref().map(|w| w.input.clone())).ok_or("Speak to type couldn't start")?;
    input.write_all(format!("{line}\n").as_bytes(), gio::Cancellable::NONE).map(|_| ()).map_err(|_| "Speak to type stopped. Try again".to_string())
}

/// Lets the model go once nothing has been said for a while.
fn rest() {
    let take = TAKE.get();
    glib::timeout_add_local_once(KEEP, move || {
        if TAKE.get() == take && phase().is_none() && EAR.with(|e| e.borrow().is_none()) {
            // Its input closes with it, and it ends.
            WORKER.with(|w| w.borrow_mut().take());
        }
    });
}

fn take_in(v: &Value) {
    let ear = EAR.with(|e| e.borrow().as_ref().filter(|(take, _)| v["take"].as_u64() == Some(*take)).map(|(_, ear)| ear.clone()));
    if let Some(ear) = ear {
        if let Some(level) = v["level"].as_f64() {
            ear(Heard::Level(level));
        } else if let Some(words) = v["words"].as_str() {
            ear(Heard::Words(words.into()));
        } else if let Some(text) = v["text"].as_str() {
            lend(Heard::Text(text.into()));
            rest();
        } else if let Some(e) = v["error"].as_str() {
            lend(Heard::Trouble(e.into()));
            rest();
        }
        return;
    }
    let Some(st) = current().filter(|st| { let s = st.borrow(); s.open && v["take"].as_u64() == Some(s.take) && s.phase != Phase::Note }) else { return };
    let take = st.borrow().take;
    if let Some(level) = v["level"].as_f64() {
        let mut s = st.borrow_mut();
        if level > VOICE {
            s.voice = Instant::now();
        }
        let listening = s.phase == Phase::Listening;
        if listening {
            s.level.go(loud(level), glib::monotonic_time(), 110, motion::STANDARD);
        }
        let over = listening && s.voice.elapsed() > QUIET;
        drop(s);
        if over { finish() } else { kick(&st) }
    } else if let Some(words) = v["words"].as_str() {
        if !words.is_empty() {
            st.borrow_mut().words = words.into();
            fit(&st);
        }
    } else if let Some(text) = v["text"].as_str() {
        // It can also have ended by itself, after ten minutes.
        finish();
        let text = text.to_string();
        glib::spawn_future_local(async move { put(take, text).await });
    } else if let Some(e) = v["error"].as_str() {
        note(take, e);
    }
}

/// How loud a level looks, from 0 to 1. Loudness is heard by its ratios: from a whisper to a shout.
pub fn loud(level: f64) -> f64 {
    ((level.max(1e-4).log10() + 2.6) / 1.9).clamp(0.0, 1.0)
}

/// Whether `take` is still the one to write; not once it was cancelled or the screen locked.
fn wanted(take: u64) -> Option<Shared> {
    current().filter(|st| { let s = st.borrow(); s.open && s.take == take && s.phase == Phase::Writing }).filter(|_| !crate::lock::active() && !crate::lock::confirmed())
}

/// Types `text` where the user was when they stopped talking, or copies it if that's gone.
async fn put(take: u64, text: String) {
    if text.is_empty() {
        return note(take, "Didn't catch anything");
    }
    // With Super still down, the letters would be shortcuts.
    let since = Instant::now();
    while DOWN.get() && since.elapsed() < Duration::from_secs(5) {
        glib::timeout_future(Duration::from_millis(30)).await;
    }
    let held = DOWN.replace(false);
    // The shortcut that ended it may have been pressed this very moment, on niri for one.
    glib::timeout_future(Duration::from_millis(120)).await;
    let now = gio::spawn_blocking(|| kit::wm::focused_window().map(|w| w.id)).await.ok().flatten();
    let Some(st) = wanted(take) else { return };
    let (app, target) = { let s = st.borrow(); (s.app.clone(), s.target) };
    let there = crate::launcher::is_open(&app) || now.is_some() && target.is_none_or(|t| t == now);
    // Words after words already there need a space, which nothing here can know: one goes after.
    if !held && there && providers::wtype(&["-"], Some(&format!("{text} "))).await {
        hide();
        return;
    }
    if let Some(display) = gdk::Display::default() {
        display.clipboard().set_text(&text);
    }
    note(take, "Copied, as there was nowhere to type it");
}

fn note(take: u64, text: &str) {
    let Some(st) = current().filter(|st| st.borrow().take == take && st.borrow().open) else { return };
    {
        let mut s = st.borrow_mut();
        s.phase = Phase::Note;
        s.note = text.into();
        s.level.go(0.0, glib::monotonic_time(), 200, motion::STANDARD);
    }
    fit(&st);
    glib::timeout_add_local_once(Duration::from_millis(2600), move || {
        if current().is_some_and(|st| st.borrow().take == take) {
            hide();
        }
    });
}

fn hide() {
    let Some(st) = current() else { return };
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        s.open = false;
        s.fade.go(0.0, glib::monotonic_time(), 240, motion::LEAVE);
    }
    kick(&st);
    rest();
}

fn show(app: &Rc<App>, output: Option<String>, take: u64) {
    let Some(monitor) = crate::screens::for_output(output.as_deref()) else { return };
    if let Some(old) = ONE.with(|one| one.borrow_mut().take()) {
        destroy(&old);
    }
    let (w, h) = ((MOST + 2.0 * EDGE) as i32, (H + 2.0 * EDGE) as i32);
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("alkyon-dictate"));
    window.set_anchor(Edge::Bottom, true);
    window.set_exclusive_zone(-1);
    window.set_margin(Edge::Bottom, (crate::dock::room(&kit::screens::name(&monitor))[2] + 24 - EDGE as i32).max(0));
    // The keyboard stays with the app that is written in.
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(Some(&monitor));
    window.add_css_class("alkyon");
    let paint = Paint::new(w, h);
    crate::blur::glass(&window, &paint);
    let now = glib::monotonic_time();
    let mut fade = Tween::still(0.0);
    fade.go(1.0, now, 320, motion::SETTLE);
    let st = Rc::new(RefCell::new(State {
        app: app.clone(),
        window: window.clone(),
        paint: paint.clone(),
        take,
        phase: Phase::Listening,
        open: true,
        words: String::new(),
        note: String::new(),
        began: Instant::now(),
        voice: Instant::now(),
        target: None,
        fade,
        width: Tween::still(0.0),
        level: Tween::still(0.0),
        glow: Tween::still(0.0),
        region: Cell::new(0),
    }));
    let weak = Rc::downgrade(&st);
    paint.on_draw(move |s| {
        if let Some(st) = weak.upgrade() && let Ok(st) = st.try_borrow() {
            st.draw(s);
        }
    });
    let hover = gtk::EventControllerMotion::new();
    for (enter, weak) in [(true, Rc::downgrade(&st)), (false, Rc::downgrade(&st))] {
        let over = move |x: f64| {
            let Some(st) = weak.upgrade() else { return };
            {
                let mut s = st.borrow_mut();
                let to = f64::from(enter && s.on_close(x));
                if s.glow.target() != to {
                    s.glow.go(to, glib::monotonic_time(), if to > 0.0 { 160 } else { 240 }, motion::STANDARD);
                }
            }
            kick(&st);
        };
        if enter { hover.connect_motion(move |_, x, _| over(x)); } else { hover.connect_leave(move |_| over(0.0)); }
    }
    paint.add_controller(hover);
    let click = gtk::GestureClick::new();
    let weak = Rc::downgrade(&st);
    click.connect_released(move |_, _, x, _| {
        let Some(st) = weak.upgrade() else { return };
        let (close, listening) = { let s = st.borrow(); (s.on_close(x), s.phase == Phase::Listening) };
        if close { cancel() } else if listening { finish() }
    });
    paint.add_controller(click);
    ONE.with(|one| *one.borrow_mut() = Some(st.clone()));
    fit(&st);
    window.present();
}

fn destroy(st: &Shared) {
    let (window, paint) = { let s = st.borrow(); (s.window.clone(), s.paint.clone()) };
    draw::forget(&paint);
    window.destroy();
}

/// Lets the pill grow to what it says now.
fn fit(st: &Shared) {
    {
        let mut s = st.borrow_mut();
        let (text, _) = s.says();
        let to = (draw::width(&s.paint, &s.app.cfg, &text, 15.0, Face::Text(480)).ceil() + PAD + DISC + 12.0 + 12.0 + CLOSE + 12.0).clamp(LEAST, MOST);
        if s.width.target() == 0.0 {
            s.width.set(to);
        } else if s.width.target() != to {
            s.width.go(to, glib::monotonic_time(), 280, motion::EMPHASIZED_DECEL);
        }
    }
    kick(st);
}

fn kick(st: &Shared) {
    let s = st.borrow();
    let paint = s.paint.clone();
    paint.queue_draw();
    if kit::tag::has(&paint, "ticking") {
        return;
    }
    kit::tag::set(&paint, "ticking", true);
    let weak = Rc::downgrade(st);
    paint.add_tick_callback(move |paint, clock| {
        let Some(st) = weak.upgrade() else { return glib::ControlFlow::Break };
        let now = clock.frame_time();
        let (moving, open) = {
            let s = st.borrow();
            (s.phase == Phase::Writing && s.open || [&s.fade, &s.width, &s.level, &s.glow].iter().any(|t| !t.settled(now)), s.open)
        };
        if open && (crate::lock::active() || crate::lock::confirmed()) {
            glib::idle_add_local_once(cancel);
        }
        paint.queue_draw();
        if moving {
            return glib::ControlFlow::Continue;
        }
        kit::tag::clear(paint, "ticking");
        if !open {
            glib::idle_add_local_once(move || {
                if let Some(gone) = ONE.with(|one| one.borrow_mut().take_if(|now| Rc::ptr_eq(now, &st))) {
                    destroy(&gone);
                    App::trim();
                }
            });
        }
        glib::ControlFlow::Break
    });
}

/// `text` without its first words where the whole doesn't fit, as the newest are the ones to see.
fn tail(text: &str, room: f64, wide: impl Fn(&str) -> f64) -> String {
    if wide(text) <= room {
        return text.into();
    }
    let starts: Vec<usize> = text.match_indices(' ').map(|(i, _)| i + 1).collect();
    // The more words go, the narrower it gets.
    let at = starts.partition_point(|&i| wide(&format!("…{}", &text[i..])) > room);
    starts.get(at).map_or_else(|| text.into(), |&i| format!("…{}", &text[i..]))
}

impl State {
    /// The pill's text, and whether it's the user's own words.
    fn says(&self) -> (String, bool) {
        match self.phase {
            Phase::Note => (self.note.clone(), false),
            _ if !self.words.is_empty() => (self.words.clone(), true),
            Phase::Writing => ("Writing…".into(), false),
            Phase::Listening => ("Listening…".into(), false),
        }
    }

    fn left(&self, width: f64) -> f64 {
        ((MOST + 2.0 * EDGE - width) / 2.0).round()
    }

    fn on_close(&self, x: f64) -> bool {
        let w = self.width.target();
        x >= self.left(w) + w - CLOSE - 14.0
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map_or_else(glib::monotonic_time, |c| c.frame_time());
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        let w = self.width.value(now).round();
        if fade < 0.003 || w < 1.0 {
            return;
        }
        let (pal, cfg) = (self.app.glass_at(now), &self.app.cfg);
        let x = self.left(w);
        // Clicks beside the pill go to what is under it.
        if self.region.replace(w as i32) != w as i32 && let Some(surface) = self.window.surface() {
            surface.set_input_region(Some(&cairo::Region::create_rectangle(&cairo::RectangleInt::new(x as i32, EDGE as i32, w as i32, H as i32))));
        }
        s.push_opacity(fade);
        s.translate(&graphene::Point::new(0.0, (18.0 * (1.0 - fade)).round() as f32));
        let pill = draw::round(x, EDGE, w, H, H / 2.0);
        if !kit::effects::reduced() {
            s.append_outset_shadow(&pill, &gdk::RGBA::new(0.0, 0.0, 0.0, kit::style::shadow(0.34, pal.light()) as f32), 0.0, 10.0, 0.0, 30.0);
        }
        draw::edge(s, &pill, None, pal.body);
        draw::fill(s, &pill, pal.body);
        draw::lip(s, &pill, pal.body);
        let mid = EDGE + H / 2.0;
        let (cx, level) = (x + PAD + DISC / 2.0, self.level.value(now).clamp(0.0, 1.0));
        let disc = |r: f64| draw::round(cx - r, mid - r, 2.0 * r, 2.0 * r, r);
        let listening = self.phase == Phase::Listening;
        s.push_rounded_clip(&pill);
        if level > 0.01 {
            draw::fill(s, &disc(DISC / 2.0 + 7.0 * level), pal.accent.alpha(0.3));
        }
        s.pop();
        let (fill, ink) = match self.phase {
            Phase::Note => (pal.ink_main.alpha(0.09), pal.ink_sec),
            Phase::Writing => (pal.ink_main.alpha(0.09 + 0.05 * (now as f64 / 260_000.0).sin()), pal.ink_sec),
            Phase::Listening => (pal.accent, pal.on_accent),
        };
        draw::fill(s, &disc(DISC / 2.0 - 2.0), fill);
        let glyph = match self.phase {
            Phase::Note => "info",
            Phase::Writing => "edit",
            Phase::Listening => "mic",
        };
        draw::icon(s, &self.paint, cfg, glyph, 20.0, true, ink, cx, mid);
        let (text, own) = self.says();
        let from = x + PAD + DISC + 12.0;
        let end = x + w - CLOSE - 12.0;
        let room = end - 12.0 - from;
        let face = Face::Text(480);
        let text = tail(&text, room, |t| draw::width(&self.paint, cfg, t, 15.0, face));
        let ink = if own && listening { pal.ink_main } else if own { pal.ink_sec } else { pal.ink_meta };
        draw::text(s, &self.paint, cfg, &text, 15.0, face, ink, from, mid, room + 2.0, pango::Alignment::Left);
        let glow = self.glow.value(now).clamp(0.0, 1.0);
        let (bx, r) = (end + CLOSE / 2.0, CLOSE / 2.0);
        if glow > 0.01 {
            draw::fill(s, &draw::round(bx - r, mid - r, CLOSE, CLOSE, r), pal.ink_main.alpha(0.1 * glow));
        }
        draw::icon(s, &self.paint, cfg, "close", 18.0, false, pal.ink_meta.mix(pal.ink_main, 1.0 - glow), bx, mid);
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_keeps_its_newest_words() {
        let wide = |t: &str| t.chars().count() as f64;
        assert_eq!(tail("one two", 10.0, wide), "one two");
        assert_eq!(tail("one two three four", 11.0, wide), "…three four");
        assert_eq!(tail("ένα δύο τρία", 9.0, wide), "…δύο τρία");
        assert_eq!(tail("incomprehensibly", 5.0, wide), "incomprehensibly");
    }
}
