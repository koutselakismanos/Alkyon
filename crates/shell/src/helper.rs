//! The helper: a kingfisher that sits on the desktop and leads your Claude Code and Codex projects.
//! Hold its keys and talk, or click it and talk or type. What plainly goes to one project goes
//! there; for the rest it has Claude or Codex decide which projects to ask or tell what, and puts
//! together what they bring back (see [`lead`]). A question goes off at once to a copy of the
//! project's conversation that can only read; anything else waits a moment in which it can be
//! stopped. Permissions come to its bubble, and only a click there allows anything.

mod bird;
mod find;
mod lead;
mod link;

use crate::app::App;
use crate::dictate::{self, Heard};
use crate::draw;
use crate::paint::Paint;
use bird::Pose;
use find::{Doing, Meant, Project, Tool};
use gtk::{cairo, gdk, gio, glib, graphene, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use kit::ui;
use link::{Event, Link, Permit};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The bird's size on screen, and its window's.
const BIRD: f64 = 84.0;
const NEST: i32 = 104;
const WIDTH: i32 = 380;
/// Room around the bubble for its shadow.
const EDGE: i32 = 36;
const GAP: i32 = 4;
const SIDE: i32 = 20;
/// The menu bar's room, which the bird stays out of.
const TOP: i32 = 44;
/// The height an answer or a permission can take before it scrolls.
const TALL: i32 = 260;

/// A tap listens until this long after the last voice.
const PAUSE: Duration = Duration::from_millis(1800);
/// It gives up when nobody has said anything for this long.
const SILENCE: Duration = Duration::from_secs(8);
/// How long the project last talked to is still meant when none is named.
const RECENT: Duration = Duration::from_secs(600);
/// A permission that has just come up can't be allowed yet, as the click may have been for
/// something else.
const LOOK_FIRST: Duration = Duration::from_millis(700);
/// How long something that isn't only a question is shown before it goes off by itself.
const MOMENT: Duration = Duration::from_secs(4);
/// Most of the last exchanges the lead hears about.
const BEFORE: usize = 3;
/// How often other Claude sessions are asked whether they wait for someone.
const ROUND: u32 = 20;
/// Most conversations kept in the list.
const KEPT: usize = 6;

enum Stage {
    Working,
    Done,
    SignedOut,
    Trouble(String),
}

struct Job {
    id: u64,
    project: Project,
    asks: bool,
    said: String,
    text: String,
    /// The last message has ended, so the next piece of text begins a new one.
    fresh: bool,
    doing: String,
    stage: Stage,
    permits: Vec<(Permit, Instant)>,
    link: Option<Rc<Link>>,
    seen: bool,
}

/// A project's part in something the lead does.
struct Part {
    project: Project,
    asks: bool,
    text: String,
    /// Its job, once it's sent.
    job: Option<u64>,
    came: Option<Result<String, String>>,
}

enum At {
    Deciding,
    /// The parts that aren't sent yet go off when the moment is over, or at "Send".
    Ready,
    Working,
    Done,
    Stopped,
    Trouble(String),
}

/// One thing said that the lead takes care of.
struct Task {
    id: u64,
    said: String,
    projects: Vec<Project>,
    parts: Vec<Part>,
    again: bool,
    rounds: usize,
    reply: String,
    at: At,
    seen: bool,
    /// The lead at work on it; ending that ends its process.
    run: Option<glib::JoinHandle<()>>,
}

#[derive(Clone)]
enum View {
    Home,
    Listening,
    /// Talking is over and the words are being read, or the projects looked up.
    Finding,
    Choose { text: String, asks: bool, list: Vec<Project> },
    Ready { text: String, asks: bool, project: Project },
    Job(u64),
    Task(u64),
    /// Neither Claude Code nor Codex is on this computer.
    Missing,
    Trouble(String),
}

struct Bird {
    window: gtk::Window,
    /// The screen it was placed for, and what tells when that changes size.
    monitor: gdk::Monitor,
    resized: Option<glib::SignalHandlerId>,
    paint: Paint,
    size: (i32, i32),
    /// Its window's left and bottom distance from the screen's edges.
    at: Cell<(f64, f64)>,
}

struct Bubble {
    window: gtk::Window,
    root: gtk::Box,
    holder: gtk::Box,
    entry: gtk::Entry,
    mic: gtk::Button,
    body: gtk::Box,
    /// The label that grows as words arrive, and the line under it.
    live: RefCell<Option<gtk::Label>>,
    status: RefCell<Option<gtk::Label>>,
}

#[derive(Default)]
struct Motions {
    tilt: Option<Tween>,
    crest: Option<Tween>,
    hop: Option<Tween>,
    blink: Option<Tween>,
    look: Option<Tween>,
    wing: Option<Tween>,
    level: Option<Tween>,
    glow: Option<Tween>,
}

struct Helper {
    app: Rc<App>,
    bird: RefCell<Option<Bird>>,
    bubble: RefCell<Option<Bubble>>,
    css: gtk::CssProvider,
    view: RefCell<View>,
    jobs: RefCell<Vec<Job>>,
    tasks: RefCell<Vec<Task>>,
    /// What was said and answered lately, for what "it" means next.
    before: RefCell<Vec<(String, String, Instant)>>,
    next: Cell<u64>,
    projects: RefCell<Vec<Project>>,
    /// A project picked from the list, for what is said next.
    aim: RefCell<Option<Project>>,
    last: RefCell<Option<(Project, Instant)>>,
    /// Each listening, so that what belongs to an earlier one is dropped.
    take: Cell<u64>,
    began: Cell<Instant>,
    voice: Cell<Option<Instant>>,
    /// The keys are held: letting them go ends it, and a pause doesn't.
    held: Cell<bool>,
    /// Other sessions that wait for someone.
    waiting: Cell<usize>,
    motion: RefCell<Motions>,
    idle: RefCell<Option<glib::SourceId>>,
    watch: RefCell<Option<glib::SourceId>>,
}

thread_local! {
    static ONE: RefCell<Option<Rc<Helper>>> = const { RefCell::new(None) };
}

fn current() -> Option<Rc<Helper>> {
    ONE.with(|one| one.borrow().clone())
}

fn helper(app: &Rc<App>) -> Rc<Helper> {
    if let Some(h) = current() {
        return h;
    }
    let css = gtk::CssProvider::new();
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
    }
    let h = Rc::new(Helper {
        app: app.clone(), css,
        bird: RefCell::default(), bubble: RefCell::default(), view: RefCell::new(View::Home), jobs: RefCell::default(), tasks: RefCell::default(), before: RefCell::default(),
        next: Cell::new(1), projects: RefCell::default(), aim: RefCell::default(), last: RefCell::default(),
        take: Cell::new(0), began: Cell::new(Instant::now()), voice: Cell::new(None), held: Cell::new(false), waiting: Cell::new(0),
        motion: RefCell::default(), idle: RefCell::default(), watch: RefCell::default(),
    });
    h.style();
    ONE.with(|one| *one.borrow_mut() = Some(h.clone()));
    h
}

/// Shows or hides the bird as the settings say. It's there without Claude Code or Codex too:
/// that it stays away would tell nobody what is missing.
pub fn apply(app: &Rc<App>) {
    if kit::helper::shown(&crate::config::table()) {
        helper(app).perch();
    } else if let Some(h) = current() {
        h.leave();
    }
}

/// The colours changed.
pub fn restyle() {
    if let Some(h) = current() {
        h.style();
        h.redraw();
    }
}

pub fn toggle(app: &Rc<App>) {
    let h = helper(app);
    let listening = matches!(*h.view.borrow(), View::Listening) && h.is_open();
    if listening { dictate::enough() } else { h.listen(false) }
}

pub fn down(app: &Rc<App>) {
    let h = helper(app);
    let listening = matches!(*h.view.borrow(), View::Listening) && h.is_open();
    if listening { dictate::enough() } else { h.listen(true) }
}

pub fn up() {
    let Some(h) = current() else { return };
    if h.held.replace(false) && matches!(*h.view.borrow(), View::Listening) && h.began.get().elapsed() >= dictate::HELD {
        dictate::enough();
    }
}

pub fn command(app: &Rc<App>, words: &[String]) -> String {
    let h = helper(app);
    match words.first().map_or("show", String::as_str) {
        "show" => h.home(),
        "hide" => h.close(),
        "talk" => toggle(app),
        "say" => {
            let text = words[1..].join(" ");
            if text.trim().is_empty() {
                return "helper say <words>".into();
            }
            h.show(View::Finding, false);
            h.hear(text);
        }
        "status" => {
            let view = match &*h.view.borrow() {
                View::Home => "home", View::Listening => "listening", View::Finding => "finding", View::Choose { .. } => "choose",
                View::Ready { .. } => "ready", View::Job(_) => "project", View::Task(_) => "task", View::Missing => "missing", View::Trouble(_) => "trouble",
            };
            let jobs: Vec<_> = h.jobs.borrow().iter().map(|j| serde_json::json!({
                "project": j.project.name, "tool": j.project.tool.name(), "question": j.asks, "needs_you": !j.permits.is_empty(), "text": j.text,
                "state": match &j.stage { Stage::Working => "working", Stage::Done => "done", Stage::SignedOut => "signed out", Stage::Trouble(_) => "trouble" },
            })).collect();
            let tasks: Vec<_> = h.tasks.borrow().iter().map(|t| serde_json::json!({
                "said": t.said, "reply": t.reply, "projects": t.parts.iter().map(|p| &p.project.name).collect::<Vec<_>>(),
                "state": match &t.at { At::Deciding => "deciding", At::Ready => "ready", At::Working => "working", At::Done => "done", At::Stopped => "stopped", At::Trouble(_) => "trouble" },
            })).collect();
            return serde_json::json!({ "open": h.is_open(), "view": view, "jobs": jobs, "tasks": tasks, "waiting": h.waiting.get() }).to_string();
        }
        _ => return "helper show | hide | talk | say <words> | status".into(),
    }
    "ok".into()
}

