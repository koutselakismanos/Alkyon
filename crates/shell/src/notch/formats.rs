//! What the Tray tab's right column turns into for the Convert card: the formats the files can
//! become, as chips.

use super::*;
use super::scroll::List;
use crate::feel;
use crate::share::To;
use kit::convert::Format;
use std::path::PathBuf;

const HEADER: f64 = 24.0;
/// From the column's top to the first chips.
const TOP: f64 = 30.0;
const CHIP_H: f64 = 41.0;
pub(super) const CHIP_GAP: f64 = 8.0;
pub(super) const CHIP_PITCH: f64 = CHIP_H + CHIP_GAP;
const ACROSS: usize = 3;
/// How far the cards and the formats slide past each other.
const SLIDE: f64 = 16.0;
const SWAP_MS: i64 = 200;

/// The formats on offer, and the files they are for.
pub(super) struct Formats {
    files: Vec<PathBuf>,
    /// The tray as it was then: once its files change, these are stale.
    tray: Vec<PathBuf>,
    list: Vec<Format>,
    /// Whether the column shows them, or is on its way to.
    pub(super) open: bool,
    pub(super) show: Tween,
}

impl Default for Formats {
    fn default() -> Self {
        Self { files: Vec::new(), tray: Vec::new(), list: Vec::new(), open: false, show: Tween::still(0.0) }
    }
}

impl Formats {
    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    /// Shows what `files`, out of `asked` in the tray or dropped, can become; or says why not.
    fn offer(&mut self, asked: usize, files: Vec<PathBuf>, tray: Vec<PathBuf>, list: Vec<Format>, now: i64) -> Result<(), &'static str> {
        if files.is_empty() || list.is_empty() {
            return Err(if asked <= 1 { "Can't convert this" } else { "Can't convert these together" });
        }
        *self = Self { files, tray, list, open: true, show: self.show };
        self.show.go(1.0, now, SWAP_MS, motion::STANDARD);
        Ok(())
    }

    /// Back to the cards.
    pub(super) fn back(&mut self, now: i64) {
        self.open = false;
        self.show.go(0.0, now, SWAP_MS, motion::STANDARD);
    }

    /// Goes back if the tray no longer holds what it did.
    pub(super) fn check(&mut self, tray: &[PathBuf], now: i64) {
        if self.open && self.tray != tray {
            self.back(now);
        }
    }

    /// The files and the format picked, which goes back to the cards.
    fn pick(&mut self, i: usize, tray: &[PathBuf], now: i64) -> Option<(Vec<PathBuf>, Format)> {
        self.check(tray, now);
        let format = *self.list.get(i).filter(|_| self.open)?;
        self.back(now);
        Some((self.files.clone(), format))
    }
}

fn header(col: &Rect) -> Rect {
    Rect { h: HEADER, ..*col }
}

/// The part of the column where the chips scroll.
pub(super) fn chips_room(col: &Rect) -> Rect {
    Rect { y: col.y + TOP, h: col.h - TOP, ..*col }
}

/// The `i`th of `n` chips. Where they scroll, they leave room for the bar.
fn chip(col: &Rect, n: usize, i: usize, scrolled: f64) -> Rect {
    let bar = if rows(n) > 2 { 12.0 } else { 0.0 };
    let w = (col.w - bar - (ACROSS - 1) as f64 * CHIP_GAP) / ACROSS as f64;
    Rect { x: col.x + (i % ACROSS) as f64 * (w + CHIP_GAP), y: col.y + TOP + (i / ACROSS) as f64 * CHIP_PITCH - scrolled, w, h: CHIP_H }
}

fn chip_at(col: &Rect, n: usize, scrolled: f64, x: f64, y: f64) -> Option<usize> {
    if !chips_room(col).contains(x, y) {
        return None;
    }
    (0..n).find(|&i| chip(col, n, i, scrolled).contains(x, y))
}

/// The rows of chips `n` formats make.
pub(super) fn rows(n: usize) -> usize {
    n.div_ceil(ACROSS)
}

impl View {
    pub(super) fn format_at(&self, x: f64, y: f64) -> Option<Hot> {
        let col = self.share_rect();
        if header(&col).contains(x, y) {
            return Some(Hot::FormatBack);
        }
        chip_at(&col, self.formats.len(), self.scrolled(List::Formats), x, y).map(Hot::Format)
    }

    /// The right column: the cards, the formats, or one on its way to the other.
    pub(super) fn draw_column(&self, s: &gtk::Snapshot, now: i64) {
        let col = self.share_rect();
        let show = self.formats.show.value(now).clamp(0.0, 1.0);
        if show <= 0.001 {
            return self.draw_cards(s, now);
        }
        s.push_clip(&col.graphene());
        if show < 0.999 {
            s.save();
            s.translate(&graphene::Point::new((-SLIDE * show) as f32, 0.0));
            s.push_opacity(1.0 - show);
            self.draw_cards(s, now);
            s.pop();
            s.restore();
        }
        s.save();
        s.translate(&graphene::Point::new((SLIDE * (1.0 - show)) as f32, 0.0));
        s.push_opacity(show);
        self.draw_formats(s, &col, now);
        s.pop();
        s.restore();
        s.pop();
    }

