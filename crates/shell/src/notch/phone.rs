//! The open sheet's Phone tab.

use super::*;
use super::scroll::List;
use crate::feel;
use kit::palette::Rgb;

impl View {
    pub(super) fn phone_rect(&self) -> Rect {
        Rect { x: LEFT, y: self.body_top(), w: PHONE_W, h: 120.0 }
    }

    pub(super) fn phone_action_rect(&self, i: usize) -> Rect {
        let p = self.phone_rect();
        Rect { x: p.x + 16.0 + i as f64 * 42.0, y: p.y + p.h - 46.0, w: 36.0, h: 36.0 }
    }

    /// Where action `i` is for `phone`, when it can be pressed. With no phone yet there is only
    /// the way into Tether, to pair one.
    pub(super) fn phone_button(&self, phone: Option<&crate::phone::Phone>, i: usize) -> Option<Rect> {
        let action = crate::phone::actions().get(i)?.0;
        match phone {
            Some(p) => (action == crate::phone::Action::Open || p.reachable).then(|| self.phone_action_rect(i)),
            None => (action == crate::phone::Action::Open && crate::phone::installed()).then(|| Rect { x: CX - 18.0, y: self.body_top() + 80.0, w: 36.0, h: 36.0 }),
        }
    }

    pub(super) fn note_rect(&self, i: usize) -> Rect {
        let x = self.phone_section_rect().x + 14.0;
        Rect { x, y: self.body_top() + 4.0 + i as f64 * NOTE - self.scrolled(List::Notes), w: RIGHT - 14.0 - x, h: NOTE - 2.0 }
    }

    /// The button that dismisses the notification in row `i`.
    pub(super) fn dismiss_rect(&self, i: usize) -> Rect {
        let r = self.note_rect(i);
        Rect { x: r.x + r.w - 28.0, y: r.y + (r.h - 28.0) / 2.0, w: 28.0, h: 28.0 }
    }

    /// The answer button of the call in row `i`, or else the one that declines or hangs up.
    pub(super) fn call_rect(&self, i: usize, answer: bool) -> Rect {
        let r = self.note_rect(i);
        Rect { x: r.x + r.w - 32.0 - if answer { 40.0 } else { 0.0 }, y: r.y + (r.h - 32.0) / 2.0, w: 32.0, h: 32.0 }
    }

    /// The rows beside the phone: the calls going on, then its notifications.
    pub(super) fn note_count(&self) -> usize {
        crate::phone::phone().map_or(0, |p| p.notes.len() + crate::phone::calls().len())
    }

    pub(super) fn phone_section_rect(&self) -> Rect {
        let x = LEFT + PHONE_W + 14.0;
        Rect { x, y: self.body_top(), w: RIGHT - x, h: 120.0 }
    }

    /// A round button, filled with `fill` and brighter under the pointer.
    #[allow(clippy::too_many_arguments)]
    fn phone_round(&self, s: &gtk::Snapshot, r: Rect, key: Hot, icon: &str, fill: Rgb, alpha: f64, ink: Rgb, now: i64) {
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        feel::scaled(s, self.feel.scale(key, feel::SMALL, now), cx, cy, || {
            s.push_rounded_clip(&gsk::RoundedRect::from_rect(r.graphene(), self.corner(r.h / 2.0, r.h)));
            s.append_color(&fill.alpha(alpha).rgba(), &r.graphene());
            s.pop();
            self.icon(s, icon, 18.0, true, ink, cx, cy);
        });
    }

