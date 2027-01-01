//! What shows at the cursor: a line under a word that was just fixed, and the other words to pick
//! from once the cursor rests at one that looks wrong. The compositor places it, as an input
//! method's popup, below the line that is written in.

use super::Typist;
use gtk::{cairo, pango};
use kit::paint;
use kit::palette::Rgb;
use serde_json::Value;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1::{self as fine, WpFractionalScaleV1}};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use wayland_protocols_misc::zwp_input_method_v2::client::{zwp_input_method_v2::ZwpInputMethodV2, zwp_input_popup_surface_v2::{self as popup, ZwpInputPopupSurfaceV2}};

const FRAME: Duration = Duration::from_millis(16);
const IN: f64 = 0.14;
/// How long the line under a fixed word stays, and how long it takes to come and go.
const LINE: f64 = 1.1;
const LINE_IN: f64 = 0.18;
const LINE_OUT: f64 = 0.4;
/// Wider than what is left of the screen after any cursor.
const STRIP: f64 = 4096.0;
/// Room around the pill for its shadow, which mostly falls below it. What is left of it keeps it
/// away from the cursor.
const EDGE: f64 = 8.0;
const TOP: f64 = 6.0;
const BELOW: f64 = 22.0;
const H: f64 = 34.0;
const CHIP: f64 = 26.0;
const INSET: f64 = (H - CHIP) / 2.0;

/// The shell's colours and fonts.
#[derive(Clone)]
pub struct Look {
    body: Rgb,
    ink: Rgb,
    meta: Rgb,
    accent: Rgb,
    on_accent: Rgb,
    font: String,
    round: f64,
    still: bool,
}

impl Default for Look {
    fn default() -> Self {
        let grey = |v: f64| Rgb::new(v, v, v);
        Look { body: grey(0.07), ink: grey(0.95), meta: grey(0.62), accent: grey(0.9), on_accent: grey(0.07), font: "Sans".into(), round: 1.0, still: false }
    }
}

impl Look {
    pub fn read(v: &Value) -> Look {
        let plain = Look::default();
        let rgb = |k: &str, d: Rgb| v[k].as_array().and_then(|a| Some(Rgb::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?))).unwrap_or(d);
        Look {
            body: rgb("body", plain.body),
            ink: rgb("ink", plain.ink),
            meta: rgb("meta", plain.meta),
            accent: rgb("accent", plain.accent),
            on_accent: rgb("on_accent", plain.on_accent),
            font: v["font"].as_str().unwrap_or(&plain.font).into(),
            round: v["round"].as_f64().unwrap_or(1.0),
            still: v["still"].as_bool().unwrap_or(false),
        }
    }
}

/// The pill laid out: its size with the room around it, and each chip's place, key and text.
struct Pill {
    w: f64,
    h: f64,
    spots: Vec<(f64, f64)>,
    chips: Vec<(bool, pango::Layout, pango::Layout, bool, bool)>,
}

impl Look {
    fn text(&self, cr: &cairo::Context, text: &str, font: &str, px: f64, weight: i32) -> pango::Layout {
        let l = paint::layout(cr, text, font);
        let mut font = pango::FontDescription::from_string(font);
        font.set_absolute_size(px * pango::SCALE as f64);
        font.set_variations(Some(&format!("wght={weight}")));
        l.set_font_description(Some(&font));
        l
    }

    fn pill(&self, chips: &[Chip]) -> Option<Pill> {
        let blank = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok()?;
        let cr = cairo::Context::new(&blank).ok()?;
        let (mut x, mut spots, mut laid) = (EDGE + INSET, Vec::new(), Vec::new());
        for chip in chips {
            let key = self.text(&cr, &chip.key, "Rubik", 11.0, 500);
            let text = self.text(&cr, &chip.text, &self.font, 14.0, 420);
            let gap = if chip.key.is_empty() { 0.0 } else { 6.0 };
            let w = 9.0 + f64::from(key.pixel_size().0) + gap + f64::from(text.pixel_size().0) + 11.0;
            spots.push((x, w));
            laid.push((chip.sure, key, text, chip.filled, chip.key.is_empty()));
            x += w + 2.0;
        }
        Some(Pill { w: x - 2.0 + INSET + EDGE, h: TOP + H + BELOW, spots, chips: laid })
    }

