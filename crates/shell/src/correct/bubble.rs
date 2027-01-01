//! What shows at the cursor: a line under a word that was just fixed, and the other words to pick
//! from once the cursor rests at one that looks wrong. The compositor places it, as an input
//! method's popup, below the line that is written in.

use super::{Typist, editor::Edit};
use gtk::{cairo, pango};
use kit::paint;
use kit::palette::Rgb;
use serde_json::Value;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_input_method_v2::client::{zwp_input_method_v2::ZwpInputMethodV2, zwp_input_popup_surface_v2::{self as popup, ZwpInputPopupSurfaceV2}};

const FRAME: Duration = Duration::from_millis(16);
const IN: f64 = 0.14;
/// How long the line under a fixed word stays, and how long it takes to come and go.
const LINE: f64 = 1.1;
const LINE_IN: f64 = 0.18;
const LINE_OUT: f64 = 0.4;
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
    /// Stands on a faint pill even away from the mouse.
    pub filled: bool,
}

enum Shown {
    Nothing,
    /// A line under `word`, which ends `at` bytes into the text, this long and this far from the
    /// cursor.
    Line { since: Instant, word: String, at: usize, width: f64, away: f64 },
    Chips { since: Instant, chips: Vec<Chip>, hover: Option<usize> },
}

pub struct Bubble {
    shm: wl_shm::WlShm,
    surface: wl_surface::WlSurface,
    /// The line lies to the left of the cursor, where the popup itself can't reach.
    line: wl_surface::WlSurface,
    sub: wl_subsurface::WlSubsurface,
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
    pub fn new(compositor: &wl_compositor::WlCompositor, subs: &wl_subcompositor::WlSubcompositor, shm: &wl_shm::WlShm, method: &ZwpInputMethodV2, qh: &QueueHandle<Typist>) -> Bubble {
        let (surface, line) = (compositor.create_surface(qh, ()), compositor.create_surface(qh, ()));
        let none = compositor.create_region(qh, ());
        line.set_input_region(Some(&none));
        none.destroy();
        let popup = method.get_input_popup_surface(&surface, qh, ());
        let sub = subs.get_subsurface(&line, &surface, qh, ());
        Bubble { shm: shm.clone(), surface, line, sub, _popup: popup, shown: Shown::Nothing, spots: Vec::new(), scale: 1, tall: 18.0, next: None, look: Look::default() }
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

    /// Marks `word`, which `edit` puts into the text `before` the cursor.
    pub fn mark(&mut self, word: &str, before: &str, edit: &Edit, qh: &QueueHandle<Typist>) {
        let text = format!("{}{}", &before[..before.len() - edit.delete], edit.insert);
        let Some(at) = text.rfind(word).map(|i| i + word.len()) else { return };
        // What the app writes with isn't known; most text is about this wide for its height.
        let px = self.tall * 0.74;
        let (width, away) = (self.measure(word, px), self.measure(&text[at..], px));
        self.shown = Shown::Line { since: Instant::now(), word: word.into(), at, width, away };
        self.draw(qh);
    }

    /// The popup goes along with the cursor, so the line stays behind by what was typed since.
    pub fn moved(&mut self, before: &str, qh: &QueueHandle<Typist>) {
        let px = self.tall * 0.74;
        let Shown::Line { word, at, .. } = &self.shown else { return };
        // Until the word is there, or once the line is another one, there's nothing to measure by.
        let Some(rest) = before.get(*at..).filter(|r| before[..*at].ends_with(word.as_str()) && !r.contains('\n')) else { return };
        let now = self.measure(rest, px);
        if let Shown::Line { away, .. } = &mut self.shown
            && (*away - now).abs() > 0.5 {
            *away = now;
            self.draw(qh);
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
                self.line.attach(None, 0, 0);
                self.line.commit();
                self.surface.attach(None, 0, 0);
                self.surface.commit();
                self.spots.clear();
            }
            Shown::Line { since, width, away, .. } => {
                let t = (now - *since).as_secs_f64();
                if t >= LINE || *width < 2.0 {
                    self.shown = Shown::Nothing;
                    return self.draw(qh);
                }
                let (w, accent) = (width.ceil() + 2.0, self.look.accent);
                let come = if self.look.still { 1.0 } else { ease(t / LINE_IN) };
                let go = ((LINE - t) / LINE_OUT).clamp(0.0, 1.0);
                // It starts at the cursor and runs back over the word.
                let image = self.image(w, 2.0, |cr| {
                    let from = w * (1.0 - come);
                    let fade = cairo::LinearGradient::new(from, 0.0, w, 0.0);
                    let stop = |at, a| fade.add_color_stop_rgba(at, accent.r, accent.g, accent.b, a);
                    stop(0.0, 0.0);
                    stop((8.0 / w).min(0.5), go);
                    stop(1.0, go);
                    let _ = cr.set_source(&fade);
                    paint::rounded(cr, from, 0.0, w - from, 2.0, 1.0);
                    let _ = cr.fill();
                });
                // Something has to be on the popup itself for it to be shown at all.
                let speck = self.image(1.0, 1.0, |cr| {
                    cr.set_source_rgba(accent.r, accent.g, accent.b, 0.01);
                    let _ = cr.paint();
                });
                self.sub.set_position(-(w as i32) - away.round() as i32, 0);
                self.put(&self.line, image, qh);
                self.put(&self.surface, speck, qh);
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
                    let gap = if chip.key.is_empty() { 0.0 } else { 6.0 };
                    let w = 9.0 + f64::from(key.pixel_size().0) + gap + f64::from(text.pixel_size().0) + 11.0;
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
                        // A chip with no key only says something.
                        let (ink, over) = if chip.key.is_empty() { (l.meta, false) } else { (ink, over) };
                        if chip.sure || over || chip.filled {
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
                        put(&text, x + 9.0 + f64::from(key.pixel_size().0) + if chip.key.is_empty() { 0.0 } else { 6.0 });
                    }
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(come);
                });
                self.line.attach(None, 0, 0);
                self.line.commit();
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
    fn event(t: &mut Self, _: &ZwpInputPopupSurfaceV2, e: popup::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let popup::Event::TextInputRectangle { height, .. } = e
            && let Some(b) = &mut t.bubble
            && (8..=120).contains(&height) {
            b.tall = height.into();
        }
    }
}

delegate_noop!(Typist: ignore wl_compositor::WlCompositor);
delegate_noop!(Typist: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(Typist: ignore wl_subsurface::WlSubsurface);
delegate_noop!(Typist: ignore wl_shm::WlShm);
delegate_noop!(Typist: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Typist: ignore wayland_client::protocol::wl_region::WlRegion);