    fn draw_formats(&self, s: &gtk::Snapshot, col: &Rect, now: i64) {
        let pal = self.pal.get();
        let head = header(col);
        let mid = head.y + head.h / 2.0;
        let glow = self.feel.glow(Hot::FormatBack, now);
        if glow > 0.01 {
            draw::fill(s, &gsk::RoundedRect::from_rect(head.graphene(), self.corner(12.0, head.h)), pal.ink_main.alpha(0.07 * glow));
        }
        self.icon(s, "chevron_left", 18.0, false, pal.ink_main, head.x + 11.0, mid);
        self.text(s, "Convert to", 13.0, POINT, pal.ink_main, head.x + 24.0, mid, head.w - 30.0, pango::Alignment::Left);
        let room = chips_room(col);
        let scrolled = self.scrolled(List::Formats);
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(room.graphene(), self.corner(14.0, CHIP_H)));
        for (i, format) in self.formats.list.iter().enumerate() {
            let r = chip(col, self.formats.len(), i, scrolled);
            if r.y + r.h < room.y || r.y > room.y + room.h {
                continue;
            }
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            feel::scaled(s, self.feel.scale(Hot::Format(i), feel::TILE, now), cx, cy, || {
                draw::fill(s, &gsk::RoundedRect::from_rect(r.graphene(), self.corner(14.0, r.h)), pal.ink_main.alpha(0.08 + 0.06 * self.feel.glow(Hot::Format(i), now)));
                self.text(s, format.short, 13.0, POINT, pal.ink_main, r.x + 4.0, cy, r.w - 8.0, pango::Alignment::Center);
            });
        }
        self.draw_scrollbar(s, List::Formats, &room);
        s.pop();
    }
}

impl Notch {
    /// Turns the column into what `files` can become. It asks the disk, so only on a click or drop.
    pub(super) fn offer_formats(&self, files: Vec<PathBuf>) {
        let asked = files.len();
        let there: Vec<PathBuf> = files.into_iter().filter(|p| p.exists()).collect();
        let list = if there.is_empty() { Vec::new() } else { kit::convert::targets_of(&there) };
        let (app, offered) = {
            let mut v = self.0.borrow_mut();
            if !v.open || v.tab != Tab::Tray {
                return;
            }
            v.scrolls[List::Devices as usize] = Default::default();
            v.scrolls[List::Formats as usize] = Default::default();
            v.feel.retain(|h| !matches!(h, Hot::Format(_) | Hot::FormatBack));
            let offered = v.formats.offer(asked, there, crate::tray::paths(), list, App::now());
            (v.app.clone(), offered)
        };
        if let Err(why) = offered {
            crate::share::failed(&app, To::Convert, why);
        }
        self.aim_again();
    }

    pub(super) fn format_back(&self) {
        self.0.borrow_mut().formats.back(App::now());
        self.aim_again();
    }

    pub(super) fn pick_format(&self, i: usize) {
        let (app, picked) = {
            let mut v = self.0.borrow_mut();
            let picked = v.formats.pick(i, &crate::tray::paths(), App::now());
            (v.app.clone(), picked)
        };
        if let Some((files, format)) = picked {
            crate::convert::start(&app, files, format);
        }
        self.aim_again();
    }

    /// A click on the Convert card: it stops what it's at, or asks about the tray's files.
    pub(super) fn click_convert(&self) {
        if crate::convert::busy() {
            if crate::convert::fresh() {
                return;
            }
            let app = self.0.borrow().app.clone();
            crate::convert::cancel(&app);
        } else if !self.0.borrow().sweeps.filling(&To::Convert) {
            let files = crate::tray::paths();
            if !files.is_empty() {
                self.offer_formats(files);
            }
        }
    }

    /// Something else is under the pointer now.
    fn aim_again(&self) {
        let at = {
            let mut v = self.0.borrow_mut();
            v.hot = None;
            v.pointer
        };
        self.point(at);
        self.0.borrow().canvas.queue_draw();
        self.kick();
    }

    pub fn files_scrolled(&self) -> f64 {
        self.0.borrow().scrolled(List::Files)
    }

