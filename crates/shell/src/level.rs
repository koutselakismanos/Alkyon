//! The one volume bar: a thick capsule filled to the level, with the speaker in its round end
//! and the number at the other. The dock menu, Control Center, the Game Bar's mixer and the
//! notch all draw it with this, so they stay the same.

use crate::config::Config;
use crate::draw::{self, Face};
use gtk::{pango, prelude::*};
use kit::palette::Palette;

/// Its height in a panel. The notch's header has room for `SLIM`.
pub const H: f64 = 36.0;
pub const SLIM: f64 = 26.0;

pub struct Bar<'a> {
    /// Left end and width.
    pub x: f64,
    pub w: f64,
    /// Its middle line and height.
    pub mid: f64,
    pub h: f64,
    pub level: f64,
    /// The speaker (or mic) in the round end; empty draws none.
    pub icon: &'a str,
    /// 0 to 1: the fill runs dry until only the round end is left, in red.
    pub muted: f64,
    /// 0 to 1: under the pointer.
    pub lit: f64,
    /// The round end's size, for a press.
    pub give: f64,
}

/// The speaker for an output at `level`.
pub fn speaker(level: f64, muted: bool) -> &'static str {
    match level {
        _ if muted => "volume_off",
        l if l < 0.01 => "volume_mute",
        l if l < 0.5 => "volume_down",
        _ => "volume_up",
    }
}

/// Where the level runs from and how far, for a capsule at `x`: the middle of its round end
/// follows the pointer. A pointer at `p` means `(p - from) / length`.
pub fn travel(x: f64, w: f64, h: f64) -> (f64, f64) {
    (x + h / 2.0, (w - h).max(1.0))
}

fn filled(w: f64, h: f64, level: f64, muted: f64) -> f64 {
    h + (w - h).max(0.0) * level.clamp(0.0, 1.0) * (1.0 - muted.clamp(0.0, 1.0))
}

pub fn draw(s: &gtk::Snapshot, widget: &impl IsA<gtk::Widget>, cfg: &Config, pal: &Palette, b: Bar) {
    let (y, r) = (b.mid - b.h / 2.0, b.h / 2.0);
    draw::fill(s, &draw::round(b.x, y, b.w, b.h, r), pal.ink_main.alpha(0.09 + 0.05 * b.lit));
    let fill = draw::round(b.x, y, filled(b.w, b.h, b.level, b.muted), b.h, r);
    draw::fill(s, &fill, pal.risk.mix(pal.accent, b.muted));
    let big = b.h >= H;
    if !b.icon.is_empty() {
        let cx = b.x + r;
        crate::feel::scaled(s, b.give, cx, b.mid, || draw::icon(s, widget, cfg, b.icon, if big { 20.0 } else { 16.0 }, true, pal.on_accent, cx, b.mid));
    }
    let value = if b.muted > 0.5 { "Muted".to_string() } else { format!("{:.0}%", b.level * 100.0) };
    let px = if big { 13.0 } else { 12.0 };
    let number = |ink| draw::text(s, widget, cfg, &value, px, Face::Number(500), ink, b.x, b.mid, b.w - if big { 14.0 } else { 9.0 }, pango::Alignment::Right);
    number(pal.ink_meta);
    // Where the fill runs under the number, it changes ink with it.
    s.push_rounded_clip(&fill);
    number(pal.on_accent);
    s.pop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fill_ends_under_the_pointer_and_muted_leaves_the_round_end() {
        let (from, length) = travel(10.0, 240.0, H);
        for level in [0.0, 0.4, 1.0] {
            let pointer = from + length * level;
            assert!((10.0 + filled(240.0, H, level, 0.0) - H / 2.0 - pointer).abs() < 1e-9);
        }
        assert_eq!(filled(240.0, H, 0.8, 1.0), H);
    }
}
