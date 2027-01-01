//! On Hyprland the Workspaces panel is the whole screen: each workspace a small copy of it, with its
//! windows where they are. Click one to go there, drag one to move it.

use crate::app::App;
use crate::compositor;
use crate::draw::{self, Face};
use crate::paint::Paint;
use crate::panel_corner::Rect;
use crate::spaces::{self, Target};
use crate::winshot;
use gtk::{cairo, gdk, gio, glib, graphene, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::corners::{Corner, Panel};
use kit::motion::{self, Tween};
use kit::palette::Rgb;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

const MOST: usize = 9;
const GAP_X: f64 = 44.0;
const GAP_Y: f64 = 28.0;
/// The room under a card for its number and title.
const CAPTION: f64 = 40.0;
/// The room kept around the grid, both sides together; the top one clears the bar.
const AROUND_X: f64 = 80.0;
const AROUND_Y: f64 = 104.0;
const CHIP_H: f64 = 34.0;
const CHIP_ICON: f64 = 20.0;
const CHIP_ROOM: f64 = CHIP_H + 24.0;
const ICON: f64 = 40.0;
const CLOSE: f64 = 22.0;
const TITLE_W: f64 = 260.0;
const TITLE_PX: f64 = 17.0;
const TITLE_MAX: i32 = 60;

fn white(a: f64) -> Rgb {
    Rgb { r: 1.0, g: 1.0, b: 1.0, a }
}

fn black(a: f64) -> Rgb {
    Rgb { r: 0.0, g: 0.0, b: 0.0, a }
}

/// `n` cards of the screen's `shape` (width over height) and their captions, as large as fit in
/// `area`, in one column for one, two for up to four, else three; also the number of columns.
fn grid(n: usize, area: Rect, shape: f64) -> (Vec<Rect>, usize) {
    let cols = match n {
        0 | 1 => 1,
        2..=4 => 2,
        _ => 3,
    };
    let rows = n.div_ceil(cols);
    let across = (area.w - AROUND_X - (cols - 1) as f64 * GAP_X) / cols as f64;
    let down = (area.h - AROUND_Y - rows as f64 * CAPTION - rows.saturating_sub(1) as f64 * GAP_Y) / rows.max(1) as f64 * shape;
    let w = across.min(down).min(area.w * 0.6).max(1.0).floor();
    let h = (w / shape).round();
    let x = area.x + (area.w - cols as f64 * w - (cols - 1) as f64 * GAP_X) / 2.0;
    let y = area.y + (area.h - rows as f64 * (h + CAPTION) - rows.saturating_sub(1) as f64 * GAP_Y) / 2.0;
    let cards = (0..n).map(|i| Rect { x: (x + (i % cols) as f64 * (w + GAP_X)).round(), y: (y + (i / cols) as f64 * (h + CAPTION + GAP_Y)).round(), w, h }).collect();
    (cards, cols)
}

/// Where a window at `win` on the screen `screen` is in that screen's `card`, kept inside it.
fn place(win: Rect, screen: Rect, card: Rect) -> Rect {
    let k = card.w / screen.w.max(1.0);
    let w = (win.w * k).clamp(CLOSE.min(card.w), card.w);
    let h = (win.h * k).clamp(CLOSE.min(card.h), card.h);
    let x = (card.x + (win.x - screen.x) * k).clamp(card.x, card.x + card.w - w);
    let y = (card.y + (win.y - screen.y) * k).clamp(card.y, card.y + card.h - h);
    Rect { x: x.round(), y: y.round(), w: w.round(), h: h.round() }
}

fn close_button(win: Rect) -> Rect {
    Rect { x: win.x + win.w - CLOSE - 4.0, y: win.y + 4.0, w: CLOSE, h: CLOSE }
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Card(usize),
    Window(usize, usize),
    Close(usize, usize),
    Title(usize),
    Chip(usize),
}

/// The spot at a point. Each card's windows are in the order they're drawn, so the last is on
/// top; `hot` is the window showing its close button.
fn hit(cards: &[(Rect, Vec<Rect>)], titles: &[Rect], chips: &[Rect], hot: Option<(usize, usize)>, x: f64, y: f64) -> Option<Spot> {
    if let Some((i, j)) = hot
        && cards.get(i).and_then(|c| c.1.get(j)).is_some_and(|&w| close_button(w).contains(x, y))
    {
        return Some(Spot::Close(i, j));
    }
    for (i, (card, windows)) in cards.iter().enumerate() {
        if card.contains(x, y) {
            return Some(windows.iter().rposition(|w| w.contains(x, y)).map_or(Spot::Card(i), |j| Spot::Window(i, j)));
        }
    }
    titles.iter().position(|r| r.contains(x, y)).map(Spot::Title).or_else(|| chips.iter().position(|r| r.contains(x, y)).map(Spot::Chip))
}

/// The card an arrow key goes to from `at`.
fn arrow(at: usize, n: usize, cols: usize, dx: i64, dy: i64) -> usize {
    let to = at as i64 + dx + dy * cols as i64;
    if to >= 0 && (to as usize) < n {
        to as usize
    } else if dy > 0 && at / cols < n.saturating_sub(1) / cols {
        n - 1
    } else {
        at
    }
}

fn titles_path() -> std::path::PathBuf {
    kit::theme::state_dir().join("workspace-titles.json")
}

/// The titles given to workspaces, by number.
fn read_titles() -> BTreeMap<u64, String> {
    std::fs::read_to_string(titles_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn set_title(titles: &mut BTreeMap<u64, String>, idx: u64, text: &str) -> bool {
    let text = text.trim();
    if titles.get(&idx).map_or("", String::as_str) == text {
        return false;
    }
    if text.is_empty() {
        titles.remove(&idx);
    } else {
        titles.insert(idx, text.into());
    }
    true
}

struct Shot {
    id: u64,
    app_id: String,
    title: String,
    /// On the screen, in the compositor's coordinates.
    rect: Rect,
    icon: Option<gdk::Paintable>,
    picture: Option<gdk::Texture>,
}

struct Card {
    target: Target,
    idx: u64,
    active: bool,
    windows: Vec<Shot>,
}

struct Chip {
    name: String,
    label: String,
    icons: Vec<Option<gdk::Paintable>>,
}

struct Drag {
    window: u64,
    from: (f64, f64),
    at: (f64, f64),
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    paint: Paint,
    field: gtk::Text,
    output: String,
    screen: Rect,
    backdrop: Option<(gdk::Texture, graphene::Rect)>,
    cards: Vec<Card>,
    chips: Vec<Chip>,
    titles: BTreeMap<u64, String>,
    /// The number of the workspace with the ring.
    selected: u64,
    /// The number of the workspace whose title is being typed.
    editing: Option<u64>,
    hot: Option<Spot>,
    press: Option<Spot>,
    drag: Option<Drag>,
    open: bool,
    fade: Tween,
    ticking: bool,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static ONE: RefCell<Option<Shared>> = const { RefCell::new(None) };
    /// Counts the openings, so a late reload leaves a newer one alone.
    static TURN: Cell<u64> = const { Cell::new(0) };
}

fn opened() -> Option<Shared> {
    ONE.with(|one| one.borrow().as_ref().filter(|st| st.try_borrow().is_ok_and(|s| s.open)).cloned())
}

/// Super+Tab: opens it; each press while it is open selects the next workspace in use.
pub fn cycle(app: &Rc<App>) {
    let Some(st) = opened() else {
        show(app, compositor::focused_output());
        return;
    };
    commit_title(&st);
    let mut s = st.borrow_mut();
    let used: Vec<(u64, u64)> = s.cards.iter().filter(|c| c.active || !c.windows.is_empty()).map(|c| (c.idx, c.idx)).collect();
    if let Some((idx, _)) = spaces::next_used(&used, Some(s.selected)) {
        s.selected = idx;
        s.paint.queue_draw();
    }
}

/// The corner it's assigned to: opens it, and closes it again.
pub fn show_on(app: &Rc<App>, output: Option<String>) {
    match opened() {
        Some(st) => close(&st),
        None => show(app, output),
    }
}

pub fn changed() {
    if let Some(st) = opened() {
        load(&st, true);
    }
}

/// The corners were assigned anew.
pub fn reposition() {
    if let Some(st) = opened() {
        keep_corner(&st);
    }
}

fn show(app: &Rc<App>, output: Option<String>) {
    let Some(monitor) = crate::screens::for_output(output.as_deref()) else { return };
    let output = monitor.connector().map(|c| c.to_string()).unwrap_or_default();
    if let Some(old) = ONE.with(|one| one.borrow_mut().take()) {
        let window = old.borrow().window.clone();
        window.destroy();
    }
    TURN.set(TURN.get() + 1);
    let geo = monitor.geometry();
    let screen = Rect { x: geo.x().into(), y: geo.y().into(), w: geo.width().into(), h: geo.height().into() };
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("digit-overview"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(e, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_monitor(Some(&monitor));
    window.add_css_class("digit");
    let paint = Paint::new(1, 1);
    paint.set_hexpand(true);
    paint.set_vexpand(true);
    let field = field(&app.cfg.font);
    let layers = gtk::Overlay::new();
    layers.set_child(Some(&paint));
    layers.add_overlay(&field);
    window.set_child(Some(&layers));
    let backdrop = app.wallpapers.sharp(&output, screen.w, screen.h);
    let mut fade = Tween::still(0.0);
    if motion::reduced() {
        fade.set(1.0);
    } else {
        fade.go(1.0, glib::monotonic_time(), 220, motion::STANDARD);
    }
    let st = Rc::new(RefCell::new(State {
        app: app.clone(),
        window: window.clone(),
        paint: paint.clone(),
        field,
        output,
        screen,
        backdrop,
        cards: Vec::new(),
        chips: Vec::new(),
        titles: read_titles(),
        selected: 0,
        editing: None,
        hot: None,
        press: None,
        drag: None,
        open: true,
        fade,
        ticking: false,
    }));
    wire(&st);
    ONE.with(|one| *one.borrow_mut() = Some(st.clone()));
    let weak = Rc::downgrade(&st);
    window.connect_map(move |_| {
        if let Some(st) = weak.upgrade() {
            keep_corner(&st);
        }
    });
    load(&st, false);
    {
        let mut s = st.borrow_mut();
        s.selected = s.cards.iter().find(|c| c.active).or(s.cards.first()).map_or(0, |c| c.idx);
    }
    window.present();
    kick(&st);
}

/// The text field laid over a title while it's typed.
fn field(font: &str) -> gtk::Text {
    let field = gtk::Text::new();
    field.add_css_class("overview-title");
    field.set_halign(gtk::Align::Start);
    field.set_valign(gtk::Align::Start);
    field.set_max_length(TITLE_MAX);
    field.set_visible(false);
    let css = gtk::CssProvider::new();
    let family = font.replace(['"', '\\'], "");
    css.load_from_string(&format!(
        "text.overview-title {{ background: rgba(255,255,255,0.14); border-radius: 8px; padding: 0 8px; outline: none; color: white; caret-color: white; font-family: \"{family}\"; font-size: {TITLE_PX}px; font-weight: 500; }} text.overview-title selection {{ background: rgba(255,255,255,0.35); color: white; }}"
    ));
    #[allow(deprecated)]
    field.style_context().add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    field
}

/// A corner that opens this stays reachable beneath, so going back to it closes again.
fn keep_corner(st: &Shared) {
    let s = st.borrow();
    let Some(surface) = s.window.surface() else { return };
    let (w, h) = (s.screen.w as i32, s.screen.h as i32);
    let region = cairo::Region::create_rectangle(&cairo::RectangleInt::new(0, 0, w, h));
    for (corner, panel) in Corner::ALL.into_iter().zip(s.app.prefs.borrow().corners_on(&s.output)) {
        if panel == Panel::Workspaces {
            let x = if corner.is_left() { 0 } else { w - 2 };
            let y = if corner.is_top() { 0 } else { h - 2 };
            let _ = region.subtract_rectangle(&cairo::RectangleInt::new(x, y, 2, 2));
        }
    }
    surface.set_input_region(Some(&region));
}

/// Reads the workspaces and windows again. With `keep` the cards stay in their places, as in the
/// panel (see `spaces::steady`).
fn load(st: &Shared, keep: bool) {
    let mut windows = kit::wm::windows();
    let specials = kit::wm::specials();
    let mut s = st.borrow_mut();
    let app = s.app.clone();
    let scale = s.window.monitor().map_or(1, |m| m.scale_factor()).max(1);
    let mut plans = spaces::card_list(&app.spaces.borrow(), &s.output, false, app.prefs.borrow().spaces_always, MOST);
    if keep && !s.cards.is_empty() {
        let old: Vec<(Target, u64)> = s.cards.iter().map(|c| (c.target, c.idx)).collect();
        let elsewhere: Vec<u64> = app.spaces.borrow().iter().filter(|sp| sp.output != s.output).map(|sp| sp.idx).collect();
        plans = spaces::steady(&old, plans, MOST, &elsewhere);
    }
    // Drawn bottom first: tiled, then fullscreen, then floating, the last used of each on top.
    windows.sort_by_key(|w| (w.floating, w.fullscreen, w.stamp));
    let mut pictures: HashMap<u64, (Rect, Option<gdk::Texture>)> = s.cards.drain(..).flat_map(|c| c.windows).map(|w| (w.id, (w.rect, w.picture))).collect();
    let mut want = Vec::new();
    s.cards = plans
        .into_iter()
        .map(|plan| Card {
            target: plan.target,
            idx: plan.idx,
            active: plan.active,
            windows: windows
                .iter()
                .filter(|w| plan.target == Target::Id(w.space))
                .map(|w| {
                    let (x, y, ww, wh) = w.rect.unwrap_or((s.screen.x, s.screen.y, s.screen.w, s.screen.h));
                    let rect = Rect { x, y, w: ww, h: wh };
                    let (was, picture) = pictures.remove(&w.id).unzip();
                    let picture = picture.flatten();
                    // Pictured anew when it has changed size, the old one showing meanwhile.
                    if picture.is_none() || was.is_some_and(|r| (r.w, r.h) != (rect.w, rect.h)) {
                        want.push(winshot::Want { id: w.id, app_id: w.app_id.clone(), title: w.title.clone() });
                    }
                    Shot { id: w.id, app_id: w.app_id.clone(), title: w.title.clone(), rect, icon: draw::app_icon(&app.apps, &w.app_id, ICON as i32, scale), picture }
                })
                .collect(),
        })
        .collect();
    let output = s.output.clone();
    s.chips = specials
        .into_iter()
        .filter(|sp| sp.output == output)
        .take(6)
        .map(|sp| Chip {
            label: if sp.name == "special" || sp.name == "scratchpad" { "Scratchpad".into() } else { sp.name.clone() },
            name: sp.name,
            icons: sp.apps.iter().take(3).map(|a| draw::app_icon(&app.apps, a, CHIP_ICON as i32, scale)).collect(),
        })
        .collect();
    s.hot = None;
    s.press = None;
    if s.drag.as_ref().is_some_and(|d| !s.cards.iter().flat_map(|c| &c.windows).any(|w| w.id == d.window)) {
        s.drag = None;
    }
    s.paint.queue_draw();
    drop(s);
    picture(st, want);
}

fn picture(st: &Shared, want: Vec<winshot::Want>) {
    let pictures = winshot::capture(want);
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        while let Ok(p) = pictures.recv().await {
            let Some(st) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let texture = gdk::MemoryTexture::new(p.w, p.h, p.format, &glib::Bytes::from_owned(p.data), p.w as usize * 4);
            if let Some(shot) = s.cards.iter_mut().flat_map(|c| &mut c.windows).find(|w| w.id == p.id) {
                shot.picture = Some(texture.upcast());
                s.paint.queue_draw();
            }
        }
    });
}

/// Reads again once the compositor has had time to act, and once more for slow apps.
fn reload_soon(st: &Shared) {
    let turn = TURN.get();
    for ms in [150, 600] {
        let weak = Rc::downgrade(st);
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if let Some(st) = weak.upgrade()
                && TURN.get() == turn
                && st.borrow().open
            {
                load(&st, true);
            }
        });
    }
}

fn wire(st: &Shared) {
    let (window, paint, field) = {
        let s = st.borrow();
        (s.window.clone(), s.paint.clone(), s.field.clone())
    };
    let weak = Rc::downgrade(st);
    paint.on_draw(move |s| {
        if let Some(st) = weak.upgrade()
            && let Ok(st) = st.try_borrow()
        {
            st.draw(s);
        }
    });
    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(st);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(st) = weak.upgrade() else { return glib::Propagation::Proceed };
        if !st.borrow().open {
            return glib::Propagation::Proceed;
        }
        if st.borrow().editing.is_some() {
            match key {
                gdk::Key::Escape => end_title(&st),
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab => commit_title(&st),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        let (dx, dy) = match key {
            gdk::Key::Left | gdk::Key::ISO_Left_Tab => (-1, 0),
            gdk::Key::Right | gdk::Key::Tab => (1, 0),
            gdk::Key::Up => (0, -1),
            gdk::Key::Down => (0, 1),
            gdk::Key::Escape => {
                close(&st);
                return glib::Propagation::Stop;
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                let idx = st.borrow().selected;
                go(&st, idx);
                return glib::Propagation::Stop;
            }
            _ => match key.to_unicode().and_then(|c| c.to_digit(10)) {
                Some(n @ 1..=9) => {
                    go(&st, n.into());
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            },
        };
        let mut s = st.borrow_mut();
        let at = s.cards.iter().position(|c| c.idx == s.selected).unwrap_or(0);
        let to = arrow(at, s.cards.len(), s.places().2, dx, dy);
        if let Some(idx) = s.cards.get(to).map(|c| c.idx) {
            s.selected = idx;
            s.paint.queue_draw();
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    let pointer = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(st);
    pointer.connect_motion(move |_, x, y| {
        let Some(st) = weak.upgrade() else { return };
        let Ok(mut s) = st.try_borrow_mut() else { return };
        if s.drag.is_some() {
            return;
        }
        let at = s.spot(x, y);
        if s.hot != at {
            s.hot = at;
            s.paint.set_cursor_from_name(match at {
                Some(Spot::Title(_)) => Some("text"),
                Some(_) => Some("pointer"),
                None => None,
            });
            s.paint.queue_draw();
        }
    });
    paint.add_controller(pointer);
    let drag = gtk::GestureDrag::new();
    let weak = Rc::downgrade(st);
    drag.connect_drag_begin(move |_, x, y| {
        let Some(st) = weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        s.press = s.spot(x, y);
    });
    let weak = Rc::downgrade(st);
    drag.connect_drag_update(move |g, dx, dy| {
        let (Some(st), Some((x, y))) = (weak.upgrade(), g.start_point()) else { return };
        let mut s = st.borrow_mut();
        let at = (x + dx, y + dy);
        if let Some(d) = s.drag.as_mut() {
            d.at = at;
        } else {
            let Some(Spot::Window(i, j)) = s.press else { return };
            let Some(window) = s.cards.get(i).and_then(|c| c.windows.get(j)).map(|w| w.id) else { return };
            if dx.hypot(dy) < 8.0 {
                return;
            }
            s.drag = Some(Drag { window, from: (x, y), at });
            s.hot = None;
            s.paint.set_cursor_from_name(Some("grabbing"));
        }
        s.paint.queue_draw();
    });
    let weak = Rc::downgrade(st);
    drag.connect_drag_end(move |g, dx, dy| {
        let (Some(st), Some((x, y))) = (weak.upgrade(), g.start_point()) else { return };
        if !st.borrow().open {
            return;
        }
        let (press, drag) = {
            let mut s = st.borrow_mut();
            (s.press.take(), s.drag.take())
        };
        match drag {
            Some(d) => drop_window(&st, d.window, (x + dx, y + dy)),
            None => click(&st, press, (x + dx, y + dy)),
        }
    });
    paint.add_controller(drag);
    let weak = Rc::downgrade(st);
    field.connect_activate(move |_| {
        if let Some(st) = weak.upgrade() {
            commit_title(&st);
        }
    });
}

/// A press and release on `press`.
fn click(st: &Shared, press: Option<Spot>, (x, y): (f64, f64)) {
    let (same, editing) = {
        let s = st.borrow();
        (s.spot(x, y) == press, s.editing.is_some())
    };
    if !same {
        return;
    }
    commit_title(st);
    match press {
        Some(Spot::Card(i)) => {
            let idx = st.borrow().cards.get(i).map(|c| c.idx);
            if let Some(idx) = idx {
                go(st, idx);
            }
        }
        Some(Spot::Window(i, j)) => {
            let id = st.borrow().cards.get(i).and_then(|c| c.windows.get(j)).map(|w| w.id);
            if let Some(id) = id {
                compositor::hold_focus();
                close(st);
                spaces::send(move || compositor::focus_after_panel(id));
            }
        }
        Some(Spot::Close(i, j)) => {
            let id = st.borrow().cards.get(i).and_then(|c| c.windows.get(j)).map(|w| w.id);
            if let Some(id) = id {
                let weak = Rc::downgrade(st);
                glib::spawn_future_local(async move {
                    let _ = gio::spawn_blocking(move || kit::wm::close(id)).await;
                    if let Some(st) = weak.upgrade() {
                        reload_soon(&st);
                    }
                });
            }
        }
        Some(Spot::Title(i)) => edit_title(st, i),
        Some(Spot::Chip(k)) => {
            let name = st.borrow().chips.get(k).map(|c| c.name.clone());
            if let Some(name) = name {
                close(st);
                spaces::send(move || {
                    kit::wm::toggle_special(&name);
                });
            }
        }
        // Clicking away from a title being typed only finishes it.
        None if !editing => close(st),
        None => {}
    }
}

/// To the workspace numbered `idx`, shown here or not.
fn go(st: &Shared, idx: u64) {
    let (target, output) = {
        let s = st.borrow();
        (s.cards.iter().find(|c| c.idx == idx).map_or(Target::Index(idx), |c| c.target), s.output.clone())
    };
    close(st);
    spaces::send(move || match target {
        Target::Id(id) => compositor::focus_space(id),
        Target::Index(idx) => {
            kit::wm::focus_space_index(idx, &output);
        }
    });
}

/// A dragged window let go at a point: it goes to the card there, and this stays open.
fn drop_window(st: &Shared, id: u64, (x, y): (f64, f64)) {
    let moved = {
        let mut s = st.borrow_mut();
        s.paint.set_cursor_from_name(None);
        s.paint.queue_draw();
        let from = s.cards.iter().position(|c| c.windows.iter().any(|w| w.id == id));
        let to = s.card_at(x, y);
        match (from, to) {
            (Some(from), Some(to)) if from != to => {
                // Shown there at once; the reload puts it where the compositor did.
                let at = s.cards[from].windows.iter().position(|w| w.id == id);
                at.map(|at| {
                    let shot = s.cards[from].windows.remove(at);
                    s.cards[to].windows.push(shot);
                    (s.cards[to].target, s.output.clone())
                })
            }
            _ => None,
        }
    };
    let Some((target, output)) = moved else { return };
    let weak = Rc::downgrade(st);
    glib::spawn_future_local(async move {
        let _ = gio::spawn_blocking(move || match target {
            Target::Id(space) => kit::wm::move_to_space(id, space),
            Target::Index(idx) => kit::wm::move_to_space_index(id, idx, &output),
        })
        .await;
        if let Some(st) = weak.upgrade() {
            reload_soon(&st);
        }
    });
}

fn edit_title(st: &Shared, i: usize) {
    let (field, text, (x, y, w)) = {
        let mut s = st.borrow_mut();
        let Some(idx) = s.cards.get(i).map(|c| c.idx) else { return };
        s.editing = Some(idx);
        s.selected = idx;
        s.paint.queue_draw();
        (s.field.clone(), s.titles.get(&idx).cloned().unwrap_or_default(), s.field_rect(i))
    };
    field.set_margin_start(x as i32);
    field.set_margin_top(y as i32);
    field.set_size_request(w as i32, 28);
    field.set_text(&text);
    field.set_visible(true);
    field.grab_focus();
}

/// Leaves the title being typed as it was.
fn end_title(st: &Shared) {
    let field = {
        let mut s = st.borrow_mut();
        s.editing = None;
        s.paint.queue_draw();
        s.field.clone()
    };
    field.set_visible(false);
}

/// Keeps what was typed, if a title is being typed.
fn commit_title(st: &Shared) {
    let saved = {
        let mut s = st.borrow_mut();
        let Some(idx) = s.editing else { return };
        let text = s.field.text();
        set_title(&mut s.titles, idx, &text).then(|| serde_json::to_vec_pretty(&s.titles).unwrap_or_default())
    };
    end_title(st);
    if let Some(bytes) = saved {
        kit::atomic::write_behind(titles_path(), bytes, |r| {
            if let Err(e) = r {
                eprintln!("digit: workspace titles not saved: {e}");
            }
        });
    }
}

fn close(st: &Shared) {
    // Closing counts as leaving the title.
    commit_title(st);
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        s.open = false;
        s.drag = None;
        if motion::reduced() {
            s.fade.set(0.0);
        } else {
            s.fade.go(0.0, glib::monotonic_time(), 140, motion::FAST_EFFECTS);
        }
        s.window.set_keyboard_mode(KeyboardMode::None);
        if let Some(surface) = s.window.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    }
    kick(st);
}

fn kick(st: &Shared) {
    let paint = {
        let mut s = st.borrow_mut();
        if s.ticking {
            return;
        }
        s.ticking = true;
        s.paint.clone()
    };
    let weak = Rc::downgrade(st);
    paint.add_tick_callback(move |w, clock| {
        let Some(st) = weak.upgrade() else { return glib::ControlFlow::Break };
        let Ok(mut s) = st.try_borrow_mut() else { return glib::ControlFlow::Continue };
        w.queue_draw();
        if !s.fade.settled(clock.frame_time()) {
            return glib::ControlFlow::Continue;
        }
        s.ticking = false;
        if !s.open {
            let window = s.window.clone();
            s.cards.clear();
            s.backdrop = None;
            draw::forget(&s.paint);
            drop(s);
            window.set_visible(false);
            // Not from inside its own tick.
            glib::idle_add_local_once(move || {
                let gone = ONE.with(|one| one.borrow_mut().take_if(|st| st.try_borrow().is_ok_and(|s| !s.open && s.window == window)));
                window.destroy();
                drop(gone);
                App::trim();
            });
        }
        glib::ControlFlow::Break
    });
}

impl State {
    /// The surface's size, the screen's until it has one.
    fn size(&self) -> (f64, f64) {
        let (w, h) = (self.paint.width(), self.paint.height());
        if w > 1 && h > 1 { (w.into(), h.into()) } else { (self.screen.w, self.screen.h) }
    }

    /// The cards, the chips under them and the number of columns, clear of the dock.
    fn places(&self) -> (Vec<Rect>, Vec<Rect>, usize) {
        let (w, h) = self.size();
        let [left, right, bottom] = crate::dock::room(&self.output).map(f64::from);
        let chip_room = if self.chips.is_empty() { 0.0 } else { CHIP_ROOM };
        let area = Rect { x: left, y: 0.0, w: w - left - right, h: h - bottom - chip_room };
        let (cards, cols) = grid(self.cards.len(), area, self.screen.w / self.screen.h);
        let widths: Vec<f64> = self.chips.iter().map(|c| draw::width(&self.paint, &self.app.cfg, &c.label, 14.0, Face::Text(550)) + c.icons.len() as f64 * (CHIP_ICON + 4.0) + 30.0).collect();
        let under = cards.last().map_or(area.h / 2.0, |c| c.y + c.h + CAPTION);
        let mut x = area.x + (area.w - widths.iter().sum::<f64>() - widths.len().saturating_sub(1) as f64 * 12.0) / 2.0;
        let chips = widths
            .iter()
            .map(|&cw| {
                let r = Rect { x: x.round(), y: (under + 18.0).round(), w: cw.round(), h: CHIP_H };
                x += cw + 12.0;
                r
            })
            .collect();
        (cards, chips, cols)
    }

    fn placed(&self, cards: &[Rect]) -> Vec<(Rect, Vec<Rect>)> {
        self.cards.iter().zip(cards).map(|(c, &r)| (r, c.windows.iter().map(|w| place(w.rect, self.screen, r)).collect())).collect()
    }

    fn title(&self, idx: u64) -> (&str, bool) {
        self.titles.get(&idx).map_or(("Give it a title", false), |t| (t.as_str(), true))
    }

    /// The caption under a card: where its number starts, and the width of number and title.
    fn caption(&self, idx: u64, card: Rect) -> (f64, f64, f64) {
        let cfg = &self.app.cfg;
        let number = draw::width(&self.paint, cfg, &idx.to_string(), TITLE_PX, Face::Number(600));
        let title = draw::width(&self.paint, cfg, self.title(idx).0, TITLE_PX, Face::Text(500)).min(card.w - number - 12.0);
        let all = number + 12.0 + title;
        (card.x + ((card.w - all) / 2.0).round(), number, title.ceil() + 2.0)
    }

    /// Where the field goes to type the title of card `i`, as (x, y, width).
    fn field_rect(&self, i: usize) -> (f64, f64, f64) {
        let card = self.places().0[i];
        let w = TITLE_W.min(card.w - 40.0).max(80.0);
        let number = draw::width(&self.paint, &self.app.cfg, &self.cards[i].idx.to_string(), TITLE_PX, Face::Number(600));
        let x = card.x + (card.w - (number + 10.0 + w)) / 2.0 + number + 10.0;
        (x.round(), card.y + card.h + 10.0, w)
    }

    fn spot(&self, x: f64, y: f64) -> Option<Spot> {
        let (cards, chips, _) = self.places();
        let titles: Vec<Rect> = self
            .cards
            .iter()
            .zip(&cards)
            .map(|(c, &r)| {
                let (x, number, title) = self.caption(c.idx, r);
                Rect { x: x - 8.0, y: r.y + r.h + 8.0, w: number + 12.0 + title + 16.0, h: 32.0 }
            })
            .collect();
        let hot = match self.hot {
            Some(Spot::Window(i, j) | Spot::Close(i, j)) => Some((i, j)),
            _ => None,
        };
        hit(&self.placed(&cards), &titles, &chips, hot, x, y)
    }

    /// The card a dragged window would land in: its caption counts too.
    fn card_at(&self, x: f64, y: f64) -> Option<usize> {
        self.places().0.iter().position(|c| Rect { h: c.h + CAPTION, ..*c }.contains(x, y))
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        if fade < 0.003 {
            return;
        }
        let (w, h) = self.size();
        let all = draw::round(0.0, 0.0, w, h, 0.0);
        s.push_opacity(fade);
        // The wallpaper again, darkened, so the real windows are out of sight.
        match &self.backdrop {
            Some((texture, rect)) => {
                s.push_rounded_clip(&all);
                s.append_texture(texture, rect);
                s.pop();
                draw::fill(s, &all, black(0.52));
            }
            None => draw::fill(s, &all, Rgb { r: 0.07, g: 0.07, b: 0.09, a: 1.0 }),
        }
        let grow = if self.open { 0.97 + 0.03 * fade } else { 1.0 } as f32;
        s.save();
        s.translate(&graphene::Point::new(w as f32 / 2.0, h as f32 / 2.0));
        s.scale(grow, grow);
        s.translate(&graphene::Point::new(-w as f32 / 2.0, -h as f32 / 2.0));

        let cfg = &self.app.cfg;
        let (cards, chips, _) = self.places();
        let placed = self.placed(&cards);
        let round = self.app.round();
        let drop = self.drag.as_ref().and_then(|d| self.card_at(d.at.0, d.at.1));
        let mut lifted = None;
        for (i, (card, (r, windows))) in self.cards.iter().zip(&placed).enumerate() {
            let shape = draw::round(r.x, r.y, r.w, r.h, 15.0 * round);
            let over = matches!(self.hot, Some(Spot::Card(k)) if k == i);
            let ringed = card.idx == self.selected || drop == Some(i);
            draw::fill(s, &shape, white(if ringed { 0.15 } else if over { 0.13 } else if card.active { 0.11 } else { 0.08 }));
            for (j, (shot, &at)) in card.windows.iter().zip(windows).enumerate() {
                if let Some(d) = self.drag.as_ref().filter(|d| d.window == shot.id) {
                    lifted = Some((shot, Rect { x: at.x + d.at.0 - d.from.0, y: at.y + d.at.1 - d.from.1, ..at }));
                    continue;
                }
                self.window_at(s, shot, at);
                let close = close_button(at);
                if matches!(self.hot, Some(Spot::Window(a, b) | Spot::Close(a, b)) if (a, b) == (i, j)) {
                    let on = matches!(self.hot, Some(Spot::Close(..)));
                    let disc = draw::round(close.x, close.y, close.w, close.h, CLOSE / 2.0);
                    draw::fill(s, &disc, if on { white(1.0) } else { black(0.72) });
                    s.append_border(&disc, &[1.0; 4], &[white(0.35).rgba(); 4]);
                    draw::icon(s, &self.paint, cfg, "close", 15.0, false, if on { black(1.0) } else { white(1.0) }, close.x + CLOSE / 2.0, close.y + CLOSE / 2.0);
                }
            }
            if ringed {
                let ring = draw::round(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0, 15.0 * round + 4.0);
                s.append_border(&ring, &[2.5; 4], &[white(0.95).rgba(); 4]);
            }
            let (x, number, title) = self.caption(card.idx, *r);
            let mid = r.y + r.h + 24.0;
            let left = pango::Alignment::Left;
            if self.editing == Some(card.idx) {
                let (fx, _, _) = self.field_rect(i);
                draw::text(s, &self.paint, cfg, &card.idx.to_string(), TITLE_PX, Face::Number(600), white(0.9), fx - 10.0 - number, mid, number + 2.0, left);
            } else {
                let (text, given) = self.title(card.idx);
                draw::text(s, &self.paint, cfg, &card.idx.to_string(), TITLE_PX, Face::Number(600), white(0.9), x, mid, number + 2.0, left);
                draw::text(s, &self.paint, cfg, text, TITLE_PX, Face::Text(500), white(if given { 0.95 } else { 0.45 }), x + number + 12.0, mid, title, left);
            }
        }
        for (k, (chip, r)) in self.chips.iter().zip(chips).enumerate() {
            let over = self.hot == Some(Spot::Chip(k));
            draw::fill(s, &draw::round(r.x, r.y, r.w, r.h, r.h / 2.0), white(if over { 0.2 } else { 0.11 }));
            let mut x = r.x + 12.0;
            for icon in &chip.icons {
                if let Some(p) = icon {
                    draw::paintable(s, p, x, r.y + (r.h - CHIP_ICON) / 2.0, CHIP_ICON);
                }
                x += CHIP_ICON + 4.0;
            }
            draw::text(s, &self.paint, cfg, &chip.label, 14.0, Face::Text(550), white(0.92), x + 4.0, r.y + r.h / 2.0, r.x + r.w - x - 8.0, pango::Alignment::Left);
        }
        if let Some((shot, at)) = lifted {
            s.push_opacity(0.92);
            self.window_at(s, shot, at);
            s.pop();
        }
        s.restore();
        s.pop();
    }

    /// One window of a card: its picture, or its app's icon while there is none.
    fn window_at(&self, s: &gtk::Snapshot, shot: &Shot, at: Rect) {
        let pal = self.app.palette_at(glib::monotonic_time());
        let shape = draw::round(at.x, at.y, at.w, at.h, 7.0 * self.app.round());
        s.append_outset_shadow(&shape, &black(0.35).rgba(), 0.0, 3.0, 0.0, 10.0);
        s.push_rounded_clip(&shape);
        match &shot.picture {
            Some(t) => {
                // Filling its place, cut rather than stretched.
                let k = (at.w / f64::from(t.width())).max(at.h / f64::from(t.height()));
                let (tw, th) = (f64::from(t.width()) * k, f64::from(t.height()) * k);
                s.append_texture(t, &graphene::Rect::new((at.x + (at.w - tw) / 2.0) as f32, at.y as f32, tw as f32, th as f32));
            }
            None => {
                draw::fill(s, &shape, pal.body.alpha(1.0).mix(pal.ink_main, 0.08));
                let size = ICON.min(at.h * 0.6).min(at.w * 0.6);
                let (x, y) = ((at.x + (at.w - size) / 2.0).round(), (at.y + (at.h - size) / 2.0).round());
                match &shot.icon {
                    Some(p) => draw::paintable(s, p, x, y, size),
                    None => {
                        let name = if shot.app_id.is_empty() { &shot.title } else { &shot.app_id };
                        draw::monogram(s, &self.paint, &self.app.cfg, name, x, y, size, pal.raised, pal.ink_main);
                    }
                }
            }
        }
        s.pop();
        s.append_border(&shape, &[1.0; 4], &[white(0.16).rgba(); 4]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect { x: 1920.0, y: 0.0, w: 1600.0, h: 1000.0 };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    fn at(r: Rect) -> (f64, f64, f64, f64) {
        (r.x, r.y, r.w, r.h)
    }

    #[test]
    fn cards_have_the_screens_shape_and_fit_without_overlapping() {
        for n in 1..=9 {
            for (w, h) in [(1600.0, 1000.0), (3440.0, 1440.0), (1080.0, 1920.0), (1280.0, 720.0)] {
                let (cards, cols) = grid(n, rect(0.0, 0.0, w, h), w / h);
                assert_eq!(cards.len(), n);
                assert_eq!(cols, if n == 1 { 1 } else if n <= 4 { 2 } else { 3 });
                for (i, a) in cards.iter().enumerate() {
                    assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= w && a.y + a.h + CAPTION <= h, "{n} {w}x{h}: {i}");
                    assert!((a.w / a.h - w / h).abs() < 0.02 && a.w <= w * 0.6);
                    for b in &cards[i + 1..] {
                        assert!(a.x + a.w < b.x || b.x + b.w < a.x || a.y + a.h + CAPTION < b.y || b.y + b.h + CAPTION < a.y, "{n}: {i} overlaps");
                    }
                }
            }
        }
    }

    #[test]
    fn a_window_keeps_its_place_in_the_card_and_stays_inside() {
        let card = rect(100.0, 50.0, 400.0, 250.0);
        assert_eq!(at(place(rect(1920.0, 0.0, 1600.0, 1000.0), SCREEN, card)), at(card));
        assert_eq!(at(place(rect(2720.0, 500.0, 800.0, 500.0), SCREEN, card)), (300.0, 175.0, 200.0, 125.0));
        // Off the screen, larger than it, and too small to hit.
        assert_eq!(at(place(rect(0.0, -900.0, 800.0, 500.0), SCREEN, card)), (100.0, 50.0, 200.0, 125.0));
        assert_eq!(at(place(rect(4000.0, 2000.0, 9000.0, 9000.0), SCREEN, card)), at(card));
        assert_eq!(at(place(rect(3520.0, 1000.0, 1.0, 1.0), SCREEN, card)), (478.0, 278.0, CLOSE, CLOSE));
    }

    #[test]
    fn the_topmost_window_and_its_close_button_are_hit_first() {
        let cards = vec![(rect(0.0, 0.0, 400.0, 250.0), vec![rect(0.0, 0.0, 200.0, 250.0), rect(100.0, 50.0, 200.0, 100.0)]), (rect(500.0, 0.0, 400.0, 250.0), vec![])];
        let titles = [rect(150.0, 258.0, 100.0, 32.0), rect(650.0, 258.0, 100.0, 32.0)];
        let chips = [rect(300.0, 320.0, 120.0, 34.0)];
        let at = |hot, x, y| hit(&cards, &titles, &chips, hot, x, y);
        assert_eq!(at(None, 50.0, 200.0), Some(Spot::Window(0, 0)));
        assert_eq!(at(None, 150.0, 100.0), Some(Spot::Window(0, 1)), "the later one is on top");
        assert_eq!(at(None, 350.0, 200.0), Some(Spot::Card(0)));
        assert_eq!(at(None, 600.0, 100.0), Some(Spot::Card(1)));
        assert_eq!(at(None, 285.0, 65.0), Some(Spot::Window(0, 1)), "no button until it's hovered");
        assert_eq!(at(Some((0, 1)), 285.0, 65.0), Some(Spot::Close(0, 1)));
        assert_eq!(at(None, 700.0, 270.0), Some(Spot::Title(1)));
        assert_eq!(at(None, 310.0, 330.0), Some(Spot::Chip(0)));
        assert_eq!(at(None, 450.0, 100.0), None);
    }

    #[test]
    fn arrows_move_through_the_grid_and_stop_at_its_edges() {
        assert_eq!(arrow(0, 5, 3, -1, 0), 0);
        assert_eq!(arrow(2, 5, 3, 1, 0), 3);
        assert_eq!(arrow(1, 5, 3, 0, 1), 4);
        assert_eq!(arrow(2, 5, 3, 0, 1), 4, "a short last row takes it at its end");
        assert_eq!(arrow(4, 5, 3, 0, -1), 1);
        assert_eq!(arrow(0, 1, 1, 0, 1), 0);
    }

    #[test]
    fn titles_are_trimmed_and_an_empty_one_is_forgotten() {
        let mut titles = BTreeMap::new();
        assert!(set_title(&mut titles, 2, "  Mail "));
        assert!(!set_title(&mut titles, 2, "Mail"));
        let text = serde_json::to_string(&titles).unwrap();
        assert_eq!(serde_json::from_str::<BTreeMap<u64, String>>(&text).unwrap(), titles);
        assert!(set_title(&mut titles, 2, "   "));
        assert!(titles.is_empty() && !set_title(&mut titles, 3, ""));
    }
}
