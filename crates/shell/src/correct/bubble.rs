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
use wayland_protocols_misc::zwp_input_method_v2::client::{zwp_input_method_v2::ZwpInputMethodV2, zwp_input_popup_surface_v2::{self as popup, ZwpInputPopupSurfaceV2}};

const FRAME: Duration = Duration::from_millis(16);
const IN: f64 = 0.14;
/// How long the line under a fixed word stays, and how long it takes to come and go.
const LINE: f64 = 1.1;
const LINE_IN: f64 = 0.18;
const LINE_OUT: f64 = 0.4;
/// Wider than what is left of the screen after any cursor.
const STRIP: f64 = 4096.0;
/// Room around the pill for its shadow.
const EDGE: f64 = 14.0;
const TOP: f64 = 5.0;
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

/// One thing to pick: the key for it and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub key: String,
    pub text: String,
    /// The space bar takes this one as well.
    pub sure: bool,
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
    scale: i32,
    /// The height of the cursor, which tells the size of the text.
    tall: f64,
    next: Option<Instant>,
    pub look: Look,
}

impl Bubble {
    pub fn new(compositor: &wl_compositor::WlCompositor, shm: &wl_shm::WlShm, method: &ZwpInputMethodV2, qh: &QueueHandle<Typist>) -> Bubble {
        let surface = compositor.create_surface(qh, ());
        let popup = method.get_input_popup_surface(&surface, qh, ());
        Bubble { shm: shm.clone(), surface, _popup: popup, shown: Shown::Nothing, spots: Vec::new(), scale: 1, tall: 18.0, next: None, look: Look::default() }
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
            .map_or(0.0, |cr| self.text(&cr, text, px, 400).pixel_size().0.into())
    }

    fn text(&self, cr: &cairo::Context, text: &str, px: f64, weight: i32) -> pango::Layout {
        let l = paint::layout(cr, text, &self.look.font);
        let mut font = pango::FontDescription::from_string(&self.look.font);
        font.set_absolute_size(px * pango::SCALE as f64);
        font.set_variations(Some(&format!("wght={weight}")));
        l.set_font_description(Some(&font));
        l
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
                let Ok(blank) = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1) else { return };
                let Ok(cr) = cairo::Context::new(&blank) else { return };
                let (mut x, mut spots, mut laid) = (EDGE + INSET, Vec::new(), Vec::new());
                for chip in chips {
                    let key = self.text(&cr, &chip.key, 11.0, 560);
                    let text = self.text(&cr, &chip.text, 14.0, 480);
                    let w = 9.0 + f64::from(key.pixel_size().0) + 6.0 + f64::from(text.pixel_size().0) + 11.0;
                    spots.push((x, w));
                    laid.push((chip, *spots.last().unwrap_or(&(0.0, 0.0))));
                    x += w + 2.0;
                }
                let (w, h) = (x - 2.0 + INSET + EDGE, TOP + H + EDGE + 6.0);
                let l = &self.look;
                let image = self.image(w, h, |cr| {
                    cr.push_group();
                    let r = (H / 2.0 * l.round).min(H / 2.0);
                    // A soft shadow, as a stack of faint shapes.
                    for i in 0..10 {
                        let d = f64::from(i) * 1.3;
                        cr.set_source_rgba(0.0, 0.0, 0.0, if l.body.light() { 0.016 } else { 0.034 });
                        paint::rounded(cr, EDGE - d, TOP + 4.0 - d, w - 2.0 * EDGE + 2.0 * d, H + 2.0 * d, r + d);
                        let _ = cr.fill();
                    }
                    let fill = |c: Rgb, a: f64| cr.set_source_rgba(c.r, c.g, c.b, a);
                    if l.body.light() {
                        cr.set_source_rgba(0.0, 0.0, 0.0, 0.1);
                        paint::rounded(cr, EDGE - 1.0, TOP - 1.0, w - 2.0 * EDGE + 2.0, H + 2.0, r + 1.0);
                        let _ = cr.fill();
                    }
                    fill(l.body, 1.0);
                    paint::rounded(cr, EDGE, TOP, w - 2.0 * EDGE, H, r);
                    let _ = cr.fill();
                    for (i, (chip, (x, w))) in laid.iter().enumerate() {
                        let over = *hover == Some(i);
                        let (ink, meta) = if chip.sure { (l.on_accent, l.on_accent) } else { (l.ink, l.meta) };
                        if chip.sure || over {
                            if chip.sure { fill(l.accent, if over { 0.88 } else { 1.0 }) } else { fill(l.ink, 0.1) }
                            paint::rounded(cr, *x, TOP + INSET, *w, CHIP, (r - INSET).max(0.0));
                            let _ = cr.fill();
                        }
                        let key = self.text(cr, &chip.key, 11.0, 560);
                        let text = self.text(cr, &chip.text, 14.0, 480);
                        let put = |t: &pango::Layout, x: f64| {
                            cr.move_to(x, TOP + (H - f64::from(t.pixel_size().1)) / 2.0);
                            paint::show(cr, t);
                        };
                        fill(meta, if chip.sure { 0.75 } else { 1.0 });
                        put(&key, x + 9.0);
                        fill(ink, 1.0);
                        put(&text, x + 9.0 + f64::from(key.pixel_size().0) + 6.0);
                    }
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(come);
                });
                self.put(&self.surface, image, qh);
                self.spots = spots;
                self.next = (come < 1.0).then_some(again);
            }
        }
    }

    fn image(&self, w: f64, h: f64, draw: impl FnOnce(&cairo::Context)) -> Option<cairo::ImageSurface> {
        let k = self.scale;
        let image = cairo::ImageSurface::create(cairo::Format::ARgb32, w.ceil() as i32 * k, h.ceil() as i32 * k).ok()?;
        let cr = cairo::Context::new(&image).ok()?;
        cr.scale(k.into(), k.into());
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
            let fd = libc::memfd_create(c"digit-correct".as_ptr(), libc::MFD_CLOEXEC);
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
        surface.set_buffer_scale(self.scale);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        surface.commit();
    }
}

/// `c` neither too light for a white page nor too dark for a black one, as the app's isn't known.
fn middle(c: Rgb) -> Rgb {
    let luma = 0.3 * c.r + 0.59 * c.g + 0.11 * c.b;
    let most = c.r.max(c.g).max(c.b);
    let least = c.r.min(c.g).min(c.b);
    // A pale colour gets its own hue back before it is darkened.
    let strong = |v: f64| if most - least > 0.06 { (v - least) / (most - least) * 0.7 + 0.25 } else { v };
    let c = if luma > 0.6 { Rgb::new(strong(c.r), strong(c.g), strong(c.b)) } else { c };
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

impl Dispatch<wl_surface::WlSurface, ()> for Typist {
    fn event(t: &mut Self, _: &wl_surface::WlSurface, e: wl_surface::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_surface::Event::PreferredBufferScale { factor } = e
            && let Some(b) = &mut t.bubble
            && std::mem::replace(&mut b.scale, factor.max(1)) != factor.max(1)
            && !matches!(b.shown, Shown::Nothing) {
            b.draw(qh);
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
delegate_noop!(Typist: ignore wl_shm::WlShm);
delegate_noop!(Typist: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Typist: ignore wayland_client::protocol::wl_region::WlRegion);
