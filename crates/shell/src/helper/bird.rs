//! The helper's kingfisher, the bird on Alkyon's name. It looks left; the caller mirrors it.

use gtk::cairo;
use kit::palette::Rgb;
use std::f64::consts::{PI, TAU};

/// The box it's drawn in, with room to hop and tilt.
pub const SIZE: f64 = 100.0;

const BLUE: Rgb = Rgb::new(0.184, 0.561, 0.839);
const DEEP: Rgb = Rgb::new(0.082, 0.369, 0.643);
const PALE: Rgb = Rgb::new(0.545, 0.812, 0.965);
const ORANGE: Rgb = Rgb::new(0.949, 0.545, 0.243);
const WHITE: Rgb = Rgb::new(0.984, 0.976, 0.957);
const DARK: Rgb = Rgb::new(0.094, 0.125, 0.18);

/// Each from 0 to 1 unless it says otherwise.
#[derive(Clone, Copy, Default)]
pub struct Pose {
    /// Of the head, in radians; down toward the bill is positive.
    pub tilt: f64,
    pub crest: f64,
    pub hop: f64,
    /// The eye, from open to closed.
    pub blink: f64,
    /// Where the eye looks: -1 ahead to 1 back.
    pub look: f64,
    pub wing: f64,
}

fn ink(c: &cairo::Context, color: Rgb) {
    c.set_source_rgb(color.r, color.g, color.b);
}

fn shape(c: &cairo::Context, color: Rgb, path: impl FnOnce(&cairo::Context)) {
    c.new_path();
    path(c);
    c.close_path();
    ink(c, color);
    let _ = c.fill();
}

fn oval(c: &cairo::Context, color: Rgb, x: f64, y: f64, rx: f64, ry: f64) {
    if ry < 0.05 {
        return;
    }
    let _ = c.save();
    c.translate(x, y);
    c.scale(rx, ry);
    shape(c, color, |c| c.arc(0.0, 0.0, 1.0, 0.0, TAU));
    let _ = c.restore();
}

pub fn draw(c: &cairo::Context, p: &Pose) {
    let _ = c.save();
    let lift = 11.0 * p.hop;
    // Its shadow on whatever it sits on, smaller as it's higher.
    c.set_source_rgba(0.0, 0.0, 0.0, 0.2 - 0.1 * p.hop);
    let _ = c.save();
    c.translate(57.0, 93.5);
    c.scale(20.0 - 5.0 * p.hop, 2.6);
    c.arc(0.0, 0.0, 1.0, 0.0, TAU);
    let _ = c.restore();
    let _ = c.fill();
    c.translate(0.0, -lift);
    body(c, p);
    head(c, p);
    let _ = c.restore();
}

fn body(c: &cairo::Context, p: &Pose) {
    shape(c, DEEP, |c| {
        c.move_to(70.0, 70.0);
        c.curve_to(80.0, 76.0, 88.0, 84.0, 92.0, 90.0);
        c.curve_to(93.0, 92.5, 90.0, 93.5, 88.0, 92.5);
        c.curve_to(78.0, 90.0, 70.0, 86.0, 62.0, 80.0);
    });
    ink(c, ORANGE.mix(DEEP, 0.82));
    c.set_line_width(2.6);
    c.set_line_cap(cairo::LineCap::Round);
    for x in [51.0, 60.0] {
        c.move_to(x, 84.0);
        c.line_to(x, 92.5);
        c.line_to(x - 4.5, 92.5);
        let _ = c.stroke();
    }
    shape(c, ORANGE, |c| {
        c.move_to(38.0, 50.0);
        c.curve_to(32.0, 68.0, 38.0, 87.0, 56.0, 88.0);
        c.curve_to(72.0, 88.5, 80.0, 74.0, 76.0, 58.0);
        c.curve_to(72.0, 44.0, 46.0, 40.0, 38.0, 50.0);
    });
    // The wing turns out from the shoulder.
    let _ = c.save();
    c.translate(68.0, 50.0);
    c.rotate(-0.75 * p.wing);
    c.translate(-68.0, -50.0);
    shape(c, BLUE, |c| {
        c.move_to(60.0, 46.0);
        c.curve_to(48.0, 58.0, 54.0, 76.0, 80.0, 85.0);
        c.curve_to(83.0, 70.0, 82.0, 52.0, 72.0, 44.0);
    });
    for (x, y) in [(63.0, 58.0), (68.0, 65.0), (70.0, 56.0), (74.0, 71.0)] {
        oval(c, PALE, x, y, 1.7, 1.7);
    }
    let _ = c.restore();
}

