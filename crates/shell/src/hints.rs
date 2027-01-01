//! Holding Super shows what the keys do: a card of shortcuts, how to reach the windows beside
//! the focused one, and what the hot corners and the notch open. It takes no input.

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

/// The directions as [`neighbours`] orders them, each with its shortcut and arrow.
const WAYS: [(&str, &str); 4] = [("focus-left", "arrow_back"), ("focus-right", "arrow_forward"), ("focus-up", "arrow_upward"), ("focus-down", "arrow_downward")];

struct Seen {
    output: Option<String>,
    outputs: Vec<kit::wm::Output>,
    windows: Vec<kit::wm::Win>,
    spaces: Vec<kit::wm::Ws>,
}

/// A chip over a window: its centre on the screen, and an arrow or the app's name.
struct Chip {
    at: (f64, f64),
    mark: String,
    keys: String,
    focused: bool,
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
        let read = || Seen { output: kit::wm::focused_output(), outputs: kit::wm::outputs(), windows: kit::wm::windows(), spaces: kit::wm::workspaces() };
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
    window.set_namespace(Some("digit-hints"));
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_monitor(Some(&monitor));
    window.add_css_class("digit");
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
        chips: chips(app, &seen, &name, origin, (size.width() as f64, size.height() as f64)),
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
        ("windows", "Switch windows"),
        ("appgrid", "All apps"),
        ("terminal", "Terminal"),
        ("files", "Files"),
        ("close", "Close window"),
        ("float", "Float or tile"),
        ("maximize", "Maximize"),
        ("scratchpad", "Scratchpad"),
        ("to-scratchpad", "Send to scratchpad"),
        ("clipboard", "Clipboard"),
        ("control", "Control Center"),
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

/// A chip for the focused window of `output`'s workspace and for each tiled window one step
/// from it.
fn chips(app: &App, seen: &Seen, output: &str, origin: (f64, f64), screen: (f64, f64)) -> Vec<Chip> {
    let Some(focused) = seen.windows.iter().find(|w| w.focused && !w.minimized && w.output == output) else { return Vec::new() };
    let Some(rect) = focused.rect else { return Vec::new() };
    let local = |r: Rect| (r.0 - origin.0, r.1 - origin.1, r.2, r.3);
    let centre = |r: Rect| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let visible = |r: Rect| {
        let (x, y) = centre(r);
        x >= 0.0 && y >= 0.0 && x <= screen.0 && y <= screen.1
    };
    // A window of a special workspace has no number; it shows only while that covers the other.
    let active = seen.spaces.iter().find(|s| s.active && s.output == output);
    let special = focused.space == 0 && active.is_some_and(|s| s.covered);
    if !special && active.is_some_and(|s| s.id != focused.space) {
        return Vec::new();
    }
    let actions = [("close", "Close"), ("float", "Float"), ("fullscreen", "Fullscreen")];
    let keys = actions.iter().filter_map(|(id, what)| Some(format!("{} {what}", keybinds::shown(id)?))).collect::<Vec<_>>().join("  ·  ");
    let mut out = vec![Chip { at: centre(local(rect)), mark: app.apps.display_name(&focused.app_id), keys, focused: true }];
    if special || focused.fullscreen {
        return out;
    }
    let others: Vec<Rect> = seen
        .windows
        .iter()
        .filter(|w| w.id != focused.id && !w.floating && !w.minimized && w.output == output && w.space == focused.space)
        .filter_map(|w| w.rect.map(local))
        .filter(|r| visible(*r))
        .collect();
    for (found, (id, arrow)) in neighbours(local(rect), &others).into_iter().zip(WAYS) {
        if let (Some(i), Some(keys)) = (found, keybinds::shown(id)) {
            out.push(Chip { at: centre(others[i]), mark: arrow.into(), keys, focused: false });
        }
    }
    out
}

/// Which of `others` lies one step left, right, up and down of `a`, chosen as the focus
/// shortcuts choose (digit-keybinds.lua's `nearest`): past `a`'s edge that way, sharing some of
/// its side before not, then the nearest.
fn neighbours(a: Rect, others: &[Rect]) -> [Option<usize>; 4] {
    std::array::from_fn(|way| {
        others
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let across = if way < 2 { (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1) } else { (a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0) };
                let ahead = match way {
                    0 => a.0 - (b.0 + b.2 / 2.0),
                    1 => b.0 + b.2 / 2.0 - (a.0 + a.2),
                    2 => a.1 - (b.1 + b.3 / 2.0),
                    _ => b.1 + b.3 / 2.0 - (a.1 + a.3),
                };
                (ahead > 0.0).then(|| (across <= 0.0, ahead + (-across).max(0.0), i))
            })
            .min_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)))
            .map(|(_, _, i)| i)
    })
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
        if !self.keys.is_empty() {
            slab(cx, cy, cw, ch, 24.0, pal.body);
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

        // Over the windows; one that would fall on the card stands just above it.
        for chip in &self.chips {
            let (width, height) = if chip.focused {
                ((wide(&chip.mark, 15.0, Face::Text(600)).max(wide(&chip.keys, 12.0, Face::Text(500))) + 36.0).min(w - 2.0 * INSET), 60.0)
            } else {
                ((wide(&chip.keys, 12.0, Face::Text(560)) + 20.0).max(56.0), 84.0)
            };
            let x = chip.at.0 - width / 2.0;
            let mut y = chip.at.1 - if chip.focused { height / 2.0 } else { 28.0 };
            if x < cx + cw && x + width > cx && y < cy + ch && y + height > cy {
                y = cy - height - 8.0;
            }
            if chip.focused {
                slab(x, y, width, height, 20.0, pal.accent);
                draw::text(s, &self.paint, cfg, &chip.mark, 15.0, Face::Text(600), pal.on_accent, x + 18.0, y + 20.0, width - 36.0, pango::Alignment::Center);
                draw::text(s, &self.paint, cfg, &chip.keys, 12.0, Face::Text(500), pal.on_accent, x + 18.0, y + 41.0, width - 36.0, pango::Alignment::Center);
            } else {
                slab(chip.at.0 - 28.0, y, 56.0, 56.0, 18.0, chip_fill);
                draw::icon(s, &self.paint, cfg, &chip.mark, 26.0, false, pal.ink_main, chip.at.0.round(), (y + 28.0).round());
                slab(x, y + 60.0, width, 24.0, 12.0, chip_fill);
                text(&chip.keys, 12.0, Face::Text(560), pal.ink_main, chip.at.0, y + 72.0);
            }
        }

        for (corner, name) in &self.corners {
            let width = wide(name, 12.5, Face::Text(560)) + 24.0;
            let x = if corner.is_left() { INSET } else { w - INSET - width };
            let y = if corner.is_top() { self.top + INSET } else { h - INSET - 30.0 };
            slab(x, y, width, 30.0, 15.0, chip_fill);
            text(name, 12.5, Face::Text(560), pal.ink_main, x + width / 2.0, y + 15.0);
        }

        if let Some(keys) = &self.notch {
            let label = wide("Notch", 13.0, Face::Text(450));
            let width = cap(keys) + label + 24.0;
            let (x, y) = (((w - width) / 2.0).round(), self.top + 10.0);
            slab(x, y, width, 34.0, 17.0, chip_fill);
            keycap(keys, x + 6.0, y + 17.0);
            draw::text(s, &self.paint, cfg, "Notch", 13.0, Face::Text(450), pal.ink_sec, x + cap(keys) + 14.0, y + 17.0, label + 2.0, pango::Alignment::Left);
        }
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_of_windows_has_one_neighbour_each_way_it_has_windows() {
        let others = [(500.0, 0.0, 500.0, 500.0), (0.0, 500.0, 500.0, 500.0), (500.0, 500.0, 500.0, 500.0)];
        assert_eq!(neighbours((0.0, 0.0, 500.0, 500.0), &others), [None, Some(0), None, Some(1)]);
    }

    #[test]
    fn the_nearest_window_wins_and_one_alongside_beats_a_nearer_diagonal_one() {
        let a = (0.0, 0.0, 300.0, 600.0);
        assert_eq!(neighbours(a, &[(600.0, 0.0, 300.0, 600.0), (300.0, 0.0, 300.0, 600.0)])[1], Some(1));
        assert_eq!(neighbours(a, &[(300.0, 700.0, 100.0, 100.0), (900.0, 0.0, 300.0, 600.0)])[1], Some(1));
    }

    #[test]
    fn a_window_covered_by_the_focused_one_is_not_a_neighbour() {
        assert_eq!(neighbours((0.0, 0.0, 1000.0, 1000.0), &[(0.0, 0.0, 500.0, 1000.0), (500.0, 0.0, 500.0, 1000.0)]), [None; 4]);
        assert_eq!(neighbours((0.0, 0.0, 10.0, 10.0), &[]), [None; 4]);
    }
}
