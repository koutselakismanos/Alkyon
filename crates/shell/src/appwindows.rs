//! Every window of the focused app, from all workspaces, as pictures to pick from.

use crate::app::App;
use crate::compositor;
use crate::draw::{self, Face};
use crate::paint::Paint;
use crate::winshot;
use gtk::{cairo, gdk, gio, glib, graphene, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::corners::{Corner, Panel};
use kit::motion::{self, Tween};
use std::cell::RefCell;
use std::rc::Rc;

const SIDE: f64 = 56.0;
const TOP: f64 = 112.0;
const GAP: f64 = 32.0;
const CAPTION: f64 = 52.0;
/// The widest a picture gets, as a part of the screen.
const WIDEST: f64 = 0.46;
const ICON: f64 = 96.0;

struct Item {
    id: u64,
    title: String,
    place: String,
    /// Width over height.
    aspect: f64,
    icon: Option<gdk::Paintable>,
    picture: Option<gdk::Texture>,
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    paint: Paint,
    open: bool,
    name: String,
    items: Vec<Item>,
    selected: usize,
    fade: Tween,
    ticking: bool,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static ONE: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

/// Where each picture goes (x, y, w, h) in a `w` × `h` area, and the number of columns: the
/// column count that makes the pictures largest, no picture wider than `widest`, each with room
/// for its caption below.
fn layout(aspects: &[f64], w: f64, h: f64, widest: f64) -> (Vec<(f64, f64, f64, f64)>, usize) {
    let n = aspects.len();
    let sizes = |cols: usize| -> Vec<(f64, f64)> {
        let rows = n.div_ceil(cols);
        let bw = ((w - GAP * (cols - 1) as f64) / cols as f64).min(widest).max(1.0);
        let bh = ((h - GAP * (rows - 1) as f64) / rows as f64 - CAPTION).max(1.0);
        aspects.iter().map(|a| { let pw = bw.min(bh * a); (pw, pw / a) }).collect()
    };
    let area = |cols: usize| sizes(cols).iter().map(|(w, h)| w * h).sum::<f64>();
    let Some(cols) = (1..=n).max_by(|&a, &b| area(a).total_cmp(&area(b))) else { return (Vec::new(), 1) };
    let sizes = sizes(cols);
    let rows = n.div_ceil(cols);
    // Cells as wide as the widest picture, and rows as tall as their tallest.
    let cell = sizes.iter().map(|s| s.0).fold(0.0, f64::max).max(200.0).min((w - GAP * (cols - 1) as f64) / cols as f64);
    let tall: Vec<f64> = sizes.chunks(cols).map(|r| r.iter().map(|s| s.1).fold(0.0, f64::max)).collect();
    let mut y = (h - tall.iter().sum::<f64>() - rows as f64 * CAPTION - (rows - 1) as f64 * GAP).max(0.0) / 2.0;
    let mut out = Vec::with_capacity(n);
    for (row, line) in sizes.chunks(cols).enumerate() {
        let x = (w - line.len() as f64 * cell - (line.len() - 1) as f64 * GAP) / 2.0;
        for (i, &(pw, ph)) in line.iter().enumerate() {
            out.push(((x + i as f64 * (cell + GAP) + (cell - pw) / 2.0).round(), (y + tall[row] - ph).round(), pw.round(), ph.round()));
        }
        y += tall[row] + CAPTION + GAP;
    }
    (out, cols)
}

/// The item an arrow key goes to from `at`, by `dx` columns or `dy` rows.
fn arrow(at: usize, n: usize, cols: usize, (dx, dy): (i64, i64)) -> usize {
    let to = at as i64 + dx + dy * cols as i64;
    if to >= 0 && (to as usize) < n {
        to as usize
    } else if dy > 0 && at / cols < n.saturating_sub(1) / cols {
        n - 1
    } else {
        at
    }
}

pub fn toggle(app: &Rc<App>) {
    let open = ONE.with(|one| one.borrow().as_ref().filter(|st| st.borrow().open).cloned());
    match open {
        Some(st) => close(&st),
        None => show(app),
    }
}

fn show(app: &Rc<App>) {
    // Asked before our own window takes the keyboard.
    let mut windows = kit::wm::windows();
    let active = kit::wm::active_window_id();
    let focused = windows.iter().find(|w| Some(w.id) == active).map(|w| w.app_id.clone()).filter(|a| !a.is_empty());
    if let Some(app_id) = &focused {
        windows.retain(|w| &w.app_id == app_id);
    }
    let name = match &focused {
        _ if windows.is_empty() => "No windows open".into(),
        Some(app_id) => app.apps.display_name(app_id),
        None => "All windows".into(),
    };
    let spaces = kit::wm::workspaces();
    let desktop = kit::wm::desktop_windows();
    let output = compositor::focused_output();
    let monitor = crate::screens::for_output(output.as_deref());
    if let Some(old) = ONE.with(|one| one.borrow_mut().take()) {
        let window = old.borrow().window.clone();
        window.destroy();
    }
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Overlay);
    window.set_namespace(Some("alkyon-appwindows"));
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(e, true);
    }
    window.set_exclusive_zone(-1);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_monitor(monitor.as_ref());
    window.add_css_class("alkyon");
    let paint = Paint::new(1, 1);
    paint.set_hexpand(true);
    paint.set_vexpand(true);
    window.set_child(Some(&paint));
    let scale = monitor.as_ref().map_or(1, |m| m.scale_factor()).max(1);
    let items = windows
        .iter()
        .map(|w| Item {
            id: w.id,
            title: w.title.clone(),
            place: match spaces.iter().find(|s| s.id == w.space) {
                Some(s) => format!("Workspace {}", s.idx),
                None if desktop.contains(&w.id) => "Desktop".into(),
                None => "Scratchpad".into(),
            },
            aspect: w.rect.filter(|r| r.2 > 0.0 && r.3 > 0.0).map_or(1.6, |r| r.2 / r.3),
            icon: draw::app_icon(&app.apps, &w.app_id, ICON as i32, scale),
            picture: None,
        })
        .collect();
    let mut fade = Tween::still(0.0);
    if motion::reduced() {
        fade.set(1.0);
    } else {
        fade.go(1.0, glib::monotonic_time(), 200, motion::STANDARD);
    }
    let st = Rc::new(RefCell::new(State { app: app.clone(), window: window.clone(), paint: paint.clone(), open: true, name, items, selected: 0, fade, ticking: false }));
    wire(&st, &window, &paint);
    ONE.with(|one| *one.borrow_mut() = Some(st.clone()));
    // A corner that opens this stays reachable beneath, so going back to it closes again.
    if let Some(geo) = monitor.as_ref().map(|m| m.geometry()) {
        let assigned = app.prefs.borrow().corners_on(output.as_deref().unwrap_or_default());
        window.connect_map(move |w| {
            let Some(surface) = w.surface() else { return };
            let region = cairo::Region::create_rectangle(&cairo::RectangleInt::new(0, 0, geo.width(), geo.height()));
            for (corner, panel) in Corner::ALL.into_iter().zip(assigned) {
                if panel == Panel::Windows {
                    let x = if corner.is_left() { 0 } else { geo.width() - 2 };
                    let y = if corner.is_top() { 0 } else { geo.height() - 2 };
                    let _ = region.subtract_rectangle(&cairo::RectangleInt::new(x, y, 2, 2));
                }
            }
            surface.set_input_region(Some(&region));
        });
    }
    window.present();
    kick(&st);
    let pictures = winshot::capture(windows.into_iter().map(|w| winshot::Want { id: w.id, app_id: w.app_id, title: w.title }).collect());
    let weak = Rc::downgrade(&st);
    glib::spawn_future_local(async move {
        while let Ok(p) = pictures.recv().await {
            let Some(st) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            let texture = gdk::MemoryTexture::new(p.w, p.h, p.format, &glib::Bytes::from_owned(p.data), p.w as usize * 4);
            if let Some(item) = s.items.iter_mut().find(|i| i.id == p.id) {
                item.aspect = p.w as f64 / p.h as f64;
                item.picture = Some(texture.upcast());
                s.paint.queue_draw();
            }
        }
    });
}

