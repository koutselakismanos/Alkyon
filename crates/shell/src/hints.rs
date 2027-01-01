//! Holding Super shows what the keys do: a key on every window in view that goes to it, a card
//! of shortcuts, and what the hot corners and the notch open. It takes no input.

use crate::app::App;
use crate::config::Dock;
use crate::draw::{self, Face};
use crate::paint::Paint;
use gtk::{cairo, gio, glib, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::corners::{Corner, Panel};
use kit::keybinds;
use kit::motion::{self, Tween};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The longest the hints stay, should the release of Super never arrive.
const LIMIT: Duration = Duration::from_secs(20);
/// How long the pointer has to stay put before the hints come.
const REST: Duration = Duration::from_millis(80);
const COLUMNS: usize = 3;
const INSET: f64 = 14.0;

/// x, y, width and height.
type Rect = (f64, f64, f64, f64);

/// The room left between two window cards.
const GAP: f64 = 10.0;

struct Seen {
    output: Option<String>,
    outputs: Vec<kit::wm::Output>,
    windows: Vec<kit::wm::Win>,
    view: Vec<kit::wm::InView>,
}

/// A card over a window: its centre on the screen, the app's name and the key that goes there.
/// The focused window's also says what else the keys do to it.
struct Chip {
    at: (f64, f64),
    name: String,
    key: Option<String>,
    keys: String,
    focused: bool,
    floating: bool,
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    paint: Paint,
    open: bool,
    fade: Tween,
    keys: Vec<(String, &'static str)>,
    chips: Vec<Chip>,
    corners: Vec<(Corner, &'static str)>,
    notch: Option<String>,
    /// The menu bar's height, and how far up the card stands.
    top: f64,
    bottom: f64,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static ONE: RefCell<Option<Shared>> = const { RefCell::new(None) };
    /// Counts every show and hide, so a show that is still reading gives way to a later hide.
    static ASKED: Cell<u64> = const { Cell::new(0) };
}

fn ask() -> u64 {
    ASKED.set(ASKED.get() + 1);
    ASKED.get()
}

fn locked() -> bool {
    crate::lock::active() || crate::lock::confirmed()
}

pub fn show(app: &Rc<App>) {
    if locked() {
        return;
    }
    let asked = ask();
    let app = app.clone();
    glib::spawn_future_local(async move {
        let read = || {
            let output = kit::wm::focused_output();
            let view = output.as_deref().map(kit::wm::in_view).unwrap_or_default();
            Seen { output, outputs: kit::wm::outputs(), windows: kit::wm::windows(), view }
        };
        // A moving pointer may be dragging a window with Super held: the hints wait for it to rest.
        let mut at = None;
        loop {
            let Ok((seen, now)) = gio::spawn_blocking(move || (read(), pointer())).await else { return };
            if ASKED.get() != asked || locked() {
                return;
            }
            if now.is_none() || at == Some(now) {
                open(&app, seen, asked);
                return;
            }
            at = Some(now);
            glib::timeout_future(REST).await;
        }
    });
}

fn pointer() -> Option<(i64, i64)> {
    let (x, y) = kit::wm::pointer_on(&kit::wm::focused_output()?)?;
    Some((x as i64, y as i64))
}

/// Takes the hints away once a window moves or changes size under them: Super is being used.
fn watch(windows: Vec<(u64, Option<Rect>)>, asked: u64) {
    glib::spawn_future_local(async move {
        while ASKED.get() == asked {
            glib::timeout_future(Duration::from_millis(200)).await;
            let Ok(now) = gio::spawn_blocking(|| rects(&kit::wm::windows())).await else { return };
            if ASKED.get() == asked && now.iter().any(|(id, r)| windows.iter().any(|(i, was)| i == id && was != r)) {
                hide();
            }
        }
    });
}

fn rects(windows: &[kit::wm::Win]) -> Vec<(u64, Option<Rect>)> {
    windows.iter().map(|w| (w.id, w.rect)).collect()
}

pub fn hide() {
    ask();
    let Some(st) = ONE.with(|one| one.borrow().clone()) else { return };
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        s.open = false;
        s.fade.go(0.0, glib::monotonic_time(), 130, motion::FAST_EFFECTS);
    }
    kick(&st);
}

fn open(app: &Rc<App>, seen: Seen, asked: u64) {
    let Some(monitor) = crate::screens::for_output(seen.output.as_deref()) else { return };
    let name = kit::screens::name(&monitor);
    let size = monitor.geometry();
    let origin = seen.outputs.iter().find(|o| o.name == name).map_or((size.x() as f64, size.y() as f64), |o| (o.x, o.y));
    let room = crate::dock::room(&name);
    let prefs = app.prefs.borrow();
    let corners = Corner::ALL
        .into_iter()
        .zip(prefs.corners_on(&name))
        .filter(|(_, p)| *p != Panel::None && (*p != Panel::Workspaces || app.cfg.outputs.is_empty() || app.cfg.outputs.contains(&name)))
        .map(|(c, p)| (c, p.label()))
        .collect();
    drop(prefs);
    let notch = app.notches.borrow().iter().any(|n| n.output() == name).then(|| keybinds::shown("notch")).flatten();

    if let Some(old) = ONE.with(|one| one.borrow_mut().take()) {
        destroy(&old);
    }
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("alkyon-hints"));
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(Some(&monitor));
    window.add_css_class("alkyon");
    window.connect_map(|w| {
        if let Some(surface) = w.surface() {
            surface.set_input_region(Some(&cairo::Region::create()));
        }
    });
    let paint = Paint::new(1, 1);
    paint.set_hexpand(true);
    paint.set_vexpand(true);
    window.set_child(Some(&paint));
    let mut fade = Tween::still(0.0);
    fade.go(1.0, glib::monotonic_time(), 160, motion::STANDARD);
    let st = Rc::new(RefCell::new(State {
        app: app.clone(),
        window: window.clone(),
        paint: paint.clone(),
        open: true,
        fade,
        keys: shortcuts(),
        chips: chips(app, &seen, origin),
        corners,
        notch,
        top: f64::from(if app.dock() == Dock::Screen { app.reserve() } else { app.cfg.bar_height }.max(0)),
        bottom: f64::from((room[2] + 16).max(96)),
    }));
    let weak = Rc::downgrade(&st);
    paint.on_draw(move |s| {
        if let Some(st) = weak.upgrade() {
            if let Ok(st) = st.try_borrow() {
                st.draw(s);
            }
        }
    });
    ONE.with(|one| *one.borrow_mut() = Some(st.clone()));
    window.present();
    kick(&st);
    watch(rects(&seen.windows), asked);
    let since = Instant::now();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        if ASKED.get() != asked {
            return glib::ControlFlow::Break;
        }
        if locked() || since.elapsed() >= LIMIT {
            hide();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Draws while the fade runs; once faded out, the window goes.
fn kick(st: &Shared) {
    let paint = st.borrow().paint.clone();
    let weak = Rc::downgrade(st);
    paint.add_tick_callback(move |w, clock| {
        let Some(st) = weak.upgrade() else { return glib::ControlFlow::Break };
        let (settled, open) = {
            let s = st.borrow();
            (s.fade.settled(clock.frame_time()), s.open)
        };
        w.queue_draw();
        if !settled {
            return glib::ControlFlow::Continue;
        }
        if !open {
            glib::idle_add_local_once(move || {
                let gone = ONE.with(|one| one.borrow_mut().take_if(|now| Rc::ptr_eq(now, &st)));
                if let Some(gone) = gone {
                    destroy(&gone);
                    App::trim();
                }
            });
        }
        glib::ControlFlow::Break
    });
}

fn destroy(st: &Shared) {
    let (window, paint) = {
        let s = st.borrow();
        (s.window.clone(), s.paint.clone())
    };
    draw::forget(&paint);
    window.destroy();
}

/// The card's rows, with the keys as they are bound now; shortcuts turned off are left out.
fn shortcuts() -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = [
        ("launcher", "Spotlight"),
        ("spaces", "Workspaces"),
        ("windows", "Switch apps"),
        ("app-windows", "This app's windows"),
        ("appgrid", "All apps"),
        ("terminal", "Terminal"),
        ("files", "Files"),
        ("maximize", "Maximize"),
        ("scratchpad", "Scratchpad"),
        ("to-scratchpad", "Send to scratchpad"),
        ("clipboard", "Clipboard"),
        ("control", "Control Center"),
        ("dictate", "Speak to type"),
        ("fix-language", "Fix wrong language"),
        ("helper", "Talk to your projects"),
        ("snap", "Screenshot"),
        ("shortcuts", "All shortcuts"),
    ]
    .into_iter()
    .filter_map(|(id, label)| Some((keybinds::shown(id)?, label)))
    .collect();
    let spaces = keybinds::spaces();
    if !spaces.go_keys(1).is_empty() && !spaces.go_keys(9).is_empty() {
        out.push((format!("{}…{}", keybinds::label(&spaces.go_keys(1)), keybinds::label(&spaces.keys[8])), "Go to workspace"));
    }
    for (id, label) in [("drag", "Move a window"), ("resize", "Resize a window")] {
        if let Some(keys) = keybinds::shown(id) {
            out.push((keys.replace("Left button", "drag").replace("Right button", "right-drag"), label));
        }
    }
    out
}

/// A card for each window in view that has a key, and the focused one whether it has or not.
fn chips(app: &App, seen: &Seen, origin: (f64, f64)) -> Vec<Chip> {
    let actions = [("close", "Close"), ("float", "Float"), ("fullscreen", "Fullscreen")];
    let actions = actions.iter().filter_map(|(id, what)| Some(format!("{} {what}", keybinds::shown(id)?.trim_start_matches("Super+")))).collect::<Vec<_>>().join("  ·  ");
    seen.view
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let w = seen.windows.iter().find(|w| w.id == v.id)?;
            let key = keybinds::shown(&format!("window-{}", i + 1)).map(letter);
            let keys = if w.focused { actions.clone() } else { String::new() };
            let at = (v.rect.0 - origin.0 + v.rect.2 / 2.0, v.rect.1 - origin.1 + v.rect.3 / 2.0);
            (w.focused || key.is_some()).then(|| Chip { at, name: app.apps.display_name(&w.app_id), key, keys, focused: w.focused, floating: w.floating })
        })
        .collect()
}

