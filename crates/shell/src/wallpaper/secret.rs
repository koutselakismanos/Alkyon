//! A short animation on the bundled background. Input comes only from the focused desktop.
use super::{Frame, Rgb};
use gtk::{gdk, glib, graphene, prelude::*};
use kit::motion;

const CODE: [gdk::Key; 10] = [
    gdk::Key::Up,
    gdk::Key::Up,
    gdk::Key::Down,
    gdk::Key::Down,
    gdk::Key::Left,
    gdk::Key::Right,
    gdk::Key::Left,
    gdk::Key::Right,
    gdk::Key::b,
    gdk::Key::a,
];

#[derive(Default)]
pub(crate) struct Sequence {
    matched: usize,
    last: i64,
}

impl Sequence {
    pub(crate) fn press(&mut self, key: gdk::Key, now: i64) -> bool {
        if now - self.last > 1_500_000 {
            self.matched = 0;
        }
        self.last = now;
        self.matched = if CODE[self.matched] == key {
            self.matched + 1
        } else if key == gdk::Key::Up {
            if self.matched == 2 { 2 } else { 1 }
        } else {
            0
        };
        if self.matched != CODE.len() {
            return false;
        }
        self.matched = 0;
        true
    }
}

pub(super) fn listen(walls: &std::rc::Rc<super::Wallpapers>, window: &gtk::Window, output: &str) {
    let sequence = std::rc::Rc::new(std::cell::RefCell::new(Sequence::default()));
    let reset = sequence.clone();
    window.connect_is_active_notify(move |_| *reset.borrow_mut() = Sequence::default());
    let keys = gtk::EventControllerKey::new();
    let weak = std::rc::Rc::downgrade(walls);
    let output = output.to_owned();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if mods.intersects(gtk::accelerator_get_default_mod_mask()) {
            *sequence.borrow_mut() = Sequence::default();
        } else if sequence
            .borrow_mut()
            .press(key.to_lower(), glib::monotonic_time())
            && let Some(walls) = weak.upgrade()
        {
            let animate = kit::prefs::flag(&walls.prefs.borrow(), "desktop_motion", true);
            walls.reveal(&output, animate);
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}

#[derive(Clone)]
pub(super) struct Reveal {
    start: i64,
    base: Rgb,
    ink: Rgb,
    still: bool,
}

impl Reveal {
    pub(super) fn new(now: i64, accent: Option<Rgb>, animate: bool) -> Self {
        let tones = accent
            .map(kit::theme::wallpaper_tones)
            .unwrap_or_else(|| super::LAYERS.map(String::from));
        let color = |i: usize| Rgb::hex(&tones[i]).unwrap();
        Self {
            start: now,
            base: color(0),
            ink: color(8),
            still: !animate,
        }
    }

    pub(super) fn active(&self, now: i64) -> bool {
        now - self.start < if self.still { 1_800_000 } else { 3_400_000 }
    }

    pub(super) fn draw(&self, s: &gtk::Snapshot, frame: &Frame, w: f64, h: f64, now: i64) {
        let time = (now - self.start).max(0) as f64 / 1e6;
        // Map the SVG's viewBox through both the user's crop and this monitor's span.
        let fit = frame.fit(w, h, 1.0);
        let (x, y, cw, ch) = kit::wallfocus::crop(
            (2000., 1125.),
            (frame.texture.width() as f64, frame.texture.height() as f64),
            frame.focus,
        );
        let scale = fit.width() as f64 / (cw * 2000.);
        let ox = fit.x() as f64 - x * 2000. * scale;
        let oy = fit.y() as f64 - y / ch * fit.height() as f64;
        s.save();
        s.translate(&graphene::Point::new(ox as f32, oy as f32));
        s.scale(scale as f32, scale as f32);
        if !self.still && time < 0.72 {
            // The dots of the two i's in Still.svg.
            for (cx, delay) in [(967.625, 0.18), (1055.125, 0.37)] {
                let blink = (1.0 - ((time - delay) / 0.16).abs()).max(0.);
                if blink <= 0. {
                    continue;
                }
                let ry = 6.78 - 5.4 * motion::STANDARD.at(blink);
                s.append_color(
                    &self.base.rgba(),
                    &graphene::Rect::new(cx as f32 - 8., 517.8, 16., 16.),
                );
                crate::draw::fill(
                    s,
                    &crate::draw::round(cx - 6.78, 526.19 - ry, 13.56, ry * 2., ry),
                    self.ink,
                );
            }
        }
        let fade = if self.still {
            1.
        } else {
            motion::STANDARD.at(((time - 0.65) / 0.25)
                .min((3.4 - time) / 0.45)
                .clamp(0., 1.))
        };
        if fade > 0. {
            s.push_opacity(fade);
            s.append_color(
                &self.base.rgba(),
                &graphene::Rect::new(889., 496., 222., 132.),
            );
            let (cells, cols, rows) = kit::pixel::cells("alkyon");
            for (col, row) in cells {
                let x = 1000. + (col as f64 - cols as f64 / 2.) * 11.;
                let y = 562.5 + (row as f64 - rows as f64 / 2.) * 11.;
                if row == 0 && matches!(col, 6 | 13) {
                    let (dx, dy, squash) = if self.still {
                        (0., 0., 0.)
                    } else {
                        hop(time, if col == 6 { 1. } else { -1. })
                    };
                    let (width, height) = (11. * (1. + squash), 11. / (1. + squash));
                    s.append_color(
                        &self.ink.rgba(),
                        &graphene::Rect::new(
                            (x + dx + (11. - width) / 2.) as f32,
                            (y + dy + 11. - height) as f32,
                            width as f32,
                            height as f32,
                        ),
                    );
                } else {
                    s.append_color(
                        &Rgb::new(0.94, 0.95, 0.97).rgba(),
                        &graphene::Rect::new(x as f32, y as f32, 11., 11.),
                    );
                }
            }
            if !self.still && !kit::effects::reduced() {
                sparks(s, time, self.ink);
            }
            s.pop();
        }
        s.restore();
    }
}

// The two dots wind up, collide halfway, then bounce home. Coordinates are
// relative to their resting pixels. Squash preserves each dot's area.
fn hop(time: f64, direction: f64) -> (f64, f64, f64) {
    let t = time - 1.05;
    if t < 0. {
        return (0., 0., 0.);
    }
    if t < 0.2 {
        return (0., 0., 0.6 * (std::f64::consts::PI * t / 0.2).sin());
    }
    if t < 0.6 {
        let u = (t - 0.2) / 0.4;
        return (direction * 33. * u, -58. * u * (2. - u), 0.);
    }
    let u = ((t - 0.6) / 0.42).min(1.);
    if u < 1. {
        return (
            direction * 33. * (1. - u),
            -58. * (1. - u * u),
            -0.35 * (1. - u * 5.).max(0.),
        );
    }
    let mut rest = t - 1.02;
    for (duration, height) in [(0.34, 19.), (0.22, 7.), (0.14, 2.)] {
        if rest < duration {
            let u = rest / duration;
            return (
                0.,
                -4. * height * u * (1. - u),
                0.45 * (height / 19.) * (1. - u * 5.).max(0.),
            );
        }
        rest -= duration;
    }
    (0., 0., 0.)
}

fn sparks(s: &gtk::Snapshot, time: f64, ink: Rgb) {
    let u = (time - 1.65) / 0.48;
    if !(0.0..1.0).contains(&u) {
        return;
    }
    let reach = 1. - (1. - u).powi(3);
    // The i dots occupy columns 6 and 13 of the 18-column pixel wordmark.
    for (dx, dy) in [(-50., -32.), (-14., -64.), (34., -50.), (58., -5.)] {
        let x = 1011. + dx * reach;
        let y = 460.5 + dy * reach + 16. * u * u;
        let r = (5. * (1. - u)).ceil() as f32;
        for (i, j) in [(0., 0.), (0., 1.), (0., -1.), (1., 0.), (-1., 0.)] {
            s.append_color(
                &ink.alpha(1. - u * u).rgba(),
                &graphene::Rect::new(x as f32 + (i - 0.5) * r, y as f32 + (j - 0.5) * r, r, r),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dots_meet_edge_to_edge_and_land_before_the_logo_returns() {
        let (cells, width, _) = kit::pixel::cells("alkyon");
        assert_eq!(width, 18);
        assert!(cells.contains(&(6, 0)) && cells.contains(&(13, 0)));
        let left = hop(1.65, 1.);
        let right = hop(1.65, -1.);
        assert!((77. + right.0 - left.0 - 11.).abs() < 1e-6);
        assert_eq!(left.1, right.1);
        for side in [-1., 1.] {
            assert_eq!(hop(0.9, side), (0., 0., 0.));
            assert_eq!(hop(2.95, side), (0., 0., 0.));
        }
    }

    #[test]
    fn animation_and_reduced_motion_card_both_expire() {
        let full = Reveal::new(100, None, true);
        assert!(full.active(3_400_099));
        assert!(!full.active(3_400_100));
        let short = Reveal::new(100, Rgb::hex("#eff1f5"), false);
        assert!(short.still);
        assert!(!short.active(1_800_100));
    }

    #[test]
    fn sequence_requires_the_whole_code_and_expires() {
        let mut state = Sequence::default();
        for key in CODE[..9].iter().copied() {
            assert!(!state.press(key, 0));
        }
        assert!(!state.press(gdk::Key::a, 2_000_000));
        for key in CODE[..5].iter().copied() {
            assert!(!state.press(key, 2_000_000));
        }
        assert!(!state.press(gdk::Key::x, 2_000_000));
        assert!(
            CODE.into_iter()
                .enumerate()
                .all(|(i, key)| state.press(key, 2_000_000) == (i == 9))
        );
        assert!(!state.press(gdk::Key::a, 2_000_000));
    }
}