fn wire(st: &Shared, window: &gtk::Window, paint: &Paint) {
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
        let by = match key {
            gdk::Key::Left | gdk::Key::ISO_Left_Tab => (-1, 0),
            gdk::Key::Right | gdk::Key::Tab => (1, 0),
            gdk::Key::Up => (0, -1),
            gdk::Key::Down => (0, 1),
            gdk::Key::Escape => {
                close(&st);
                return glib::Propagation::Stop;
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                commit(&st);
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        let to = {
            let s = st.borrow();
            arrow(s.selected, s.items.len(), s.places().1, by)
        };
        select(&st, to);
        glib::Propagation::Stop
    });
    window.add_controller(keys);
    let pointer = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(st);
    pointer.connect_motion(move |_, x, y| {
        let Some(st) = weak.upgrade() else { return };
        let at = st.borrow().at(x, y);
        st.borrow().paint.set_cursor_from_name(at.map(|_| "pointer"));
        if let Some(i) = at {
            select(&st, i);
        }
    });
    paint.add_controller(pointer);
    let click = gtk::GestureClick::new();
    let weak = Rc::downgrade(st);
    click.connect_released(move |_, _, x, y| {
        let Some(st) = weak.upgrade() else { return };
        let at = st.borrow().at(x, y);
        match at {
            Some(i) => {
                select(&st, i);
                commit(&st);
            }
            None => close(&st),
        }
    });
    paint.add_controller(click);
}