/// Super is held already, so Super and a key reads as the key alone.
fn letter(keys: String) -> String {
    match keys.strip_prefix("Super+") {
        Some(key) if !key.contains('+') => key.to_string(),
        _ => keys,
    }
}

/// Where cards go: each of `cards` (centre, width and height) where it wants to be, or else as
/// near as it can without covering one placed before it or anything in `taken`.
fn spread(cards: &[((f64, f64), (f64, f64))], taken: &[Rect], screen: (f64, f64)) -> Vec<(f64, f64)> {
    let mut taken = taken.to_vec();
    cards
        .iter()
        .map(|&((cx, cy), (w, h))| {
            let clamp = |x: f64, y: f64| (x.clamp(INSET, (screen.0 - w - INSET).max(INSET)).round(), y.clamp(INSET, (screen.1 - h - INSET).max(INSET)).round());
            let ideal = clamp(cx - w / 2.0, cy - h / 2.0);
            let free = |(x, y): (f64, f64)| taken.iter().all(|t| x >= t.0 + t.2 || x + w <= t.0 || y >= t.1 + t.3 || y + h <= t.1);
            // Only the edges of what is in the way are worth trying.
            let xs: Vec<f64> = std::iter::once(ideal.0).chain(taken.iter().flat_map(|t| [t.0 - w - GAP, t.0 + t.2 + GAP])).collect();
            let ys: Vec<f64> = std::iter::once(ideal.1).chain(taken.iter().flat_map(|t| [t.1 - h - GAP, t.1 + t.3 + GAP])).collect();
            let far = |p: (f64, f64)| (p.0 - ideal.0).hypot(p.1 - ideal.1);
            let at = xs.iter().flat_map(|&x| ys.iter().map(move |&y| clamp(x, y))).filter(|&p| free(p)).min_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(ideal);
            taken.push((at.0, at.1, w, h));
            at
        })
        .collect()
}