    /// A quiet grey, or white in light mode, which the words stand out from.
    fn show(&self, cr: &cairo::Context, pill: &Pill, hover: Option<usize>) {
        let light = self.body.light();
        let hex = |s: &str| Rgb::hex(s).unwrap_or(self.ink);
        let (body, ink, meta) = if light { (hex("#ffffff"), hex("#1d2026"), hex("#8f95a1")) } else { (hex("#2a2d36"), hex("#f1f2f5"), hex("#8f95a1")) };
        let strong = middle(self.accent);
        let (sure, on) = if light { (strong, hex("#ffffff")) } else { (strong.mix(hex("#ffffff"), 0.42), hex("#0e1a30")) };
        let fill = |c: Rgb, a: f64| cr.set_source_rgba(c.r, c.g, c.b, a);
        let wide = pill.w - 2.0 * EDGE;
        let r = (H / 2.0 * self.round).min(H / 2.0);
        // A shape's blurred shadow, `by` below it and reaching `out` past its edge and as far in.
        let shadow = |by: f64, shrink: f64, out: f64, dark: f64| {
            let steps = (out * 2.0) as i32;
            for i in 0..steps {
                let t = (f64::from(i) + 0.5) / f64::from(steps);
                let d = out - 2.0 * out * t - shrink;
                // The layers add up to a soft step from nothing to `dark`.
                fill(Rgb::new(0.0, 0.0, 0.0), dark * (std::f64::consts::PI * t).sin() * std::f64::consts::FRAC_PI_2 / f64::from(steps));
                paint::rounded(cr, EDGE - d, TOP + by - d, wide + 2.0 * d, H + 2.0 * d, (r + d).max(0.0));
                let _ = cr.fill();
            }
        };
        shadow(9.0, 4.0, 12.0, if light { 0.2 } else { 0.36 });
        shadow(1.0, 0.0, 3.0, if light { 0.1 } else { 0.22 });
        if light {
            fill(Rgb::new(0.0, 0.0, 0.0), 0.09);
            paint::rounded(cr, EDGE - 1.0, TOP - 1.0, wide + 2.0, H + 2.0, r + 1.0);
            let _ = cr.fill();
        }
        // One that is all there is fills the pill.
        let whole = pill.chips.len() == 1 && pill.chips[0].0;
        fill(if whole { sure } else { body }, 1.0);
        paint::rounded(cr, EDGE, TOP, wide, H, r);
        let _ = cr.fill();
        for (i, ((is_sure, key, text, filled, label), (x, w))) in pill.chips.iter().zip(&pill.spots).enumerate() {
            // A chip with no key only says something.
            let over = hover == Some(i) && !label;
            let (word, number) = if *is_sure { (on, on) } else if *label { (meta, meta) } else { (ink, meta) };
            if *is_sure && !whole {
                fill(sure, 1.0);
            } else {
                fill(word, if over { 0.16 } else if *filled { 0.1 } else { 0.0 });
            }
            paint::rounded(cr, *x, TOP + INSET, *w, CHIP, (r - INSET).max(0.0));
            let _ = cr.fill();
            let put = |t: &pango::Layout, x: f64| {
                cr.move_to(x, TOP + (H - f64::from(t.pixel_size().1)) / 2.0);
                paint::show(cr, t);
            };
            fill(number, if *is_sure { 0.75 } else { 1.0 });
            put(key, x + 9.0);
            fill(word, 1.0);
            put(text, x + 9.0 + f64::from(key.pixel_size().0) + if *label { 0.0 } else { 6.0 });
        }
    }
}

/// One thing to pick: the key for it and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub key: String,
    pub text: String,
    /// The space bar takes this one as well.
    pub sure: bool,
    /// Stands on a faint pill even away from the mouse.
    pub filled: bool,
}

enum Shown {
    Nothing,
    /// A line under a word that ends `away` before the cursor, in a strip that starts far to the
    /// left. Where in there it goes isn't known before the compositor has placed the strip, and
    /// stays as it is once more is typed.
    Line { since: Instant, width: f64, away: f64, x: Option<f64>, text: String },
    Chips { since: Instant, chips: Vec<Chip>, hover: Option<usize> },
}

pub struct Bubble {
    shm: wl_shm::WlShm,
    surface: wl_surface::WlSurface,
    _popup: ZwpInputPopupSurfaceV2,
    shown: Shown,
    /// Where each chip is, from left to right.
    spots: Vec<(f64, f64)>,
    /// How many pixels a unit has, which may be one and a half, and what fits them together.
    scale: f64,
    fit: Option<WpViewport>,
    _fine: Option<WpFractionalScaleV1>,
    /// The height of the cursor, which tells the size of the text.
    tall: f64,
    next: Option<Instant>,
    pub look: Look,
}

impl Bubble {
    pub fn new(compositor: &wl_compositor::WlCompositor, shm: &wl_shm::WlShm, sharp: Option<(&WpViewporter, &WpFractionalScaleManagerV1)>, method: &ZwpInputMethodV2, qh: &QueueHandle<Typist>) -> Bubble {
        let surface = compositor.create_surface(qh, ());
        let (fit, fine) = sharp.map(|(v, f)| (v.get_viewport(&surface, qh, ()), f.get_fractional_scale(&surface, qh, ()))).unzip();
        let popup = method.get_input_popup_surface(&surface, qh, ());
        Bubble { shm: shm.clone(), surface, _popup: popup, shown: Shown::Nothing, spots: Vec::new(), scale: 1.0, fit, _fine: fine, tall: 18.0, next: None, look: Look::default() }
    }