fn place_file() -> std::path::PathBuf {
    kit::theme::state_dir().join("helper-place")
}

/// Where the bird was left, as parts of the free width and height, from the left and the bottom.
fn remembered() -> (f64, f64) {
    let text = std::fs::read_to_string(place_file()).unwrap_or_default();
    let mut parts = text.split_whitespace().filter_map(|n| n.parse::<f64>().ok()).filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 1.0));
    match (parts.next(), parts.next()) {
        (Some(x), Some(y)) => (x, y),
        _ => (1.0, 0.0),
    }
}

fn ago(stamp: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    match (now - stamp).max(0) {
        0..120 => "Just now".into(),
        s @ 120..7200 => format!("{} minutes ago", s / 60),
        s @ 7200..172_800 => format!("{} hours ago", s / 3600),
        s => format!("{} days ago", s / 86_400),
    }
}

/// `text` as one line of at most `most` letters.
fn short(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most { line } else { format!("{}…", line.chars().take(most).collect::<String>().trim_end()) }
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    // As wide as the bubble, which a long text would widen otherwise.
    l.set_max_width_chars(34);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l.set_hexpand(true);
    l.add_css_class(class);
    l
}

fn line(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_ellipsize(pango::EllipsizeMode::End);
    // It gets the room there is and never asks for more, which would widen the bubble.
    l.set_max_width_chars(34);
    l.add_css_class(class);
    l
}

fn button(text: &str, kind: &str, act: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("hp-pill");
    if !kind.is_empty() { b.add_css_class(kind); }
    b.connect_clicked(move |_| act());
    b
}

fn round(symbol: &str, tip: &str, act: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&ui::sym(symbol)));
    b.add_css_class("hp-round");
    b.set_valign(gtk::Align::Center);
    b.set_tooltip_text(Some(tip));
    b.connect_clicked(move |_| act());
    b
}

/// `w` in a box that grows with it up to [`TALL`] and scrolls from there.
fn scrolled(w: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let s = gtk::ScrolledWindow::new();
    s.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    s.set_propagate_natural_height(true);
    s.set_max_content_height(TALL);
    s.set_child(Some(w));
    s
}

impl Helper {
    fn style(&self) {
        let pal = self.app.palette.get();
        let c = draw::css;
        let r = self.app.round();
        let px = |v: f64| format!("{}px", (v * r).round());
        self.css.load_from_string(&format!(
            r#"
.hp-card {{ background: {body}; color: {main}; border-radius: {card}; padding: 14px; font-family: "{font}", sans-serif; font-size: 14px; box-shadow: 0 10px 30px rgba(0,0,0,{shade:.3}){rim}; }}
.hp-title {{ font-size: 15px; font-weight: 600; }}
.hp-meta {{ color: {meta}; font-size: 12.5px; }}
.hp-said {{ color: {meta}; font-size: 13px; }}
.hp-words {{ font-size: 16px; font-weight: 480; }}
.hp-words.faint {{ color: {faint}; }}
.hp-badge {{ color: {meta}; background: {rest}; border-radius: 999px; font-size: 11.5px; font-weight: 520; padding: 3px 9px; }}
.hp-row {{ background: transparent; color: {main}; border: none; box-shadow: none; outline: none; border-radius: {row}; padding: 7px 10px; min-height: 0; transition: background-color 200ms; }}
.hp-row:hover, .hp-row:focus-visible {{ background: {hover}; }}
.hp-row .hp-name {{ font-size: 14px; font-weight: 520; }}
.hp-dot {{ min-width: 8px; min-height: 8px; border-radius: 4px; background: {rest}; }}
.hp-dot.working {{ background: {accent}; }}
.hp-dot.waiting {{ background: {risk}; }}
.hp-dot.done {{ background: {good}; }}
.hp-code {{ background: {rest}; border-radius: {ctl}; }}
.hp-code label {{ font-family: monospace; font-size: 12.5px; padding: 9px 11px; }}
.hp-pill {{ background: {rest}; color: {main}; border: none; box-shadow: none; outline: none; border-radius: 999px; padding: 6px 16px; min-height: 20px; font-size: 13.5px; font-weight: 520; transition: background-color 200ms; }}
.hp-pill:hover, .hp-pill:focus-visible {{ background: {hover}; }}
.hp-pill.accent {{ background: {accent}; color: {on}; }}
.hp-pill.accent:hover, .hp-pill.accent:focus-visible {{ background: {lit}; }}
.hp-round {{ background: {rest}; color: {sec}; border: none; box-shadow: none; outline: none; border-radius: 999px; min-width: 36px; min-height: 36px; padding: 0; font-size: 19px; transition: background-color 200ms; }}
.hp-round:hover, .hp-round:focus-visible {{ background: {hover}; }}
.hp-round.small {{ min-width: 28px; min-height: 28px; font-size: 17px; background: transparent; }}
.hp-round.small:hover, .hp-round.small:focus-visible {{ background: {hover}; }}
.hp-round.on {{ background: {accent}; color: {on}; }}
.hp-entry {{ background: {rest}; color: {main}; caret-color: {accent}; border: none; box-shadow: none; outline: none; border-radius: 999px; padding: 0 14px; min-height: 36px; font-size: 14px; }}
.hp-entry text > placeholder {{ color: {faint}; }}
.hp-risk {{ color: {risk}; }}
"#,
            body = c(pal.body), main = c(pal.ink_main), sec = c(pal.ink_sec), meta = c(pal.ink_meta), faint = c(pal.ink_faint),
            accent = c(pal.accent), on = c(pal.on_accent), risk = c(pal.risk), good = c(pal.green()), lit = c(pal.accent.mix(pal.ink_main, 0.9)),
            rest = c(pal.ink_main.alpha(0.08)), hover = c(pal.ink_main.alpha(0.15)),
            shade = kit::style::shadow(0.34, pal.light()),
            rim = if pal.light() { format!(", 0 0 0 1px {}", c(pal.ink_main.alpha(0.08))) } else { String::new() },
            card = px(24.0), row = px(12.0), ctl = px(12.0),
            font = self.app.cfg.font,
        ));
    }

    // --- The bird ---