impl State {
    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        let (w, h) = (self.paint.width() as f64, self.paint.height() as f64);
        if fade < 0.003 || w < 2.0 {
            return;
        }
        let pal = self.app.palette_at(now);
        let cfg = &self.app.cfg;
        let k = self.app.round();
        let wide = |text: &str, px: f64, face: Face| draw::width(&self.paint, cfg, text, px, face).ceil();
        let text = |text: &str, px: f64, face: Face, color, cx: f64, mid: f64| draw::centered(s, &self.paint, cfg, text, px, face, color, cx, mid);
        let slab = |x: f64, y: f64, w: f64, h: f64, r: f64, color| draw::fill(s, &draw::round(x.round(), y.round(), w, h, r * k), color);
        let cap = |key: &str| (wide(key, 12.0, Face::Text(560)) + 16.0).max(26.0);
        let keycap = |key: &str, x: f64, mid: f64| {
            let width = cap(key);
            slab(x, mid - 12.0, width, 24.0, 8.0, pal.ink_main.alpha(0.12));
            text(key, 12.0, Face::Text(560), pal.ink_main, x + width / 2.0, mid);
        };
        s.push_opacity(fade);
        // What is behind steps back, and the chips stand off dark windows.
        draw::fill(s, &draw::round(0.0, 0.0, w, h, 0.0), pal.body.alpha(0.4));
        let chip_fill = pal.body.mix(pal.ink_main, 0.86);

