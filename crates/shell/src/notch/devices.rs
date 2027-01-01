//! Where the Tray tab's files go: a card to convert them, one for each device nearby and each app
//! that sends, which fills as it works.

use super::*;
use super::scroll::List;
use crate::feel;
use crate::share::{Status, To};

const CARD_H: f64 = 56.0;
/// How long a card takes to fill when nothing slows it down.
const SWEEP_MS: f64 = 1500.0;

struct Sweep {
    to: To,
    fill: Tween,
    show: Tween,
}

impl Sweep {
    fn fill_to(&mut self, part: f64, now: i64) {
        let way = (part - self.fill.value(now)).abs();
        let curve = if way > 0.5 { motion::IN_OUT_CUBIC } else { motion::STANDARD };
        self.fill.go(part, now, (SWEEP_MS * way).max(250.0) as i64, curve);
    }
}

/// The cards that fill, or fade back from it.
#[derive(Default)]
pub(super) struct Sweeps(Vec<Sweep>);

impl Sweeps {
    /// Follows how the sends are going; whether any card still moves.
    fn step(&mut self, sends: &[(To, Status)], now: i64) -> bool {
        for (to, status) in sends {
            let part = match status {
                Status::Sending(part) => *part,
                Status::Sent => 1.0,
                _ => continue,
            };
            // A new one starts empty, also over one that's still filling up to its end.
            let over = self.0.iter().any(|s| s.to == *to && s.fill.target() >= 1.0);
            if matches!(status, Status::Sending(_)) && (!self.filling(to) || over && part < 1.0) {
                self.0.retain(|s| s.to != *to);
                self.0.push(Sweep { to: to.clone(), fill: Tween::still(0.0), show: Tween::still(1.0) });
            }
            let Some(s) = self.0.iter_mut().find(|s| s.to == *to && s.show.target() > 0.0) else { continue };
            s.fill_to(part, now);
            // It says it's sent once it's full.
            if *status == Status::Sent && s.fill.settled(now) {
                s.show.go(0.0, now, motion::HOVER_OUT_MS, motion::STANDARD);
            }
        }
        for s in &mut self.0 {
            if !sends.iter().any(|(to, status)| *to == s.to && matches!(status, Status::Sending(_) | Status::Sent)) {
                s.show.go(0.0, now, motion::HOVER_OUT_MS, motion::STANDARD);
            }
        }
        self.0.retain(|s| s.show.target() > 0.0 || !s.show.settled(now));
        self.0.iter().any(|s| !s.fill.settled(now) || !s.show.settled(now))
    }

    /// Whether the card is on its way to full.
    pub(super) fn filling(&self, to: &To) -> bool {
        self.0.iter().any(|s| s.to == *to && s.show.target() > 0.0)
    }

    /// How full the card is, and how much of that shows.
    fn at(&self, to: &To, now: i64) -> (f64, f64) {
        self.0.iter().find(|s| s.to == *to).map_or((0.0, 0.0), |s| (s.fill.value(now).clamp(0.0, 1.0), s.show.value(now).clamp(0.0, 1.0)))
    }
}

/// What a card shows: its picture, a name and a line under it.
struct Card<'a> {
    icon: &'static str,
    picture: Option<&'a gdk::Paintable>,
    name: &'a str,
    sub: &'a str,
}

impl View {
    pub(super) fn share_rect(&self) -> Rect {
        Rect { x: LEFT + FILES_W + 14.0, y: self.body_top(), w: RIGHT - LEFT - FILES_W - 14.0, h: 120.0 }
    }

    /// Convert, then the devices or a card that says there are none, then the apps.
    pub(super) fn card_count(&self) -> usize {
        1 + crate::share::devices().len().max(1) + crate::share::senders().len()
    }

    fn card_rect(&self, i: usize) -> Rect {
        let z = self.share_rect();
        Rect { x: z.x, y: z.y + i as f64 * DEVICE - self.scrolled(List::Devices), w: z.w, h: CARD_H }
    }