fn head(c: &cairo::Context, p: &Pose) {
    let _ = c.save();
    c.translate(54.0, 46.0);
    c.rotate(-p.tilt);
    c.translate(-54.0, -46.0);
    // The crest: feathers at the back that stand up as it listens.
    for (i, (len, at)) in [(15.0, 0.1), (18.0, -0.28), (15.0, -0.66)].into_iter().enumerate() {
        let _ = c.save();
        c.translate(64.0, 25.0);
        c.rotate(at + 0.35 - (0.45 + 0.12 * i as f64) * p.crest);
        let len = len * (0.72 + 0.38 * p.crest);
        shape(c, if i == 1 { BLUE } else { DEEP }, |c| {
            c.move_to(-8.0, -6.0);
            c.curve_to(0.0, -7.0, len * 0.7, -4.0, len, 0.0);
            c.curve_to(len * 0.6, 3.5, 0.0, 6.0, -8.0, 6.0);
        });
        let _ = c.restore();
    }
    // The bill, in two halves.
    shape(c, DARK.mix(WHITE, 0.88), |c| {
        c.move_to(36.0, 38.0);
        c.line_to(5.0, 43.2);
        c.curve_to(3.4, 43.6, 3.6, 44.8, 5.2, 45.0);
        c.line_to(36.0, 50.0);
    });
    shape(c, DARK, |c| {
        c.move_to(37.0, 33.0);
        c.curve_to(26.0, 37.0, 14.0, 40.5, 4.4, 43.2);
        c.curve_to(3.4, 43.6, 3.6, 44.4, 4.8, 44.4);
        c.line_to(38.0, 44.6);
    });
    oval(c, BLUE, 52.0, 36.0, 22.5, 21.0);
    // Cheek and throat.
    shape(c, ORANGE, |c| {
        c.move_to(36.0, 43.0);
        c.curve_to(44.0, 38.0, 60.0, 39.0, 67.0, 45.0);
        c.curve_to(62.0, 51.0, 46.0, 53.0, 36.0, 48.0);
    });
    shape(c, WHITE, |c| {
        c.move_to(34.0, 48.0);
        c.curve_to(42.0, 50.0, 56.0, 51.0, 66.5, 46.5);
        c.curve_to(64.0, 57.0, 44.0, 62.0, 34.0, 48.0);
    });
    for (x, y) in [(50.0, 20.5), (57.0, 21.5), (45.0, 23.0), (62.5, 26.0), (53.5, 25.0)] {
        oval(c, PALE, x, y, 1.5, 1.5);
    }
    let (x, y) = (43.5, 34.5);
    let open = 1.0 - p.blink;
    oval(c, DEEP, x, y, 7.2, 7.2);
    oval(c, WHITE, x, y, 6.2, 6.2 * open);
    let gaze = x + 1.3 * p.look;
    oval(c, DARK, gaze, y, 4.7, 4.7 * open);
    oval(c, WHITE, gaze - 1.5, y - 1.7, 1.5, 1.5 * open);
    if p.blink > 0.6 {
        ink(c, DARK);
        c.set_line_width(1.5);
        c.arc(x, y - 1.5, 5.0, 0.2 * PI, 0.8 * PI);
        let _ = c.stroke();
    }
    let _ = c.restore();
}