    /// When it wants to be drawn again.
    pub fn due(&self) -> Option<Instant> {
        self.next
    }

    pub fn hide(&mut self, qh: &QueueHandle<Typist>) {
        if !matches!(self.shown, Shown::Nothing) {
            self.shown = Shown::Nothing;
            self.draw(qh);
        }
    }

    /// Hides the words to pick, but lets a line under a fix run out.
    pub fn close(&mut self, qh: &QueueHandle<Typist>) {
        if matches!(self.shown, Shown::Chips { .. }) {
            self.hide(qh);
        }
    }

    /// Marks `word`, the last one like it in the text `before` the cursor.
    pub fn mark(&mut self, word: &str, before: &str, qh: &QueueHandle<Typist>) {
        let Some(at) = before.rfind(word).map(|i| i + word.len()) else { return };
        // What the app writes with isn't known; most text is about this wide for its height.
        let px = self.tall * 0.74;
        let (width, away) = (self.measure(word, px), self.measure(&before[at..], px));
        self.shown = Shown::Line { since: Instant::now(), width, away, x: None, text: before.into() };
        self.draw(qh);
    }

    /// The compositor put the popup so that the cursor is at `x` in it.
    fn placed(&mut self, cursor: f64, qh: &QueueHandle<Typist>) {
        if let Shown::Line { since, width, away, x, text } = &mut self.shown
            && !text.is_empty() {
            let to = cursor - *away - width.ceil();
            if *x != Some(to) && to >= 0.0 {
                if x.replace(to).is_none() { *since = Instant::now(); }
                self.draw(qh);
            }
        }
    }

    /// The line stays where it is when the cursor moves on, but not on another line of text.
    pub fn moved(&mut self, before: &str, qh: &QueueHandle<Typist>) {
        let Shown::Line { text, .. } = &mut self.shown else { return };
        if before.is_empty() || before.ends_with('\n') {
            self.hide(qh);
        } else if text != before {
            text.clear();
        }
    }

    pub fn offer(&mut self, chips: Vec<Chip>, qh: &QueueHandle<Typist>) {
        self.shown = Shown::Chips { since: Instant::now(), chips, hover: None };
        self.draw(qh);
    }

    /// The chip at `x`, in the popup's own units.
    pub fn at(&self, x: f64, y: f64) -> Option<usize> {
        let inside = (TOP..TOP + H).contains(&y);
        self.spots.iter().position(|(from, w)| inside && (*from..from + w).contains(&x))
    }

    pub fn point(&mut self, at: Option<usize>, qh: &QueueHandle<Typist>) {
        if let Shown::Chips { hover, .. } = &mut self.shown
            && std::mem::replace(hover, at) != at {
            self.draw(qh);
        }
    }

    fn measure(&self, text: &str, px: f64) -> f64 {
        cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok().and_then(|s| cairo::Context::new(&s).ok())
            .map_or(0.0, |cr| self.look.text(&cr, text, &self.look.font, px, 400).pixel_size().0.into())
    }

    pub fn draw(&mut self, qh: &QueueHandle<Typist>) {
        self.next = None;
        let now = Instant::now();
        let again = now + FRAME;
        match &self.shown {
            Shown::Nothing => {
                self.surface.attach(None, 0, 0);
                self.surface.commit();
                self.spots.clear();
            }
            Shown::Line { since, width, x, .. } => {
                let t = (now - *since).as_secs_f64();
                if t >= LINE || *width < 2.0 {
                    self.shown = Shown::Nothing;
                    return self.draw(qh);
                }
                let (w, accent) = (width.ceil(), middle(self.look.accent));
                let come = if self.look.still { 1.0 } else { ease(t / LINE_IN) };
                let go = ((LINE - t) / LINE_OUT).clamp(0.0, 1.0);
                // A popup starts at the cursor, unless it's so wide that it has to move left.
                let image = self.image(STRIP, 2.0, |cr| {
                    let Some(x) = *x else {
                        // Something has to be there for it to be shown at all.
                        cr.set_source_rgba(accent.r, accent.g, accent.b, 0.01);
                        let _ = cr.paint();
                        return;
                    };
                    // It starts at the cursor and runs back over the word.
                    let from = x + w * (1.0 - come);
                    let fade = cairo::LinearGradient::new(from, 0.0, x + w, 0.0);
                    let stop = |at, a| fade.add_color_stop_rgba(at, accent.r, accent.g, accent.b, a);
                    stop(0.0, 0.0);
                    stop((8.0 / w).min(0.5), go);
                    stop(1.0, go);
                    let _ = cr.set_source(&fade);
                    paint::rounded(cr, from, 0.0, x + w - from, 2.0, 1.0);
                    let _ = cr.fill();
                });
                self.put(&self.surface, image, qh);
                self.next = Some(if come < 1.0 || go < 1.0 { again } else { *since + Duration::from_secs_f64(LINE - LINE_OUT) }.max(again));
            }
            Shown::Chips { since, chips, hover } => {
                let come = if self.look.still { 1.0 } else { ease((now - *since).as_secs_f64() / IN) };
                let Some(pill) = self.look.pill(chips) else { return };
                let image = self.image(pill.w, pill.h, |cr| {
                    cr.push_group();
                    self.look.show(cr, &pill, *hover);
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(come);
                });
                let spots = pill.spots;
                self.put(&self.surface, image, qh);
                self.spots = spots;
                self.next = (come < 1.0).then_some(again);
            }
        }
    }