        // The card of shortcuts, each column as wide as its widest entry.
        let widths: [(f64, f64); COLUMNS] = std::array::from_fn(|c| {
            self.keys.iter().skip(c).step_by(COLUMNS).fold((0.0, 0.0), |(key, label), (keys, what)| (f64::max(key, cap(keys)), f64::max(label, wide(what, 13.0, Face::Text(450)))))
        });
        let cw = widths.iter().map(|(a, b)| a + 8.0 + b).sum::<f64>() + 28.0 * (COLUMNS - 1) as f64 + 32.0;
        let ch = self.keys.len().div_ceil(COLUMNS) as f64 * 30.0 + 24.0;
        let (cx, cy) = (((w - cw) / 2.0).round(), h - self.bottom - ch);
        // What the window cards keep clear of.
        let mut taken: Vec<Rect> = Vec::new();
        if !self.keys.is_empty() {
            slab(cx, cy, cw, ch, 24.0, pal.body);
            taken.push((cx, cy, cw, ch));
            let mut x = cx + 16.0;
            for (c, (key, label)) in widths.into_iter().enumerate() {
                for (row, (keys, what)) in self.keys.iter().skip(c).step_by(COLUMNS).enumerate() {
                    let mid = cy + 27.0 + row as f64 * 30.0;
                    keycap(keys, x, mid);
                    draw::text(s, &self.paint, cfg, what, 13.0, Face::Text(450), pal.ink_sec, x + key + 8.0, mid, label + 2.0, pango::Alignment::Left);
                }
                x += key + 8.0 + label + 28.0;
            }
        }

        for (corner, name) in &self.corners {
            let width = wide(name, 12.5, Face::Text(560)) + 24.0;
            let x = if corner.is_left() { INSET } else { w - INSET - width };
            let y = if corner.is_top() { self.top + INSET } else { h - INSET - 30.0 };
            slab(x, y, width, 30.0, 15.0, chip_fill);
            taken.push((x, y, width, 30.0));
            text(name, 12.5, Face::Text(560), pal.ink_main, x + width / 2.0, y + 15.0);
        }

        if let Some(keys) = &self.notch {
            let label = wide("Notch", 13.0, Face::Text(450));
            let width = cap(keys) + label + 24.0;
            let (x, y) = (((w - width) / 2.0).round(), self.top + 10.0);
            slab(x, y, width, 34.0, 17.0, chip_fill);
            taken.push((x, y, width, 34.0));
            keycap(keys, x + 6.0, y + 17.0);
            draw::text(s, &self.paint, cfg, "Notch", 13.0, Face::Text(450), pal.ink_sec, x + cap(keys) + 14.0, y + 17.0, label + 2.0, pango::Alignment::Left);
        }