    fn card_corner(&self, r: &Rect) -> f32 {
        self.corner(17.0, r.h)
    }

    /// What card is there. None while the column shows formats.
    pub(super) fn card_at(&self, x: f64, y: f64) -> Option<Landing> {
        if self.formats.open || !self.share_rect().contains(x, y) {
            return None;
        }
        let i = (0..self.card_count()).find(|&i| self.card_rect(i).contains(x, y))?;
        landing(i, crate::share::devices().len())
    }

    /// Takes the cards on; whether any still moves.
    pub(super) fn cards_step(&mut self, now: i64) -> bool {
        let ready = self.dropping || crate::tray::len() > 0;
        self.land.on(Landing::Convert, ready || crate::share::status(&To::Convert).is_some(), now);
        for (i, d) in crate::share::devices().iter().enumerate() {
            self.land.on(Landing::Device(i), ready || crate::share::status(&To::Device(d.via.clone())).is_some(), now);
        }
        if self.formats.open {
            self.formats.check(&crate::tray::paths(), now);
        }
        self.sweeps.step(&crate::share::sends(), now) || !self.formats.show.settled(now)
    }

    pub(super) fn draw_cards(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.pal.get();
        let room = self.share_rect();
        let count = crate::tray::len();
        let phrase = |verb: &str| match count {
            1 => format!("{verb} 1 file"),
            n => format!("{verb} {n} files"),
        };
        let files = phrase("Send");
        let shows = |r: &Rect| r.y + r.h >= room.y && r.y <= room.y + room.h;
        // Cards cut off by the edge keep to the corners of a whole one.
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(room.graphene(), self.card_corner(&self.card_rect(0))));
        let r = self.card_rect(0);
        if shows(&r) {
            let status = crate::share::status(&To::Convert);
            let busy = matches!(status, Some(Status::Sending(_)));
            let hover = if count > 0 || busy { self.feel.glow(Hot::Convert, now) } else { 0.0 };
            let filling = self.sweeps.filling(&To::Convert);
            let working = busy || status == Some(Status::Sent) && filling;
            let (asked, making) = (phrase("Convert"), crate::convert::making());
            let (sub, ink) = match &status {
                Some(Status::Sending(_)) if hover > 0.5 => ("Click to stop", pal.ink_meta),
                _ if working => ("Converting…", pal.ink_meta),
                Some(Status::Sent) => ("Done", pal.ink_meta),
                Some(Status::Failed(e)) => (e.as_str(), pal.risk),
                _ if hover > 0.5 => (asked.as_str(), pal.ink_meta),
                _ => ("PDF, Word, MP4 and more", pal.ink_meta),
            };
            let icon = if status == Some(Status::Sent) && !filling { "check" } else { "transform" };
            let card = Card { icon, picture: None, name: if working { &making } else { "Convert" }, sub };
            self.draw_filling(s, &r, &card, (Hot::Convert, Landing::Convert, &To::Convert), (hover, ink, status.is_some()), now);
        }
        let devices = crate::share::devices();
        if devices.is_empty() {
            let r = self.card_rect(1);
            draw::fill(s, &gsk::RoundedRect::from_rect(r.graphene(), self.card_corner(&r)), pal.ink_main.alpha(0.04));
            let name = if crate::share::scanning() { "Looking for devices…" } else { "No devices nearby" };
            self.draw_card(s, &r, &Card { icon: "devices", picture: None, name, sub: "LocalSend · Tether" }, pal.ink_meta, pal.ink_faint);
        }
        for (i, d) in devices.iter().enumerate() {
            let r = self.card_rect(1 + i);
            if !shows(&r) {
                continue;
            }
            let to = To::Device(d.via.clone());
            let status = crate::share::status(&to);
            let hover = if count > 0 { self.feel.glow(Hot::Device(i), now) } else { 0.0 };
            let sending = self.sweeps.filling(&to);
            let (sub, ink) = match &status {
                Some(Status::Waiting) => ("Waiting…", pal.ink_meta),
                Some(Status::Sending(_)) => ("Sending…", pal.ink_meta),
                Some(Status::Sent) if sending => ("Sending…", pal.ink_meta),
                Some(Status::Sent) => ("Sent", pal.ink_meta),
                Some(Status::Failed(e)) => (e.as_str(), pal.risk),
                None if hover > 0.5 => (files.as_str(), pal.ink_meta),
                None => (d.service(), pal.ink_meta),
            };
            let icon = if status == Some(Status::Sent) && !sending { "check" } else { d.icon() };
            let card = Card { icon, picture: None, name: &d.name, sub };
            self.draw_filling(s, &r, &card, (Hot::Device(i), Landing::Device(i), &to), (hover, ink, status.is_some()), now);
        }
        for (i, sender) in crate::share::senders().iter().enumerate() {
            let r = self.card_rect(1 + devices.len().max(1) + i);
            if !shows(&r) {
                continue;
            }
            let hover = self.feel.glow(Hot::Sender(i), now);
            let status = crate::share::status(&To::App(sender.name.clone()));
            let (sub, ink) = match &status {
                Some(Status::Failed(e)) => (e.as_str(), pal.risk),
                _ if hover > 0.5 && count > 0 => (files.as_str(), pal.ink_meta),
                _ if hover > 0.5 => ("Open", pal.ink_meta),
                _ => ("App", pal.ink_meta),
            };
            feel::scaled(s, self.feel.scale(Hot::Sender(i), feel::ROW, now), r.x + r.w / 2.0, r.y + r.h / 2.0, || {
                let shape = gsk::RoundedRect::from_rect(r.graphene(), self.card_corner(&r));
                draw::fill(s, &shape, pal.ink_main.alpha(0.08 + 0.06 * hover));
                self.draw_card(s, &r, &Card { icon: "language", picture: sender.icon.as_ref(), name: &sender.name, sub }, pal.ink_main, ink);
                self.draw_target(s, &r, self.card_corner(&r), self.land.glow(Landing::Sender(i), now));
            });
        }
        self.draw_scrollbar(s, List::Devices, &room);
        s.pop();
    }

    /// A card that dims with nothing to do, and fills in the accent while it works. `busy` is
    /// whether it has something to say, which keeps it lit.
    fn draw_filling(&self, s: &gtk::Snapshot, r: &Rect, card: &Card, (hot, landing, to): (Hot, Landing, &To), (hover, sub, busy): (f64, Rgb, bool), now: i64) {
        let pal = self.pal.get();
        let ready = self.land.on(landing, self.dropping || crate::tray::len() > 0 || busy, now);
        let swell = self.feel.icon(hot, card.icon, now);
        s.push_opacity(0.4 + 0.6 * ready);
        feel::scaled(s, self.feel.scale(hot, feel::ROW, now), r.x + r.w / 2.0, r.y + r.h / 2.0, || {
            let shape = gsk::RoundedRect::from_rect(r.graphene(), self.card_corner(r));
            draw::fill(s, &shape, pal.ink_main.alpha(0.08 + 0.06 * hover));
            self.draw_card_swelling(s, r, card, pal.ink_main, sub, swell);
            let (fill, show) = self.sweeps.at(to, now);
            if fill > 0.0 && show > 0.0 {
                // The same card again in the accent, as far as it's full.
                let full = Rect { w: r.w * fill, ..*r };
                s.push_opacity(show);
                s.push_rounded_clip(&shape);
                s.push_clip(&full.graphene());
                s.append_color(&pal.accent.rgba(), &full.graphene());
                self.draw_card_swelling(s, r, card, pal.on_accent, pal.on_accent, swell);
                s.pop();
                s.pop();
                s.pop();
            }
            self.draw_target(s, r, self.card_corner(r), self.land.glow(landing, now));
        });
        s.pop();
    }

    fn draw_card(&self, s: &gtk::Snapshot, r: &Rect, card: &Card, ink: Rgb, sub: Rgb) {
        self.draw_card_swelling(s, r, card, ink, sub, 1.0);
    }

    fn draw_card_swelling(&self, s: &gtk::Snapshot, r: &Rect, card: &Card, ink: Rgb, sub: Rgb, swell: f64) {
        let start = pango::Alignment::Left;
        let (cx, mid) = (r.x + 24.0, r.y + r.h / 2.0);
        match card.picture {
            Some(p) => self.draw_paintable(s, p, cx - 12.0, mid - 12.0, 24.0, 0.0),
            None => feel::scaled(s, swell, cx, mid, || self.icon(s, card.icon, 20.0, true, ink, cx, mid)),
        }
        let (x, w) = (r.x + 46.0, r.w - 60.0);
        self.text(s, card.name, 14.0, Face::Text(540), ink, x, mid - 8.0, w, start);
        self.text(s, card.sub, 12.0, REST, sub, x, mid + 9.0, w, start);
    }
}