    fn perch(self: &Rc<Self>) {
        let Some(monitor) = crate::screens::for_output(None) else { return };
        let area = monitor.geometry();
        if self.bird.borrow().as_ref().is_some_and(|b| b.monitor == monitor && b.size == (area.width(), area.height())) {
            return;
        }
        self.unperch();
        let size = (area.width(), area.height());
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("alkyon-helper-bird"));
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_monitor(Some(&monitor));
        window.add_css_class("alkyon");
        let paint = Paint::new(NEST, NEST);
        paint.set_cursor_from_name(Some("pointer"));
        window.set_child(Some(&paint));
        let weak = Rc::downgrade(self);
        paint.on_draw(move |s| {
            if let Some(h) = weak.upgrade() { h.draw(s); }
        });
        let (x, y) = remembered();
        let low = f64::from(crate::dock::room(&kit::screens::name(&monitor))[2] + 8);
        let at = (
            f64::from(SIDE) + x * f64::from(size.0 - NEST - 2 * SIDE),
            low + y * (f64::from(size.1 - NEST - TOP) - low).max(0.0),
        );
        window.set_margin(Edge::Left, at.0 as i32);
        window.set_margin(Edge::Bottom, at.1 as i32);
        self.handle(&paint);
        // A screen can change size or scale at any time, a virtual machine's above all, and the
        // place it has now may not be on the new one.
        let weak = Rc::downgrade(self);
        let resized = monitor.connect_geometry_notify(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(h) = weak.upgrade() && h.bird.borrow().is_some() {
                    h.perch();
                    h.place();
                }
            });
        });
        *self.bird.borrow_mut() = Some(Bird { window: window.clone(), resized: Some(resized), monitor, paint, size, at: Cell::new(at) });
        window.present();
        self.flutter();
        self.look_round();
    }

    fn unperch(&self) {
        for timer in [&self.idle, &self.watch] {
            if let Some(id) = timer.borrow_mut().take() { id.remove(); }
        }
        if let Some(mut bird) = self.bird.borrow_mut().take() {
            if let Some(id) = bird.resized.take() { bird.monitor.disconnect(id); }
            draw::forget(&bird.paint);
            bird.window.destroy();
        }
    }

    fn leave(&self) {
        self.unperch();
    }

    /// Clicks, and dragging it somewhere else.
    fn handle(self: &Rc<Self>, paint: &Paint) {
        let drag = gtk::GestureDrag::new();
        let moved = Rc::new(Cell::new(false));
        let (weak, far) = (Rc::downgrade(self), moved.clone());
        drag.connect_drag_begin(move |_, _, _| far.set(false));
        let far = moved.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            let Some(h) = weak.upgrade() else { return };
            if !far.get() && dx.hypot(dy) < 6.0 {
                return;
            }
            far.set(true);
            let bird = h.bird.borrow();
            let Some(bird) = bird.as_ref() else { return };
            // The window moves along, so each offset is what is left to go.
            let (x, y) = bird.at.get();
            let at = ((x + dx).clamp(0.0, f64::from(bird.size.0 - NEST)), (y - dy).clamp(0.0, f64::from(bird.size.1 - NEST - TOP)));
            bird.at.set(at);
            bird.window.set_margin(Edge::Left, at.0 as i32);
            bird.window.set_margin(Edge::Bottom, at.1 as i32);
            h.place();
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            let Some(h) = weak.upgrade() else { return };
            if !moved.get() {
                let h = h.clone();
                glib::idle_add_local_once(move || if h.is_open() { h.close() } else { h.home() });
                return;
            }
            let bird = h.bird.borrow();
            let Some(bird) = bird.as_ref() else { return };
            let (x, y) = bird.at.get();
            let part = |v: f64, from: f64, free: f64| ((v - from) / free.max(1.0)).clamp(0.0, 1.0);
            let low = f64::from(crate::dock::room(&bird.window.monitor().map(|m| kit::screens::name(&m)).unwrap_or_default())[2] + 8);
            let text = format!("{:.4} {:.4}\n", part(x, f64::from(SIDE), f64::from(bird.size.0 - NEST - 2 * SIDE)), part(y, low, f64::from(bird.size.1 - NEST - TOP) - low));
            let _ = kit::atomic::write(&place_file(), text.as_bytes());
            bird.paint.queue_draw();
        });
        paint.add_controller(drag);
        let hover = gtk::EventControllerMotion::new();
        for enter in [true, false] {
            let weak = Rc::downgrade(self);
            let over = move || {
                let Some(h) = weak.upgrade() else { return };
                h.go(|m| &mut m.glow, if enter { 1.0 } else { 0.0 }, if enter { 160 } else { 240 });
                h.pose();
            };
            if enter { hover.connect_enter(move |_, _, _| over()); } else { hover.connect_leave(move |_| over()); }
        }
        paint.add_controller(hover);
    }

    fn go(self: &Rc<Self>, which: impl Fn(&mut Motions) -> &mut Option<Tween>, to: f64, ms: i64) {
        {
            let mut m = self.motion.borrow_mut();
            let t = which(&mut m).get_or_insert_with(|| Tween::still(0.0));
            if t.target() == to {
                return;
            }
            if motion::reduced() { t.set(to) } else { t.go(to, glib::monotonic_time(), ms, motion::STANDARD) }
        }
        self.tick();
    }

    fn tick(self: &Rc<Self>) {
        let bird = self.bird.borrow();
        let Some(bird) = bird.as_ref() else { return };
        bird.paint.queue_draw();
        if kit::tag::has(&bird.paint, "ticking") {
            return;
        }
        kit::tag::set(&bird.paint, "ticking", true);
        let weak = Rc::downgrade(self);
        bird.paint.add_tick_callback(move |paint, clock| {
            let Some(h) = weak.upgrade() else { return glib::ControlFlow::Break };
            paint.queue_draw();
            let now = clock.frame_time();
            let m = h.motion.borrow();
            if [&m.tilt, &m.crest, &m.hop, &m.blink, &m.look, &m.wing, &m.level, &m.glow].iter().any(|t| t.as_ref().is_some_and(|t| !t.settled(now))) {
                return glib::ControlFlow::Continue;
            }
            kit::tag::clear(paint, "ticking");
            glib::ControlFlow::Break
        });
    }

    /// Turns the bird to what it's doing now.
    fn pose(self: &Rc<Self>) {
        let view = if self.is_open() { Some(self.view.borrow().clone()) } else { None };
        let listening = matches!(view, Some(View::Listening));
        let hovered = self.motion.borrow().glow.as_ref().is_some_and(|g| g.target() > 0.0);
        let needs = self.jobs.borrow().iter().any(|j| !j.permits.is_empty());
        self.go(|m| &mut m.crest, if listening || needs { 1.0 } else if hovered { 0.6 } else { 0.15 }, 260);
        self.go(|m| &mut m.tilt, if listening { -0.2 } else if hovered { -0.07 } else { 0.0 }, 320);
        if !listening { self.go(|m| &mut m.level, 0.0, 200); }
        self.redraw();
    }

    fn redraw(&self) {
        if let Some(bird) = self.bird.borrow().as_ref() { bird.paint.queue_draw(); }
    }

    /// Up and down once, the wings half open.
    fn hop(self: &Rc<Self>) {
        if motion::reduced() || self.bird.borrow().is_none() {
            return;
        }
        self.go(|m| &mut m.hop, 1.0, 170);
        self.go(|m| &mut m.wing, 0.8, 170);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(190), move || {
            if let Some(h) = weak.upgrade() {
                h.go(|m| &mut m.hop, 0.0, 210);
                h.go(|m| &mut m.wing, 0.0, 300);
            }
        });
    }

    /// A blink or a look around every few seconds; it stands still in between, as drawing it
    /// all the time would keep the computer awake for nothing.
    fn flutter(self: &Rc<Self>) {
        let busy = self.jobs.borrow().iter().any(|j| matches!(j.stage, Stage::Working)) || self.tasks.borrow().iter().any(|t| matches!(t.at, At::Deciding));
        let wait = if busy { 1100 } else { 3200 + u64::from(glib::random_int_range(0, 3200).unsigned_abs()) };
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(wait), move || {
            let Some(h) = weak.upgrade() else { return };
            h.idle.borrow_mut().take();
            if !motion::reduced() && !crate::lock::active() {
                let listening = h.is_open() && matches!(*h.view.borrow(), View::Listening);
                if busy && !listening {
                    // At work: it looks from one side to the other.
                    let now = h.motion.borrow().look.as_ref().map_or(0.0, Tween::target);
                    let to = if now > 0.0 { -1.0 } else { 1.0 };
                    h.go(|m| &mut m.look, to, 260);
                    h.go(|m| &mut m.tilt, if to > 0.0 { -0.09 } else { 0.07 }, 360);
                } else {
                    h.go(|m| &mut m.look, 0.0, 260);
                    h.go(|m| &mut m.blink, 1.0, 80);
                    let weak = Rc::downgrade(&h);
                    glib::timeout_add_local_once(Duration::from_millis(110), move || {
                        if let Some(h) = weak.upgrade() { h.go(|m| &mut m.blink, 0.0, 110); }
                    });
                }
            }
            h.flutter();
        });
        if let Some(old) = self.idle.borrow_mut().replace(id) { old.remove(); }
    }

    /// Asks now and then whether a Claude session elsewhere waits for someone.
    fn look_round(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local(ROUND, move || {
            let Some(h) = weak.upgrade() else { return glib::ControlFlow::Break };
            if !crate::lock::active() {
                let ours = h.ours();
                glib::spawn_future_local(async move {
                    let n = gio::spawn_blocking(move || find::waiting(&ours)).await.unwrap_or(0);
                    if n > h.waiting.replace(n) { h.hop(); }
                    h.redraw();
                });
            }
            glib::ControlFlow::Continue
        });
        if let Some(old) = self.watch.borrow_mut().replace(id) { old.remove(); }
    }

    fn ours(&self) -> Vec<u32> {
        self.jobs.borrow().iter().filter_map(|j| j.link.as_ref().and_then(|l| l.pid())).collect()
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let Ok(bird) = self.bird.try_borrow() else { return };
        let Some(bird) = bird.as_ref() else { return };
        let now = bird.paint.frame_clock().map_or_else(glib::monotonic_time, |c| c.frame_time());
        let m = self.motion.borrow();
        let v = |t: &Option<Tween>| t.as_ref().map_or(0.0, |t| t.value(now));
        let pal = self.app.palette_at(now);
        let (w, mid) = (f64::from(NEST), f64::from(NEST) / 2.0);
        let listening = self.is_open() && matches!(*self.view.borrow(), View::Listening);
        if listening {
            let r = 38.0 + 12.0 * v(&m.level);
            draw::fill(s, &draw::round(mid - r, mid - r, 2.0 * r, 2.0 * r, r), pal.accent.alpha(0.32));
        }
        // It looks toward the middle of the screen.
        let left = bird.at.get().0 + mid > f64::from(bird.size.0) / 2.0;
        let pose = Pose { tilt: v(&m.tilt), crest: v(&m.crest), hop: v(&m.hop), blink: v(&m.blink), look: v(&m.look), wing: v(&m.wing) };
        let c = s.append_cairo(&graphene::Rect::new(0.0, 0.0, NEST as f32, NEST as f32));
        let scale = (BIRD + 2.0 * v(&m.glow)) / bird::SIZE;
        c.translate(mid, mid);
        c.scale(if left { scale } else { -scale }, scale);
        c.translate(-bird::SIZE / 2.0, -bird::SIZE / 2.0);
        bird::draw(&c, &pose);
        drop(c);
        let jobs = self.jobs.borrow();
        let needs = jobs.iter().filter(|j| !j.permits.is_empty()).count() + self.waiting.get();
        let fresh = jobs.iter().any(|j| !j.seen && !matches!(j.stage, Stage::Working)) || self.tasks.borrow().iter().any(|t| !t.seen);
        let bx = if left { w - 22.0 } else { 22.0 };
        if needs > 0 {
            draw::fill(s, &draw::round(bx - 10.0, 10.0, 20.0, 20.0, 10.0), kit::palette::RED);
            draw::centered(s, &bird.paint, &self.app.cfg, &needs.min(9).to_string(), 12.0, draw::Face::Number(700), kit::palette::Rgb::new(1.0, 1.0, 1.0), bx, 20.0);
        } else if fresh {
            draw::fill(s, &draw::round(bx - 7.0, 13.0, 14.0, 14.0, 7.0), kit::palette::GREEN);
        }
    }

    // --- The bubble ---

    fn is_open(&self) -> bool {
        self.bubble.borrow().is_some()
    }

    fn home(self: &Rc<Self>) {
        // Looked at each time, so it goes on by itself once one is installed.
        if !find::any_tool() {
            return self.show(View::Missing, true);
        }
        // What wants the user most comes first.
        let needs = self.jobs.borrow().iter().rev().find(|j| !j.permits.is_empty()).map(|j| View::Job(j.id));
        let task = || self.tasks.borrow().iter().rev().find(|t| !t.seen).map(|t| View::Task(t.id));
        let job = || self.jobs.borrow().iter().rev().find(|j| !j.seen).map(|j| View::Job(j.id));
        self.show(needs.or_else(task).or_else(job).unwrap_or(View::Home), true);
        self.refresh();
    }

    /// Reads the projects again, and shows them if they're what is on screen.
    fn refresh(self: &Rc<Self>) {
        let (h, ours) = (self.clone(), self.ours());
        glib::spawn_future_local(async move {
            let list = gio::spawn_blocking(move || find::all(&ours)).await.unwrap_or_default();
            h.waiting.set(list.iter().filter(|p| p.doing == Doing::Waiting).count());
            h.redraw();
            let changed = *h.projects.borrow() != list;
            *h.projects.borrow_mut() = list;
            if changed && h.is_open() && matches!(*h.view.borrow(), View::Home) { h.fill(); }
        });
    }

    /// Shows `view`, opening the bubble if it has to. `keys`: the keyboard goes to it.
    fn show(self: &Rc<Self>, view: View, keys: bool) {
        if crate::lock::active() || crate::lock::confirmed() {
            return;
        }
        if !matches!(view, View::Listening) {
            dictate::never_mind();
        }
        if let View::Job(id) = view && let Some(j) = self.jobs.borrow_mut().iter_mut().find(|j| j.id == id) {
            j.seen = true;
        }
        if let View::Task(id) = view && let Some(t) = self.tasks.borrow_mut().iter_mut().find(|t| t.id == id) {
            t.seen = true;
        }
        // What was about to go off goes only while it's in sight.
        self.hold(if let View::Task(id) = view { Some(id) } else { None });
        *self.view.borrow_mut() = view;
        let opening = self.bubble.borrow().is_none();
        if opening { self.build(); }
        self.fill();
        let bubble = self.bubble.borrow();
        let Some(b) = bubble.as_ref() else { return };
        if keys {
            b.window.set_keyboard_mode(KeyboardMode::Exclusive);
            b.entry.grab_focus();
            // Held only until it has the keyboard: a click elsewhere takes it away again.
            let window = b.window.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(350), move || {
                if let Some(w) = window.upgrade() && w.keyboard_mode() == KeyboardMode::Exclusive { w.set_keyboard_mode(KeyboardMode::OnDemand); }
            });
        }
        if opening {
            b.window.present();
            ui::settle(&b.root, &b.holder, EDGE, true, || {});
        }
        drop(bubble);
        self.pose();
    }

    fn close(self: &Rc<Self>) {
        dictate::never_mind();
        self.take.set(self.take.get() + 1);
        self.aim.borrow_mut().take();
        self.hold(None);
        let Some(b) = self.bubble.borrow_mut().take() else { return };
        b.window.set_keyboard_mode(KeyboardMode::None);
        let window = b.window.clone();
        ui::settle(&b.root, &b.holder, EDGE, false, move || {
            window.destroy();
            App::trim();
        });
        self.pose();
    }

    fn build(self: &Rc<Self>) {
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Top);
        window.set_namespace(Some("alkyon-helper"));
        window.set_anchor(Edge::Left, true);
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_monitor(crate::screens::for_output(None).as_ref());
        window.add_css_class("alkyon");
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_opacity(0.0);
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.set_margin_start(EDGE);
        holder.set_margin_end(EDGE);
        holder.set_margin_top(EDGE);
        holder.set_margin_bottom(EDGE);
        let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
        card.add_css_class("hp-card");
        card.set_size_request(WIDTH, -1);
        card.set_overflow(gtk::Overflow::Hidden);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let entry = gtk::Entry::new();
        entry.add_css_class("hp-entry");
        entry.set_hexpand(true);
        entry.set_max_length(4000);
        let weak = Rc::downgrade(self);
        entry.connect_activate(move |e| {
            let Some(h) = weak.upgrade() else { return };
            let text = e.text().trim().to_string();
            e.set_text("");
            let view = h.view.borrow().clone();
            match view {
                View::Ready { text: said, asks, project } if text.is_empty() => h.start(project, asks, said),
                View::Task(id) if text.is_empty() => h.send(id),
                _ if text.is_empty() => {}
                _ => h.hear(text),
            }
        });
        let weak = Rc::downgrade(self);
        let mic = round("mic", "Talk", move || {
            let Some(h) = weak.upgrade() else { return };
            let listening = matches!(*h.view.borrow(), View::Listening);
            if listening { dictate::enough() } else { h.listen(false) }
        });
        foot.append(&entry);
        foot.append(&mic);
        card.append(&body);
        card.append(&foot);
        holder.append(&card);
        root.append(&holder);
        crate::blur::glass(&window, &root);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(h) = weak.upgrade() { glib::idle_add_local_once(move || h.close()); }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        // Only the card takes clicks; its shadow's room is the windows' under it.
        window.connect_realize(|w| {
            let Some(surface) = w.surface() else { return };
            surface.connect_layout(|surface, w, h| {
                let card = cairo::RectangleInt::new(EDGE, EDGE, (w - 2 * EDGE).max(1), (h - 2 * EDGE).max(1));
                surface.set_input_region(Some(&cairo::Region::create_rectangle(&card)));
            });
        });
        *self.bubble.borrow_mut() = Some(Bubble { window, root, holder, entry, mic, body, live: RefCell::default(), status: RefCell::default() });
        self.place();
    }

    /// Puts the bubble over the bird, or under it in the upper half of the screen.
    fn place(&self) {
        let bubble = self.bubble.borrow();
        let Some(b) = bubble.as_ref() else { return };
        let bird = self.bird.borrow();
        let (at, size) = match bird.as_ref() {
            Some(bird) => (bird.at.get(), bird.size),
            None => {
                // Without the bird it has the place the bird would have.
                let Some(monitor) = crate::screens::for_output(None) else { return };
                let (w, h) = (monitor.geometry().width(), monitor.geometry().height());
                let low = crate::dock::room(&kit::screens::name(&monitor))[2] + 8;
                ((f64::from(w - NEST - SIDE), f64::from(low - NEST + 8)), (w, h))
            }
        };
        let full = WIDTH + 2 * EDGE;
        let x = (at.0 as i32 + NEST / 2 - full / 2).clamp(12 - EDGE, (size.0 - full + EDGE - 12).max(0));
        let low = (at.1 as i32) < size.1 / 2;
        b.window.set_margin(Edge::Left, x);
        b.window.set_anchor(Edge::Bottom, low);
        b.window.set_anchor(Edge::Top, !low);
        if low {
            b.window.set_margin(Edge::Bottom, at.1 as i32 + NEST + GAP - EDGE);
        } else {
            b.window.set_margin(Edge::Top, size.1 - at.1 as i32 + GAP - EDGE);
        }
    }

    fn act(self: &Rc<Self>, f: impl Fn(&Rc<Self>) + 'static) -> impl Fn() + 'static {
        let weak = Rc::downgrade(self);
        // Later, as it can take away the button that was clicked.
        let f = Rc::new(f);
        move || {
            let (weak, f) = (weak.clone(), f.clone());
            glib::idle_add_local_once(move || if let Some(h) = weak.upgrade() { f(&h) });
        }
    }

    /// Back from a project goes to what it's a part of.
    fn owner(&self, job: u64) -> Option<u64> {
        self.tasks.borrow().iter().rev().find(|t| t.parts.iter().any(|p| p.job == Some(job))).map(|t| t.id)
    }

    fn head(self: &Rc<Self>, body: &gtk::Box, title: &str, badge: Option<Tool>, back: bool) {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if back {
            let b = round("arrow_back", "Back", self.act(|h| {
                let task = if let View::Job(id) = *h.view.borrow() { h.owner(id) } else { None };
                h.show(task.map_or(View::Home, View::Task), true);
            }));
            b.add_css_class("small");
            row.append(&b);
        }
        row.append(&line(title, "hp-title"));
        if let Some(tool) = badge {
            let l = line(tool.name(), "hp-badge");
            l.set_valign(gtk::Align::Center);
            row.append(&l);
        }
        let space = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        space.set_hexpand(true);
        row.append(&space);
        let close = round("close", "Close", self.act(|h| h.close()));
        close.add_css_class("small");
        row.append(&close);
        body.append(&row);
    }

    fn project_row(self: &Rc<Self>, name: &str, sub: &str, badge: &str, dot: &str, act: impl Fn() + 'static) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("hp-row");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let mark = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        mark.add_css_class("hp-dot");
        if !dot.is_empty() { mark.add_css_class(dot); }
        mark.set_valign(gtk::Align::Center);
        row.append(&mark);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 1);
        text.set_hexpand(true);
        text.append(&line(name, "hp-name"));
        if !sub.is_empty() { text.append(&line(sub, "hp-meta")); }
        row.append(&text);
        let l = line(badge, "hp-badge");
        l.set_valign(gtk::Align::Center);
        row.append(&l);
        b.set_child(Some(&row));
        b.connect_clicked(move |_| act());
        b
    }

    /// Builds what the bubble shows now.
    fn fill(self: &Rc<Self>) {
        let bubble = self.bubble.borrow();
        let Some(b) = bubble.as_ref() else { return };
        ui::clear(&b.body);
        b.live.take();
        b.status.take();
        let view = self.view.borrow().clone();
        let body = &b.body;
        let mut hint = "What do you want done?".to_string();
        match &view {
            View::Home => {
                let aim = self.aim.borrow().clone();
                if let Some(p) = &aim {
                    self.head(body, &p.name, Some(p.tool), true);
                    if !p.title.is_empty() { body.append(&line(&p.title, "hp-meta")); }
                    hint = format!("Ask or tell {}…", short(&p.name, 24));
                } else {
                    self.head(body, "Your projects", None, false);
                    self.list(body);
                }
            }
            View::Listening => {
                self.head(body, "Listening…", None, false);
                let l = label("Say what you want done or want to know", "hp-words");
                l.add_css_class("faint");
                body.append(&l);
                *b.live.borrow_mut() = Some(l);
            }
            View::Finding => {
                self.head(body, "One moment…", None, false);
            }
            View::Choose { text, asks, list } => {
                self.head(body, "Which project?", None, false);
                body.append(&label(&short(text, 200), "hp-said"));
                let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
                for p in list {
                    let (text, asks, project) = (text.clone(), *asks, p.clone());
                    rows.append(&self.project_row(&p.name, &p.title, p.tool.name(), dot(p), self.act(move |h| {
                        // Picking it is the decision, so nothing waits for a second one.
                        h.start(project.clone(), asks, text.clone());
                    })));
                }
                body.append(&scrolled(&rows));
            }
            View::Ready { text, asks, project } => {
                self.head(body, &project.name, Some(project.tool), false);
                body.append(&scrolled(&label(text, "hp-words")));
                let note = match (*asks, project.open) {
                    (true, _) => "A question. It can read the project but change nothing",
                    (false, true) => "This conversation is open somewhere else, so it goes on in a copy",
                    (false, false) => "Goes on in its latest conversation. Enter sends it",
                };
                body.append(&label(note, "hp-meta"));
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let (p, t, a) = (project.clone(), text.clone(), *asks);
                row.append(&button("Send", "accent", self.act(move |h| h.start(p.clone(), a, t.clone()))));
                let (t, a) = (text.clone(), *asks);
                row.append(&button("Another project", "", self.act(move |h| h.choose(t.clone(), a))));
                body.append(&row);
                hint = "Or say it differently…".into();
            }
            View::Task(id) => {
                let tasks = self.tasks.borrow();
                if let Some(t) = tasks.iter().find(|t| t.id == *id) { self.task(body, t); }
                hint = "Say what's next…".into();
            }
            View::Job(id) => {
                let jobs = self.jobs.borrow();
                if let Some(j) = jobs.iter().find(|j| j.id == *id) {
                    self.job(b, j);
                    hint = format!("Say more to {}…", short(&j.project.name, 24));
                }
            }
            View::Missing => {
                self.head(body, "I need Claude Code or Codex", None, false);
                body.append(&label("I pass what you say on to your projects there, and neither is installed on this computer yet.", "hp-answer"));
                body.append(&button("Set up Claude Code…", "accent", || sign_in(Tool::Claude)));
                body.append(&label("It opens a terminal, installs it and lets you sign in. Codex works too, once its codex command is installed. Then click me again", "hp-meta"));
            }
            View::Trouble(why) => {
                self.head(body, "That didn't work", None, true);
                body.append(&label(why, "hp-meta"));
            }
        }
        b.entry.set_placeholder_text(Some(&hint));
        if let Some(foot) = b.entry.parent() { foot.set_visible(!matches!(view, View::Missing)); }
        let listening = matches!(view, View::Listening);
        if listening { b.mic.add_css_class("on") } else { b.mic.remove_css_class("on") }
        drop(bubble);
        self.shrink();
    }

    /// Lets the window become smaller again with what it shows.
    fn shrink(&self) {
        if let Some(b) = self.bubble.borrow().as_ref() { b.window.set_default_size(-1, -1); }
    }

    fn list(self: &Rc<Self>, body: &gtk::Box) {
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let jobs = self.jobs.borrow();
        for t in self.tasks.borrow().iter().rev().take(2) {
            let id = t.id;
            let needs = jobs.iter().any(|j| !j.permits.is_empty() && t.parts.iter().any(|p| p.job == Some(j.id)));
            let (dot, sub) = match &t.at {
                _ if needs => ("waiting", "Needs your permission".to_string()),
                At::Deciding | At::Working => ("working", "Working on it".into()),
                At::Ready => ("waiting", "Not sent yet".into()),
                At::Done => (if t.seen { "" } else { "done" }, short(&t.reply, 90)),
                At::Stopped => ("", "Stopped".into()),
                At::Trouble(why) => ("waiting", why.clone()),
            };
            rows.append(&self.project_row(&short(&t.said, 60), &sub, "Task", dot, self.act(move |h| h.show(View::Task(id), true))));
        }
        for j in jobs.iter().rev() {
            let id = j.id;
            let (dot, sub) = match &j.stage {
                _ if !j.permits.is_empty() => ("waiting", "Needs your permission".to_string()),
                Stage::Working => ("working", "Working on it".into()),
                Stage::Done => (if j.seen { "" } else { "done" }, short(&crate::ask::plain(&j.text), 90)),
                Stage::SignedOut => ("waiting", "Needs you to sign in".into()),
                Stage::Trouble(why) => ("waiting", why.clone()),
            };
            rows.append(&self.project_row(&j.project.name, &sub, j.project.tool.name(), dot, self.act(move |h| h.show(View::Job(id), true))));
        }
        let projects = self.projects.borrow();
        for p in projects.iter().filter(|p| !jobs.iter().any(|j| j.project.tool == p.tool && j.project.dir == p.dir)).take(8) {
            let project = p.clone();
            let sub = match p.doing {
                Doing::Waiting => "Needs you in its own window".into(),
                Doing::Working => "Working".into(),
                Doing::Nothing if p.title.is_empty() => ago(p.stamp),
                Doing::Nothing => format!("{} · {}", ago(p.stamp), p.title),
            };
            rows.append(&self.project_row(&p.name, &sub, p.tool.name(), dot(p), self.act(move |h| {
                *h.aim.borrow_mut() = Some(project.clone());
                h.show(View::Home, true);
            })));
        }
        if rows.first_child().is_none() {
            body.append(&label("No projects yet. Open a folder with Claude Code or Codex once, in a terminal, and it shows up here", "hp-meta"));
        } else {
            body.append(&scrolled(&rows));
        }
        if !kit::speech::ready() {
            let app = self.app.clone();
            body.append(&button("Set up talking", "", move || crate::config::settings("keyboard/speak-to-type", &app.cfg)));
        }
    }

    /// What the lead is at, with a row for each project it uses.
    fn task(self: &Rc<Self>, body: &gtk::Box, t: &Task) {
        let id = t.id;
        let title = match &t.at {
            At::Deciding if t.parts.is_empty() => "Choosing the projects…",
            At::Deciding => "Deciding what's next…",
            At::Ready => "I'll send this",
            At::Working => "Working on it…",
            At::Done => "Here's what I have",
            At::Stopped => "Stopped",
            At::Trouble(_) => "That didn't work",
        };
        self.head(body, title, None, true);
        body.append(&line(&t.said, "hp-said"));
        if !t.reply.is_empty() {
            let answer = label(&t.reply, "hp-answer");
            answer.set_selectable(true);
            answer.set_can_focus(false);
            body.append(&scrolled(&answer));
        }
        if let At::Trouble(why) = &t.at { body.append(&label(why, "hp-risk")); }
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let jobs = self.jobs.borrow();
        for p in &t.parts {
            let job = p.job.and_then(|id| jobs.iter().find(|j| j.id == id));
            let (dot, sub) = match (&p.came, job) {
                (Some(Ok(text)), _) => ("done", text.clone()),
                (Some(Err(why)), _) => ("waiting", why.clone()),
                (None, Some(j)) if !j.permits.is_empty() => ("waiting", "Needs your permission".into()),
                (None, Some(j)) => ("working", if j.doing.is_empty() { p.text.clone() } else { j.doing.clone() }),
                (None, None) => ("", p.text.clone()),
            };
            if matches!(t.at, At::Ready) && p.job.is_none() {
                // All of what will be said, as this is the moment to stop it.
                let part = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                top.append(&line(&p.project.name, "hp-title"));
                top.append(&line(p.project.tool.name(), "hp-badge"));
                part.append(&top);
                part.append(&label(&p.text, "hp-detail"));
                part.append(&label(match (p.asks, p.project.open) {
                    (true, _) => "Only reads",
                    (false, true) => "May change things, in a copy of its open conversation",
                    (false, false) => "May change things, and asks you where it needs permission",
                }, "hp-meta"));
                part.set_margin_bottom(6);
                rows.append(&part);
                continue;
            }
            let to = p.job;
            rows.append(&self.project_row(&p.project.name, &short(&crate::ask::plain(&sub), 120), p.project.tool.name(), dot, self.act(move |h| {
                if let Some(job) = to.filter(|id| h.jobs.borrow().iter().any(|j| j.id == *id)) { h.show(View::Job(job), true); }
            })));
        }
        if rows.first_child().is_some() { body.append(&scrolled(&rows)); }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        match t.at {
            At::Ready => {
                let auto = kit::helper::auto(&crate::config::table());
                row.append(&button(if auto { "Send now" } else { "Send" }, "accent", self.act(move |h| h.send(id))));
                row.append(&button("Stop", "", self.act(move |h| h.halt(id))));
                if auto {
                    let l = line("Goes by itself in a moment", "hp-meta");
                    l.set_valign(gtk::Align::Center);
                    row.append(&l);
                }
            }
            At::Deciding | At::Working => row.append(&button("Stop", "", self.act(move |h| h.halt(id)))),
            _ => return,
        }
        body.append(&row);
    }

    fn job(self: &Rc<Self>, b: &Bubble, j: &Job) {
        let body = &b.body;
        let id = j.id;
        self.head(body, &j.project.name, Some(j.project.tool), true);
        body.append(&line(&j.said, "hp-said"));
        if let Some((permit, _)) = j.permits.first() {
            body.append(&line(&permit.title, "hp-title"));
            let detail = label(&permit.detail, "hp-detail");
            let code = scrolled(&detail);
            code.add_css_class("hp-code");
            body.append(&code);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&button("Allow once", "accent", self.act(move |h| h.permit(id, true))));
            row.append(&button("Don't allow", "", self.act(move |h| h.permit(id, false))));
            body.append(&row);
            return;
        }
        let text = crate::ask::plain(&j.text);
        let answer = label(&text, "hp-answer");
        answer.set_selectable(true);
        answer.set_can_focus(false);
        answer.set_visible(!text.is_empty());
        let scroll = scrolled(&answer);
        answer.bind_property("visible", &scroll, "visible").sync_create().build();
        body.append(&scroll);
        *b.live.borrow_mut() = Some(answer);
        match &j.stage {
            Stage::Working => {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let status = line(if j.doing.is_empty() { "Thinking…" } else { &j.doing }, "hp-meta");
                status.set_hexpand(true);
                row.append(&status);
                row.append(&button("Stop", "", self.act(move |h| h.stop(id))));
                body.append(&row);
                *b.status.borrow_mut() = Some(status);
            }
            Stage::Done => {}
            Stage::SignedOut => {
                let tool = j.project.tool;
                body.append(&label(&format!("{} needs you to sign in.", tool.name()), "hp-answer"));
                body.append(&button("Sign in…", "accent", move || sign_in(tool)));
            }
            Stage::Trouble(why) => body.append(&label(why, "hp-risk")),
        }
    }

    // --- Listening and sending ---

    fn listen(self: &Rc<Self>, held: bool) {
        if crate::lock::active() || crate::lock::confirmed() {
            return;
        }
        if !find::any_tool() {
            return self.show(View::Missing, true);
        }
        if !kit::speech::ready() {
            // Typing works without; the list has a button for the rest.
            self.show(View::Home, true);
            self.refresh();
            return;
        }
        let take = self.take.get() + 1;
        self.take.set(take);
        // What is on screen is what "it" means, so that stays known.
        let on = match &*self.view.borrow() {
            View::Job(id) if self.is_open() => self.jobs.borrow().iter().find(|j| j.id == *id).map(|j| j.project.clone()),
            _ => None,
        };
        if on.is_some() { *self.aim.borrow_mut() = on; }
        self.began.set(Instant::now());
        self.voice.set(None);
        self.held.set(held);
        self.show(View::Listening, false);
        // Meanwhile, so the answer to "which one" is there when the talking ends.
        self.refresh();
        let weak = Rc::downgrade(self);
        let heard = dictate::listen(&self.app, move |heard| {
            let Some(h) = weak.upgrade().filter(|h| h.take.get() == take) else { return };
            match heard {
                Heard::Level(level) => h.level(level),
                Heard::Words(words) if !words.is_empty() => h.words(&words),
                Heard::Words(_) => {}
                Heard::Text(text) if text.trim().is_empty() => h.show(View::Trouble("I didn't hear anything. Try again, or type it".into()), false),
                Heard::Text(text) => {
                    h.words(&text);
                    h.hear(text);
                }
                Heard::Trouble(why) => h.show(View::Trouble(why), false),
            }
        });
        if let Err(why) = heard { self.show(View::Trouble(why), false); }
    }

    fn level(self: &Rc<Self>, level: f64) {
        self.go(|m| &mut m.level, dictate::loud(level), 110);
        if level > dictate::VOICE {
            self.voice.set(Some(Instant::now()));
        }
        if self.held.get() {
            return;
        }
        match self.voice.get() {
            Some(at) if at.elapsed() > PAUSE => dictate::enough(),
            None if self.began.get().elapsed() > SILENCE => dictate::enough(),
            _ => {}
        }
    }

    fn words(&self, words: &str) {
        if let Some(b) = self.bubble.borrow().as_ref() && let Some(l) = b.live.borrow().as_ref() {
            l.remove_css_class("faint");
            l.set_text(words);
        }
    }

    /// Finds out where `text` belongs, and sends it or shows it first.
    fn hear(self: &Rc<Self>, text: String) {
        let on = match &*self.view.borrow() {
            View::Job(id) => self.jobs.borrow().iter().find(|j| j.id == *id).map(|j| j.project.clone()),
            _ => None,
        };
        // The project on screen is meant unless another is named.
        let picked = self.aim.borrow_mut().take().or(on);
        self.hold(None);
        if !find::any_tool() {
            return self.show(View::Missing, true);
        }
        *self.view.borrow_mut() = View::Finding;
        let (h, ours, take) = (self.clone(), self.ours(), self.take.get());
        glib::spawn_future_local(async move {
            let list = gio::spawn_blocking(move || find::all(&ours)).await.unwrap_or_default();
            if h.take.get() != take || !h.is_open() {
                return;
            }
            *h.projects.borrow_mut() = list.clone();
            if list.is_empty() {
                return h.show(View::Trouble("There are no projects on this computer yet. Open a folder with Claude Code or Codex once, in a terminal".into()), false);
            }
            let same = |p: &Project| list.iter().find(|q| q.tool == p.tool && q.dir == p.dir).cloned();
            let (named, picked) = (find::plainly(&text, &list).map(|i| list[i].clone()), picked.as_ref().and_then(same));
            match named.or(if find::meant(&text, &list) == Meant::None { picked } else { None }) {
                Some(project) => {
                    let asks = find::asks(&text);
                    h.take_on(text, list, vec![Part { project, asks, text: String::new(), job: None, came: None }]);
                }
                None => h.take_on(text, list, Vec::new()),
            }
        });
    }

    /// Takes care of `text`: with `parts` decided already, or else has the lead decide.
    fn take_on(self: &Rc<Self>, text: String, projects: Vec<Project>, mut parts: Vec<Part>) {
        let id = self.next.get();
        self.next.set(id + 1);
        for p in &mut parts { p.text.clone_from(&text); }
        let auto = kit::helper::auto(&crate::config::table());
        if let [p] = parts.as_slice() && p.asks && auto {
            return self.start(p.project.clone(), true, text);
        }
        let decided = !parts.is_empty();
        {
            let mut tasks = self.tasks.borrow_mut();
            tasks.push(Task { id, said: text, projects, parts, again: false, rounds: 0, reply: String::new(), at: if decided { At::Ready } else { At::Deciding }, seen: true, run: None });
            while tasks.len() > KEPT && let Some(at) = tasks.iter().position(|t| !matches!(t.at, At::Deciding | At::Working)) {
                tasks.remove(at);
            }
        }
        self.show(View::Task(id), true);
        self.flutter();
        if decided { self.soon(id) } else { self.decide(id) }
    }

    /// Has the lead say what comes next.
    fn decide(self: &Rc<Self>, id: u64) {
        let (brief, n) = {
            let mut tasks = self.tasks.borrow_mut();
            let Some(t) = tasks.iter_mut().find(|t| t.id == id) else { return };
            t.at = At::Deciding;
            t.rounds += 1;
            let mut before = self.before.borrow_mut();
            before.retain(|(_, _, at)| at.elapsed() < RECENT);
            let before: Vec<_> = before.iter().map(|(said, reply, _)| (said.clone(), reply.clone())).collect();
            let back: Vec<_> = t.parts.iter().filter_map(|p| Some(lead::Back { project: p.project.name.clone(), asks: p.asks, text: p.text.clone(), came: p.came.clone()? })).collect();
            (lead::brief(&t.said, &t.projects, &before, &back, t.rounds > lead::ROUNDS), t.projects.len())
        };
        self.news(id, false);
        let weak = Rc::downgrade(self);
        let run = glib::spawn_future_local(async move {
            let plan = lead::decide(brief, n).await;
            if let Some(h) = weak.upgrade() { h.planned(id, plan); }
        });
        if let Some(t) = self.tasks.borrow_mut().iter_mut().find(|t| t.id == id) { t.run = Some(run); }
    }

    fn planned(self: &Rc<Self>, id: u64, plan: Result<lead::Plan, String>) {
        let mut ready = false;
        {
            let mut tasks = self.tasks.borrow_mut();
            let Some(t) = tasks.iter_mut().find(|t| t.id == id && matches!(t.at, At::Deciding)) else { return };
            match plan {
                Ok(plan) if !plan.steps.is_empty() && t.rounds <= lead::ROUNDS => {
                    t.again = plan.again;
                    for s in plan.steps {
                        t.parts.push(Part { project: t.projects[s.project].clone(), asks: s.asks, text: s.text, job: None, came: None });
                    }
                    t.at = At::Ready;
                    ready = true;
                }
                Ok(plan) => {
                    t.reply = plan.reply;
                    t.at = At::Done;
                }
                // What the projects said is worth showing even if nobody can put it together.
                Err(_) if t.parts.iter().any(|p| matches!(p.came, Some(Ok(_)))) => {
                    t.reply = t.parts.iter().filter_map(|p| Some(format!("{}: {}", p.project.name, p.came.as_ref()?.as_ref().ok()?))).collect::<Vec<_>>().join("\n\n");
                    t.at = At::Done;
                }
                Err(why) if t.parts.is_empty() => {
                    eprintln!("alkyon: helper: {why}");
                    let (text, list) = (t.said.clone(), t.projects.clone());
                    tasks.retain(|t| t.id != id);
                    drop(tasks);
                    let on = self.is_open() && matches!(*self.view.borrow(), View::Task(now) if now == id);
                    return if on { self.alone(text, &list) } else { self.pose() };
                }
                Err(why) => t.at = At::Trouble(why),
            }
            if matches!(t.at, At::Done) { self.before_now(&t.said, &t.reply); }
        }
        if ready { self.soon(id) } else { self.news(id, true) }
    }

    /// Without a lead: the project the words name, else the user picks one.
    fn alone(self: &Rc<Self>, text: String, list: &[Project]) {
        let asks = find::asks(&text);
        let recent = self.last.borrow().as_ref().filter(|(_, at)| at.elapsed() < RECENT).map(|(p, _)| p.clone());
        let recent = recent.and_then(|r| list.iter().find(|p| p.tool == r.tool && p.dir == r.dir)).cloned();
        let project = match find::meant(&text, list) {
            Meant::One(at) => list[at].clone(),
            Meant::Some(few) => return self.show(View::Choose { text, asks, list: few.into_iter().map(|i| list[i].clone()).collect() }, true),
            Meant::None => match recent {
                Some(p) => p,
                None => return self.choose(text, asks),
            },
        };
        self.show(View::Ready { text, asks, project }, true);
    }

    fn before_now(&self, said: &str, reply: &str) {
        let mut before = self.before.borrow_mut();
        before.push((said.into(), reply.into(), Instant::now()));
        if before.len() > BEFORE { before.remove(0); }
    }

    /// Sends what is ready: questions at once, anything else after a moment to stop it.
    fn soon(self: &Rc<Self>, id: u64) {
        let auto = kit::helper::auto(&crate::config::table());
        let only_reads = self.tasks.borrow().iter().find(|t| t.id == id).is_some_and(|t| t.parts.iter().filter(|p| p.job.is_none()).all(|p| p.asks));
        if auto && only_reads {
            return self.send(id);
        }
        // Out of sight it can't be stopped, so then it waits for the user.
        self.news(id, true);
        if !auto || !self.sees(id) {
            return;
        }
        let round = self.tasks.borrow().iter().find(|t| t.id == id).map(|t| t.parts.len());
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(MOMENT, move || {
            let Some(h) = weak.upgrade() else { return };
            let still = h.tasks.borrow().iter().find(|t| t.id == id && matches!(t.at, At::Ready)).map(|t| t.parts.len()) == round;
            if still && h.sees(id) { h.send(id); }
        });
    }

    fn sees(&self, id: u64) -> bool {
        self.is_open() && matches!(*self.view.borrow(), View::Task(now) if now == id)
    }

    /// What is ready but out of sight doesn't go off any more.
    fn hold(&self, seen: Option<u64>) {
        for t in self.tasks.borrow_mut().iter_mut().filter(|t| matches!(t.at, At::Ready) && Some(t.id) != seen) {
            t.at = At::Stopped;
            for p in t.parts.iter_mut().filter(|p| p.job.is_none()) { p.came = Some(Err("Not sent".into())); }
        }
    }

    fn send(self: &Rc<Self>, id: u64) {
        let parts: Vec<_> = {
            let mut tasks = self.tasks.borrow_mut();
            let Some(t) = tasks.iter_mut().find(|t| t.id == id && matches!(t.at, At::Ready | At::Deciding)) else { return };
            t.at = At::Working;
            t.parts.iter().enumerate().filter(|(_, p)| p.job.is_none()).map(|(i, p)| (i, p.project.clone(), p.asks, p.text.clone())).collect()
        };
        for (i, project, asks, text) in parts {
            let job = self.begin(project, asks, text);
            if let Some(t) = self.tasks.borrow_mut().iter_mut().find(|t| t.id == id) { t.parts[i].job = Some(job); }
        }
        self.gather(id);
        self.news(id, false);
        self.flutter();
    }

    /// Stops it and everything it has started.
    fn halt(self: &Rc<Self>, id: u64) {
        let jobs: Vec<u64> = {
            let mut tasks = self.tasks.borrow_mut();
            let Some(t) = tasks.iter_mut().find(|t| t.id == id) else { return };
            t.at = At::Stopped;
            if let Some(run) = t.run.take() { run.abort(); }
            let open: Vec<_> = t.parts.iter_mut().filter(|p| p.came.is_none()).collect();
            open.into_iter().filter_map(|p| {
                p.came = Some(Err(if p.job.is_some() { "Stopped. What it had done so far stays" } else { "Not sent" }.into()));
                p.job
            }).collect()
        };
        for job in jobs { self.end(job); }
        self.news(id, false);
    }

    /// Looks at what has come back, and goes on when all of it has.
    fn gather(self: &Rc<Self>, id: u64) {
        let again = {
            let jobs = self.jobs.borrow();
            let mut tasks = self.tasks.borrow_mut();
            let Some(t) = tasks.iter_mut().find(|t| t.id == id && matches!(t.at, At::Working)) else { return };
            for p in t.parts.iter_mut().filter(|p| p.came.is_none()) {
                let Some(j) = jobs.iter().find(|j| Some(j.id) == p.job) else { continue };
                p.came = match &j.stage {
                    Stage::Working => None,
                    Stage::Done => Some(Ok(crate::ask::plain(&j.text))),
                    Stage::SignedOut => Some(Err(format!("{} needs you to sign in", j.project.tool.name()))),
                    Stage::Trouble(why) => Some(Err(why.clone())),
                };
            }
            if t.parts.iter().any(|p| p.came.is_none()) {
                return;
            }
            if !t.again && let [p] = t.parts.as_slice() {
                // One project's answer needs nobody to put it together.
                match p.came.clone() {
                    Some(Ok(text)) => {
                        self.before_now(&t.said, &text);
                        (t.reply, t.at) = (text, At::Done);
                    }
                    Some(Err(why)) => t.at = At::Trouble(why),
                    None => {}
                }
                false
            } else {
                true
            }
        };
        if again { self.decide(id) } else { self.news(id, true) }
    }

    /// Shows a change in a task; `tell`: the user should know, so it comes up by itself.
    fn news(self: &Rc<Self>, id: u64, tell: bool) {
        let on = self.sees(id);
        if tell {
            if let Some(t) = self.tasks.borrow_mut().iter_mut().find(|t| t.id == id) { t.seen = on; }
            self.hop();
            if !self.is_open() && !self.quiet() {
                return self.show(View::Task(id), false);
            }
        }
        if on || (self.is_open() && matches!(*self.view.borrow(), View::Home) && self.aim.borrow().is_none()) { self.fill(); }
        self.pose();
    }

    fn quiet(&self) -> bool {
        self.app.dnd.get() || !self.app.edges_live(&crate::screens::for_output(None).map(|m| kit::screens::name(&m)).unwrap_or_default())
    }

    fn choose(self: &Rc<Self>, text: String, asks: bool) {
        let list = self.projects.borrow().iter().take(12).cloned().collect();
        self.show(View::Choose { text, asks, list }, true);
    }

    /// Sends `text` to `project` and shows how it goes.
    fn start(self: &Rc<Self>, project: Project, asks: bool, text: String) {
        let id = self.begin(project, asks, text);
        self.show(View::Job(id), false);
        self.flutter();
    }

    fn begin(self: &Rc<Self>, mut project: Project, asks: bool, text: String) -> u64 {
        *self.last.borrow_mut() = Some((project.clone(), Instant::now()));
        // More in a conversation that is still here, if it may do what is wanted now.
        let going = self.jobs.borrow_mut().iter_mut().find(|j| j.project.tool == project.tool && j.project.dir == project.dir && j.asks == asks && !matches!(j.stage, Stage::Working) && j.link.as_ref().is_some_and(|l| l.alive())).and_then(|j| {
            j.link.as_ref()?.say(&text).ok()?;
            j.said = text.clone();
            (j.text, j.doing, j.stage, j.fresh) = (String::new(), String::new(), Stage::Working, false);
            Some(j.id)
        });
        if let Some(id) = going {
            return id;
        }
        // Two requests at once can't both write into one conversation.
        project.open |= self.jobs.borrow().iter().any(|j| j.project.tool == project.tool && j.project.dir == project.dir && !j.asks && matches!(j.stage, Stage::Working));
        let id = self.next.get();
        self.next.set(id + 1);
        let weak = Rc::downgrade(self);
        let link = Link::open(&project, asks, &text, move |event| {
            if let Some(h) = weak.upgrade() { h.event(id, event); }
        });
        let (link, stage) = match link {
            Ok(link) => (Some(link), Stage::Working),
            Err(why) => (None, Stage::Trouble(why)),
        };
        {
            let mut jobs = self.jobs.borrow_mut();
            jobs.push(Job { id, project, asks, said: text, text: String::new(), fresh: false, doing: String::new(), stage, permits: Vec::new(), link, seen: true });
            // The oldest that is over makes room.
            while jobs.len() > KEPT && let Some(at) = jobs.iter().position(|j| !matches!(j.stage, Stage::Working)) {
                jobs.remove(at);
            }
        }
        id
    }

    fn event(self: &Rc<Self>, id: u64, event: Event) {
        let on = self.is_open() && matches!(*self.view.borrow(), View::Job(now) if now == id);
        let owner = self.owner(id);
        // What only adds words changes the label; the rest builds the bubble anew.
        let mut anew = true;
        let mut tell = false;
        {
            let mut jobs = self.jobs.borrow_mut();
            let Some(j) = jobs.iter_mut().find(|j| j.id == id) else { return };
            match event {
                // Its process going away after the end isn't news.
                Event::Trouble(_) if !matches!(j.stage, Stage::Working) => return,
                Event::Fresh => {
                    j.fresh = true;
                    return;
                }
                Event::Text(text) => {
                    if std::mem::take(&mut j.fresh) { j.text.clear(); }
                    j.text.push_str(&text);
                    anew = false;
                }
                Event::Doing(what) => {
                    j.doing = what;
                    anew = false;
                }
                Event::Permit(permit) => {
                    j.permits.push((permit, Instant::now()));
                    tell = true;
                }
                Event::Settled(which) => {
                    let before = j.permits.len();
                    j.permits.retain(|(p, _)| !p.is(&which));
                    anew = before != j.permits.len();
                }
                Event::Done(text) => {
                    if let Some(text) = text { j.text = text; }
                    if owner.is_none() { self.before_now(&j.said, &crate::ask::plain(&j.text)); }
                    j.stage = Stage::Done;
                    tell = true;
                }
                Event::SignedOut => {
                    j.stage = Stage::SignedOut;
                    j.link = None;
                    tell = true;
                }
                Event::Trouble(why) => {
                    j.stage = Stage::Trouble(why);
                    j.link = None;
                    j.permits.clear();
                    tell = true;
                }
            }
            // What is part of more is told when all of it is there; a permission can't wait for that.
            if tell { j.seen = on || (owner.is_some() && j.permits.is_empty()); }
            if on && !anew && let Some(b) = self.bubble.borrow().as_ref() {
                if let Some(l) = b.live.borrow().as_ref() {
                    l.set_text(&crate::ask::plain(&j.text));
                    l.set_visible(!j.text.is_empty());
                }
                if let Some(s) = b.status.borrow().as_ref() && !j.doing.is_empty() { s.set_text(&j.doing); }
            }
        }
        if let Some(task) = owner {
            let needs = self.jobs.borrow().iter().any(|j| j.id == id && !j.permits.is_empty());
            if needs && tell && self.sees(task) {
                self.hop();
                return self.show(View::Job(id), false);
            }
            if !needs {
                self.gather(task);
                if self.sees(task) { self.fill(); } else if on && anew { self.fill(); }
                return self.pose();
            }
        }
        if tell {
            self.hop();
            let quiet = self.quiet();
            // It comes up by itself, without the keyboard, unless something else is going on there.
            if !self.is_open() && !quiet {
                return self.show(View::Job(id), false);
            }
        }
        if on && anew { self.fill(); } else if anew && self.is_open() && matches!(*self.view.borrow(), View::Home) && self.aim.borrow().is_none() { self.fill(); }
        self.pose();
    }

    fn permit(self: &Rc<Self>, id: u64, yes: bool) {
        {
            let mut jobs = self.jobs.borrow_mut();
            let Some(j) = jobs.iter_mut().find(|j| j.id == id) else { return };
            let Some((permit, since)) = j.permits.first() else { return };
            if yes && since.elapsed() < LOOK_FIRST {
                return;
            }
            if let Some(Err(why)) = j.link.as_ref().map(|l| l.answer(permit, yes)) {
                j.stage = Stage::Trouble(why);
            }
            j.permits.remove(0);
            // The next one is as new to the eye as the first was.
            if let Some((_, since)) = j.permits.first_mut() { *since = Instant::now(); }
        }
        let more = self.jobs.borrow().iter().any(|j| j.id == id && !j.permits.is_empty());
        if !more && let Some(task) = self.owner(id) {
            // The next project that waits for a yes or no, or back to the whole.
            let parts: Vec<u64> = self.tasks.borrow().iter().filter(|t| t.id == task).flat_map(|t| t.parts.iter().filter_map(|p| p.job)).collect();
            let next = self.jobs.borrow_mut().iter_mut().find(|j| parts.contains(&j.id) && !j.permits.is_empty()).map(|j| {
                if let Some((_, since)) = j.permits.first_mut() { *since = Instant::now(); }
                j.id
            });
            self.show(next.map_or(View::Task(task), View::Job), false);
            return self.gather(task);
        }
        self.fill();
        self.pose();
    }

    fn stop(self: &Rc<Self>, id: u64) {
        self.end(id);
        if let Some(task) = self.owner(id) { self.gather(task); }
        self.fill();
        self.pose();
    }

    fn end(&self, id: u64) {
        if let Some(j) = self.jobs.borrow_mut().iter_mut().find(|j| j.id == id) {
            j.link = None;
            j.permits.clear();
            j.stage = Stage::Trouble("Stopped. What it had done so far stays".into());
        }
    }
}

fn dot(p: &Project) -> &'static str {
    match p.doing {
        Doing::Waiting => "waiting",
        Doing::Working => "working",
        Doing::Nothing => "",
    }
}

fn sign_in(tool: Tool) {
    let argv = match tool {
        Tool::Claude => kit::ask::setup(&kit::ask::Who::Claude(String::new())),
        Tool::Codex => kit::terminal::with_command(&["codex", "login"]),
    };
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    if let Err(e) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
        eprintln!("alkyon: helper: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_to_one_line() {
        assert_eq!(short("one\n two", 20), "one two");
        assert_eq!(short("ένα δύο τρία", 8), "ένα δύο…");
    }
}