    pub(super) fn draw_phone(&self, s: &gtk::Snapshot, now: i64) {
        let pal = self.pal.get();
        let start = pango::Alignment::Left;
        let center = pango::Alignment::Center;
        let top = self.body_top();
        let Some(phone) = crate::phone::phone() else {
            let title = match (crate::phone::installed(), crate::phone::daemon()) {
                (false, false) => "Install Tether to see your iPhone here",
                (_, false) => "Tether isn't running",
                _ => "Pair your iPhone in the Tether app",
            };
            let mid = top + 56.0;
            self.icon(s, "smartphone", 30.0, true, pal.ink_faint, CX, mid - 32.0);
            self.text(s, title, 15.0, POINT, pal.ink_main, LEFT, mid, RIGHT - LEFT, center);
            if let Some(r) = self.phone_button(None, 1) {
                let alpha = 0.09 + 0.08 * self.feel.glow(Hot::PhoneAction(1), now);
                self.phone_round(s, r, Hot::PhoneAction(1), "open_in_new", pal.ink_main, alpha, pal.ink_main, now);
            }
            return;
        };
        let p = self.phone_rect();
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(p.graphene(), self.corner(CARD_RADIUS, p.h)));
        s.append_color(&pal.ink_main.alpha(0.04).rgba(), &p.graphene());
        s.pop();
        let disc = graphene::Rect::new((p.x + 14.0) as f32, (p.y + 14.0) as f32, 40.0, 40.0);
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(disc, 20.0));
        s.append_color(&(if phone.reachable { pal.accent.alpha(0.18) } else { pal.ink_main.alpha(0.08) }).rgba(), &disc);
        s.pop();
        self.icon(s, "smartphone", 22.0, true, if phone.reachable { pal.accent } else { pal.ink_meta }, p.x + 34.0, p.y + 34.0);
        self.text(s, &phone.name, 16.0, Face::Text(620), pal.ink_main, p.x + 66.0, p.y + 25.0, p.w - 80.0, start);
        let mut status = Vec::new();
        if !phone.reachable {
            status.push("Not connected".to_string());
        }
        if let Some(charge) = phone.battery {
            status.push(format!("{charge}%"));
        }
        if let Some(signal) = &phone.signal {
            status.push(signal.clone());
        }
        let actions = crate::phone::actions();
        let calls = crate::phone::calls();
        // The status line gives way to the hovered button's name, then to an action's outcome.
        let hovered = match self.hot {
            Some(Hot::PhoneAction(i)) => actions.get(i).map(|a| a.2.to_string()),
            Some(Hot::PhoneCall(i, yes)) => calls.get(i).map(|c| if yes { "Answer" } else if c.ringing { "Decline" } else { "Hang up" }.to_string()),
            _ => None,
        };
        let line = hovered.or_else(crate::phone::note).unwrap_or_else(|| if status.is_empty() { "Connected".to_string() } else { status.join(" · ") });
        self.text(s, &line, 12.0, REST, if phone.reachable { pal.ink_meta } else { pal.ink_faint }, p.x + 66.0, p.y + 45.0, p.w - 80.0, start);
        for (i, (_, icon, _)) in actions.iter().enumerate() {
            let r = self.phone_action_rect(i);
            let key = Hot::PhoneAction(i);
            let live = self.phone_button(Some(&phone), i).is_some();
            let alpha = if live { 0.09 + 0.08 * self.feel.glow(key, now) } else { 0.04 };
            self.phone_round(s, r, key, icon, pal.ink_main, alpha, if live { pal.ink_main } else { pal.ink_faint }, now);
        }
        let card = self.phone_section_rect();
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(card.graphene(), self.corner(CARD_RADIUS, card.h)));
        s.append_color(&pal.ink_main.alpha(0.04).rgba(), &card.graphene());
        s.pop();
        let x = card.x + 14.0;
        let w = card.w - 28.0;
        if phone.notes.is_empty() && calls.is_empty() {
            let msg = [&phone.why, &phone.notes_why].into_iter().find(|m| !m.is_empty()).map_or("No notifications from your iPhone", String::as_str);
            self.text(s, msg, 13.0, REST, pal.ink_meta, x, top + 25.0, w, start);
            return;
        }
        s.push_rounded_clip(&gsk::RoundedRect::from_rect(card.graphene(), self.corner(CARD_RADIUS, card.h)));
        for (i, c) in calls.iter().enumerate() {
            let r = self.note_rect(i);
            let mid = r.y + r.h / 2.0;
            self.icon(s, "call", 18.0, true, pal.green(), r.x + 16.0, mid);
            let room = r.w - 44.0 - if c.ringing { 80.0 } else { 40.0 };
            self.text(s, &c.label(), 13.0, Face::Text(560), pal.ink_main, r.x + 36.0, mid, room, start);
            for (yes, icon, color) in [(true, "call", pal.green()), (false, "call_end", RED)] {
                if c.ringing || !yes {
                    let key = Hot::PhoneCall(i, yes);
                    let alpha = 0.22 + 0.16 * self.feel.glow(key, now);
                    self.phone_round(s, self.call_rect(i, yes), key, icon, color, alpha, color, now);
                }
            }
        }
        for (i, n) in phone.notes.iter().enumerate() {
            let r = self.note_rect(calls.len() + i);
            let mid = r.y + r.h / 2.0;
            self.icon(s, "notifications", 18.0, false, pal.ink_meta, r.x + 16.0, mid);
            let head = if n.title.is_empty() { n.app.clone() } else if n.app.is_empty() || n.app == n.title { n.title.clone() } else { format!("{} · {}", n.app, n.title) };
            let room = r.w - 44.0 - if n.dismissable { 30.0 } else { 0.0 };
            self.text(s, &head, 13.0, Face::Text(560), pal.ink_main, r.x + 36.0, mid - 8.0, room, start);
            self.text(s, &n.text, 12.0, REST, pal.ink_meta, r.x + 36.0, mid + 9.0, room, start);
            if n.dismissable {
                let cx = r.x + r.w - 14.0;
                let glow = self.feel.glow(Hot::PhoneDismiss(i), now);
                feel::scaled(s, self.feel.scale(Hot::PhoneDismiss(i), feel::SMALL, now), cx, mid, || {
                    if glow > 0.01 {
                        let d = graphene::Rect::new((cx - 11.0) as f32, (mid - 11.0) as f32, 22.0, 22.0);
                        s.push_rounded_clip(&gsk::RoundedRect::from_rect(d, 11.0));
                        s.append_color(&pal.ink_main.alpha(0.16 * glow).rgba(), &d);
                        s.pop();
                    }
                    self.icon(s, "close", 14.0, false, pal.ink_main.mix(pal.ink_faint, glow), cx, mid);
                });
            }
        }
        s.pop();
        self.draw_scrollbar(s, List::Notes, &card);
    }
}