/// What the `i`th card is, with `devices` of them nearby.
fn landing(i: usize, devices: usize) -> Option<Landing> {
    let Some(j) = i.checked_sub(1) else { return Some(Landing::Convert) };
    if j < devices { Some(Landing::Device(j)) } else { j.checked_sub(devices.max(1)).map(Landing::Sender) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone() -> To {
        To::Device(crate::share::Via::Tether { fingerprint: "phone".into() })
    }

    #[test]
    fn a_card_fills_before_it_says_it_is_sent() {
        if motion::reduced() {
            return;
        }
        let mut sweeps = Sweeps::default();
        sweeps.step(&[(phone(), Status::Sending(0.0))], 0);
        // It went out at once, but the card still fills.
        let sent = [(phone(), Status::Sent)];
        assert!(sweeps.step(&sent, 1_000));
        assert!(sweeps.filling(&phone()));
        let half = sweeps.at(&phone(), 751_000).0;
        assert!((0.4..0.6).contains(&half), "{half}");
        assert!(sweeps.step(&sent, 1_600_000));
        assert!(!sweeps.filling(&phone()));
        assert!(!sweeps.step(&sent, 2_000_000));
        // Nor does it start over while that still shows.
        assert!(!sweeps.step(&sent, 2_100_000));
        assert_eq!(sweeps.at(&phone(), 2_100_000), (0.0, 0.0));
    }

    #[test]
    fn a_failed_send_fades_from_where_it_was() {
        if motion::reduced() {
            return;
        }
        let mut sweeps = Sweeps::default();
        sweeps.step(&[(phone(), Status::Sending(0.4))], 0);
        sweeps.step(&[(phone(), Status::Failed("Declined".into()))], 2_000_000);
        assert_eq!(sweeps.at(&phone(), 2_000_000), (0.4, 1.0));
        assert!(!sweeps.filling(&phone()));
        assert!(!sweeps.step(&[], 3_000_000));
        // Sending again starts empty.
        sweeps.step(&[(phone(), Status::Sending(0.0))], 3_000_000);
        assert_eq!(sweeps.at(&phone(), 3_000_000), (0.0, 1.0));
    }

    #[test]
    fn convert_comes_first_then_devices_then_apps() {
        assert!(landing(0, 0) == Some(Landing::Convert));
        assert!(landing(0, 2) == Some(Landing::Convert));
        assert!(landing(2, 2) == Some(Landing::Device(1)));
        assert!(landing(3, 2) == Some(Landing::Sender(0)));
        // With no device, the card that says so does nothing.
        assert!(landing(1, 0).is_none());
        assert!(landing(2, 0) == Some(Landing::Sender(0)));
    }

    #[test]
    fn a_new_job_starts_empty_over_one_still_filling() {
        if motion::reduced() {
            return;
        }
        let mut sweeps = Sweeps::default();
        sweeps.step(&[(To::Convert, Status::Sending(0.5))], 0);
        sweeps.step(&[(To::Convert, Status::Sent)], 2_000_000);
        sweeps.step(&[(To::Convert, Status::Sending(0.0))], 2_100_000);
        assert_eq!(sweeps.at(&To::Convert, 2_100_000), (0.0, 1.0));
    }
}