    fn image(&self, w: f64, h: f64, draw: impl FnOnce(&cairo::Context)) -> Option<cairo::ImageSurface> {
        let k = self.scale;
        let image = cairo::ImageSurface::create(cairo::Format::ARgb32, (w.ceil() * k).round() as i32, (h.ceil() * k).round() as i32).ok()?;
        let cr = cairo::Context::new(&image).ok()?;
        cr.scale(k, k);
        draw(&cr);
        Some(image)
    }

    fn put(&self, surface: &wl_surface::WlSurface, image: Option<cairo::ImageSurface>, qh: &QueueHandle<Typist>) {
        let Some(mut image) = image else { return };
        let (w, h, stride) = (image.width(), image.height(), image.stride());
        image.flush();
        let Ok(data) = image.data() else { return };
        // SAFETY: the name is a valid C string, and a descriptor it returns is ours alone.
        let file: OwnedFd = unsafe {
            let fd = libc::memfd_create(c"alkyon-correct".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 { return; }
            OwnedFd::from_raw_fd(fd)
        };
        let mut file = std::fs::File::from(file);
        if file.write_all(&data).is_err() {
            return;
        }
        let pool = self.shm.create_pool(file.as_fd(), stride * h, qh, ());
        let buffer = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        if let Some(fit) = &self.fit {
            fit.set_destination((f64::from(w) / self.scale).round() as i32, (f64::from(h) / self.scale).round() as i32);
        }
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        surface.commit();
    }
}

/// `c` neither too light for a white page nor too dark for a black one, as the app's isn't known.
/// One with hardly any colour in it, as from a grey wallpaper, makes way for blue.
fn middle(c: Rgb) -> Rgb {
    let (most, least) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    if most - least < 0.2 {
        return Rgb::hex("#2f6fe4").unwrap_or(c);
    }
    let luma = 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
    let to = |v: f64| if luma > 0.5 { v * 0.5 / luma } else if luma < 0.3 { v + (1.0 - v) * (0.3 - luma) / (1.0 - luma) } else { v };
    Rgb::new(to(c.r), to(c.g), to(c.b))
}

fn ease(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Typist {
    fn event(_: &mut Self, b: &wl_buffer::WlBuffer, e: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = e {
            b.destroy();
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for Typist {
    fn event(t: &mut Self, _: &WpFractionalScaleV1, e: fine::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let fine::Event::PreferredScale { scale } = e
            && let Some(b) = &mut t.bubble {
            let to = (f64::from(scale) / 120.0).max(1.0);
            if std::mem::replace(&mut b.scale, to) != to && !matches!(b.shown, Shown::Nothing) {
                b.draw(qh);
            }
        }
    }
}

impl Dispatch<ZwpInputPopupSurfaceV2, ()> for Typist {
    fn event(t: &mut Self, _: &ZwpInputPopupSurfaceV2, e: popup::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let popup::Event::TextInputRectangle { x, height, .. } = e
            && let Some(b) = &mut t.bubble {
            if (8..=120).contains(&height) {
                b.tall = height.into();
            }
            b.placed(x.into(), qh);
        }
    }
}

delegate_noop!(Typist: ignore wl_compositor::WlCompositor);
delegate_noop!(Typist: ignore wl_surface::WlSurface);
delegate_noop!(Typist: ignore WpViewporter);
delegate_noop!(Typist: ignore WpViewport);
delegate_noop!(Typist: ignore WpFractionalScaleManagerV1);
delegate_noop!(Typist: ignore wl_shm::WlShm);
delegate_noop!(Typist: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Typist: ignore wayland_client::protocol::wl_region::WlRegion);