    /// The tray got a file from elsewhere than a drop: the others make room, from where they were
    /// with the list at `from`.
    pub fn files_moved(&self, before: &[PathBuf], from: f64) {
        {
            let mut v = self.0.borrow_mut();
            if !v.open {
                return;
            }
            let now = App::now();
            v.scrolls[List::Files as usize] = Default::default();
            let (after, to) = (crate::tray::paths(), v.scrolled(List::Files));
            v.tiles.follow(before, &after, from - to, now);
            v.formats.check(&after, now);
            v.canvas.queue_draw();
        }
        self.kick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COL: Rect = Rect { x: 500.0, y: 40.0, w: RIGHT - LEFT - FILES_W - 14.0, h: 120.0 };

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn formats() -> Vec<Format> {
        vec![Format { label: "PDF", short: "PDF", ext: "pdf" }, Format { label: "JPEG", short: "JPEG", ext: "jpg" }]
    }

    fn offered(now: i64) -> Formats {
        let mut f = Formats::default();
        f.offer(1, paths(&["a.png"]), paths(&["a.png"]), formats(), now).unwrap();
        f
    }

    #[test]
    fn six_chips_fill_the_column_and_stay_inside_it() {
        for i in 0..6 {
            let r = chip(&COL, 6, i, 0.0);
            assert!(r.x >= COL.x && r.x + r.w <= COL.x + COL.w + 1e-9, "{i}");
            assert!(r.y >= COL.y + HEADER && r.y + r.h <= COL.y + COL.h, "{i}");
            assert_eq!(r.h, CHIP_H);
        }
        let (a, b, below) = (chip(&COL, 6, 0, 0.0), chip(&COL, 6, 1, 0.0), chip(&COL, 6, 3, 0.0));
        assert!((b.x - a.x - a.w - CHIP_GAP).abs() < 1e-9);
        assert_eq!(below.y - a.y - a.h, CHIP_GAP);
        // More of them leave room for the bar.
        let last = chip(&COL, 7, 2, 0.0);
        assert!(last.x + last.w <= COL.x + COL.w - 8.0);
        assert_eq!((rows(0), rows(3), rows(4), rows(7)), (0, 1, 2, 3));
    }

    #[test]
    fn a_click_lands_on_the_chip_that_is_drawn_there() {
        for scrolled in [0.0, CHIP_PITCH] {
            for i in 0..9 {
                let r = chip(&COL, 9, i, scrolled);
                let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                let shows = chips_room(&COL).contains(x, y);
                assert_eq!(chip_at(&COL, 9, scrolled, x, y), shows.then_some(i), "{i} at {scrolled}");
            }
        }
        // Not in the gaps, on a chip that isn't there, or on the header over a scrolled one.
        let a = chip(&COL, 6, 0, 0.0);
        assert_eq!(chip_at(&COL, 6, 0.0, a.x + a.w + CHIP_GAP / 2.0, a.y + 5.0), None);
        assert_eq!(chip_at(&COL, 1, 0.0, chip(&COL, 6, 1, 0.0).x + 5.0, a.y + 5.0), None);
        assert_eq!(chip_at(&COL, 6, CHIP_PITCH, a.x + 5.0, COL.y + 10.0), None);
        assert!(header(&COL).contains(a.x + 5.0, COL.y + 10.0));
    }

    #[test]
    fn files_that_share_no_format_stay_on_the_cards() {
        let mut f = Formats::default();
        let one = paths(&["a.bin"]);
        assert_eq!(f.offer(1, one.clone(), one.clone(), Vec::new(), 0), Err("Can't convert this"));
        assert_eq!(f.offer(2, one.clone(), one.clone(), Vec::new(), 0), Err("Can't convert these together"));
        // All gone from disk.
        assert_eq!(f.offer(1, Vec::new(), one, formats(), 0), Err("Can't convert this"));
        assert!(!f.open);
    }

    #[test]
    fn back_can_turn_round_half_way() {
        let mut f = offered(0);
        assert!(f.open);
        f.back(100_000);
        assert!(!f.open);
        assert_eq!(f.show.target(), 0.0);
        assert_eq!(f.show.value(10_000_000), 0.0);
        assert_eq!(f.pick(0, &paths(&["a.png"]), 10_000_000), None);
    }

    #[test]
    fn a_change_to_the_files_goes_back_to_the_cards() {
        let mut f = offered(0);
        f.check(&paths(&["a.png"]), 1);
        assert!(f.open);
        f.check(&paths(&["b.png", "a.png"]), 2);
        assert!(!f.open);
        let mut f = offered(0);
        assert_eq!(f.pick(0, &[], 1), None);
        assert!(!f.open);
    }

    #[test]
    fn picking_a_format_takes_the_files_and_goes_back() {
        let mut f = offered(0);
        assert_eq!(f.pick(1, &paths(&["a.png"]), 1), Some((paths(&["a.png"]), formats()[1])));
        assert!(!f.open);
        assert_eq!(offered(0).pick(5, &paths(&["a.png"]), 1), None);
    }
}