        // Over the windows, clear of everything above. The focused one is placed first and then
        // the floating ones, which lie on top, so those keep the middle of their window.
        let mut order: Vec<&Chip> = self.chips.iter().collect();
        order.sort_by_key(|c| (!c.focused, !c.floating));
        let cap_width = |c: &Chip| c.key.as_ref().map_or(0.0, |k| (wide(k, 26.0, Face::Text(620)) + 24.0).max(56.0));
        let cards: Vec<_> = order
            .iter()
            .map(|c| {
                let width = cap_width(c).max(wide(&c.name, 13.0, Face::Text(560)).min(180.0)).max(wide(&c.keys, 12.0, Face::Text(500))) + 28.0;
                let height = 44.0 + if c.key.is_some() { 64.0 } else { 0.0 } + if c.keys.is_empty() { 0.0 } else { 22.0 };
                (c.at, (width.max(104.0).min(w - 2.0 * INSET), height))
            })
            .collect();
        for ((chip, (_, (width, height))), (x, y)) in order.iter().zip(&cards).zip(spread(&cards, &taken, (w, h))) {
            let (width, height) = (*width, *height);
            let mid = x + width / 2.0;
            let (fill, ink, faint) = if chip.focused { (pal.accent, pal.on_accent, pal.on_accent) } else { (chip_fill, pal.ink_main, pal.ink_sec) };
            slab(x, y, width, height, 22.0, fill);
            let mut top = y + 14.0;
            if let Some(key) = &chip.key {
                let cap = cap_width(chip);
                slab(mid - cap / 2.0, top, cap, 56.0, 16.0, ink.alpha(if chip.focused { 0.2 } else { 0.1 }));
                text(key, 26.0, Face::Text(620), ink, mid, top + 28.0);
                top += 64.0;
            }
            draw::text(s, &self.paint, cfg, &chip.name, 13.0, Face::Text(560), ink, x + 14.0, top + 8.0, width - 28.0, pango::Alignment::Center);
            if !chip.keys.is_empty() {
                draw::text(s, &self.paint, cfg, &chip.keys, 12.0, Face::Text(500), faint, x + 14.0, top + 30.0, width - 28.0, pango::Alignment::Center);
            }
        }
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apart(cards: &[((f64, f64), (f64, f64))], at: &[(f64, f64)]) -> bool {
        let rects: Vec<Rect> = cards.iter().zip(at).map(|(c, p)| (p.0, p.1, c.1.0, c.1.1)).collect();
        rects.iter().enumerate().all(|(i, a)| rects[i + 1..].iter().all(|b| a.0 >= b.0 + b.2 || b.0 >= a.0 + a.2 || a.1 >= b.1 + b.3 || b.1 >= a.1 + a.3))
    }

    #[test]
    fn cards_stay_on_their_windows_until_they_would_cover_each_other() {
        let cards = [((400.0, 400.0), (100.0, 100.0)), ((900.0, 400.0), (100.0, 100.0))];
        assert_eq!(spread(&cards, &[], (1600.0, 1000.0)), [(350.0, 350.0), (850.0, 350.0)]);
        let stacked = [((800.0, 500.0), (140.0, 130.0)); 4];
        let at = spread(&stacked, &[], (1600.0, 1000.0));
        assert_eq!(at[0], (730.0, 435.0));
        assert!(apart(&stacked, &at), "{at:?}");
    }

    #[test]
    fn cards_keep_clear_of_what_is_taken_and_stay_on_the_screen() {
        let at = spread(&[((800.0, 900.0), (100.0, 100.0)), ((0.0, 0.0), (100.0, 100.0))], &[(500.0, 800.0, 600.0, 200.0)], (1600.0, 1000.0));
        assert_eq!(at, [(750.0, 690.0), (14.0, 14.0)]);
    }

    #[test]
    fn super_and_a_key_reads_as_the_key() {
        assert_eq!(letter("Super+A".into()), "A");
        assert_eq!(letter("Super+Shift+A".into()), "Super+Shift+A");
        assert_eq!(letter("F1".into()), "F1");
    }
}