fn select(st: &Shared, i: usize) {
    let mut s = st.borrow_mut();
    if s.open && i != s.selected && i < s.items.len() {
        s.selected = i;
        s.paint.queue_draw();
    }
}

fn commit(st: &Shared) {
    let id = {
        let s = st.borrow();
        if !s.open {
            return;
        }
        s.items.get(s.selected).map(|i| i.id)
    };
    if id.is_some() {
        compositor::hold_focus();
    }
    close(st);
    if let Some(id) = id {
        glib::spawn_future_local(async move {
            let _ = gio::spawn_blocking(move || compositor::focus_after_panel(id)).await;
        });
    }
}

fn close(st: &Shared) {
    {
        let mut s = st.borrow_mut();
        if !s.open {
            return;
        }
        s.open = false;
        if motion::reduced() {
            s.fade.set(0.0);
        } else {
            s.fade.go(0.0, glib::monotonic_time(), 130, motion::FAST_EFFECTS);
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
            s.items.clear();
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
    /// The room kept below the pictures: the dock shows through there.
    fn bottom(&self) -> f64 {
        let output = self.window.monitor().map(|m| kit::screens::name(&m)).unwrap_or_default();
        SIDE.max(f64::from(crate::dock::room(&output)[2]) + 16.0)
    }

    fn places(&self) -> (Vec<(f64, f64, f64, f64)>, usize) {
        let (w, h) = (self.paint.width() as f64, self.paint.height() as f64);
        let aspects: Vec<f64> = self.items.iter().map(|i| i.aspect).collect();
        let (mut places, cols) = layout(&aspects, w - 2.0 * SIDE, h - TOP - self.bottom(), w * WIDEST);
        for p in &mut places {
            (p.0, p.1) = (p.0 + SIDE, p.1 + TOP);
        }
        (places, cols)
    }

    fn at(&self, x: f64, y: f64) -> Option<usize> {
        self.places().0.iter().position(|&(px, py, w, h)| x >= px && x <= px + w && y >= py && y <= py + h + CAPTION)
    }

    fn draw(&self, s: &gtk::Snapshot) {
        let now = self.paint.frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        let (w, h) = (self.paint.width() as f64, self.paint.height() as f64);
        if fade < 0.003 {
            return;
        }
        let pal = self.app.palette_at(now);
        let cfg = &self.app.cfg;
        let center = pango::Alignment::Center;
        s.push_opacity(fade);
        draw::fill(s, &draw::round(0.0, 0.0, w, h, 0.0), pal.body.alpha(0.82));
        let title = if self.items.is_empty() { h / 2.0 } else { TOP / 2.0 + 8.0 };
        draw::text(s, &self.paint, cfg, &self.name, 28.0, Face::Text(650), pal.ink_main, SIDE, title, w - 2.0 * SIDE, center);
        let radius = 14.0 * self.app.round();
        for (i, (item, (x, y, pw, ph))) in self.items.iter().zip(self.places().0).enumerate() {
            let shape = draw::round(x, y, pw, ph, radius);
            s.push_rounded_clip(&shape);
            match &item.picture {
                Some(t) => s.append_texture(t, &graphene::Rect::new(x as f32, y as f32, pw as f32, ph as f32)),
                None => {
                    draw::fill(s, &shape, pal.body.alpha(1.0).mix(pal.ink_main, 0.92));
                    let size = ICON.min(pw).min(ph);
                    let (ix, iy) = ((x + (pw - size) / 2.0).round(), (y + (ph - size) / 2.0).round());
                    match &item.icon {
                        Some(p) => draw::paintable(s, p, ix, iy, size),
                        None => draw::monogram(s, &self.paint, cfg, &self.name, ix, iy, size, pal.raised, pal.ink_main),
                    }
                }
            }
            s.pop();
            if i == self.selected {
                let ring = draw::round(x - 4.0, y - 4.0, pw + 8.0, ph + 8.0, radius + 4.0);
                s.append_border(&ring, &[2.0; 4], &[pal.ink_main.rgba(); 4]);
            }
            let cw = pw.max(200.0);
            let cx = x + (pw - cw) / 2.0;
            draw::text(s, &self.paint, cfg, &item.title, 13.0, Face::Text(520), pal.ink_main, cx, y + ph + 18.0, cw, center);
            draw::text(s, &self.paint, cfg, &item.place, 12.0, Face::Text(450), pal.ink_meta, cx, y + ph + 37.0, cw, center);
        }
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_the_area_without_overlapping_and_keep_their_shape() {
        for n in 1..=12 {
            let aspects: Vec<f64> = (0..n).map(|i| [1.6, 0.6, 2.4][i % 3]).collect();
            let (places, cols) = layout(&aspects, 1800.0, 900.0, 880.0);
            assert_eq!(places.len(), n);
            assert!(cols >= 1 && cols <= n);
            for (i, &(x, y, w, h)) in places.iter().enumerate() {
                assert!(x >= 0.0 && y >= 0.0 && x + w <= 1801.0 && y + h + CAPTION <= 901.0, "{n}: {i}");
                assert!(w <= 880.0 && (w / h - aspects[i]).abs() < 0.05);
                for &(x2, y2, w2, h2) in &places[i + 1..] {
                    assert!(x + w <= x2 || x2 + w2 <= x || y + h <= y2 || y2 + h2 <= y, "{n}: {i} overlaps");
                }
            }
        }
    }

    #[test]
    fn the_column_count_makes_the_pictures_largest() {
        assert_eq!(layout(&[1.6; 2], 1800.0, 900.0, 880.0).1, 2);
        assert_eq!(layout(&[1.6; 4], 1800.0, 1000.0, 880.0).1, 2);
        assert_eq!(layout(&[0.5; 4], 1800.0, 900.0, 880.0).1, 4);
        assert!(layout(&[], 1800.0, 900.0, 880.0).0.is_empty());
    }

    #[test]
    fn arrows_move_through_the_grid_and_stop_at_its_edges() {
        assert_eq!(arrow(0, 5, 3, (-1, 0)), 0);
        assert_eq!(arrow(2, 5, 3, (1, 0)), 3);
        assert_eq!(arrow(1, 5, 3, (0, 1)), 4);
        assert_eq!(arrow(2, 5, 3, (0, 1)), 4, "a short last row takes it at its end");
        assert_eq!(arrow(4, 5, 3, (0, 1)), 4);
        assert_eq!(arrow(4, 5, 3, (0, -1)), 1);
    }
}
