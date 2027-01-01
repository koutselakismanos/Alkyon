//! The startup animation's picture, in the shell's own flat shapes. Alkyon is the kingfisher whose
//! nesting days calm the winter sea: it dives into rolling waves, the sea goes still, and the line
//! it leaves breaks into the letters of the name. The bird comes back up on the k. Then the
//! backdrop closes onto the notch, which it shares its colour with.

use gtk::{graphene, gsk, prelude::*};
use kit::motion::{self, Curve};
use kit::palette::Rgb;
use kit::shape;
use std::f64::consts::PI;

// Timeline, in milliseconds.
const BORN: f64 = 80.0;
const SEA_MS: f64 = 700.0;
const DIVE: f64 = 560.0;
const SPLASH: f64 = 1180.0;
const CALM_MS: f64 = 620.0;
const GATHER: f64 = 1420.0;
const UNFOLD: f64 = 1820.0;
const STAGGER: f64 = 60.0;
const UNFOLD_MS: f64 = 760.0;
const CLOSE: f64 = 3380.0;
const CLOSE_MS: f64 = 700.0;
const CLEAR: f64 = 3420.0;
const CLEAR_MS: f64 = 300.0;
const MELT: f64 = CLOSE + CLOSE_MS;
const MELT_MS: f64 = 140.0;
pub const END: f64 = MELT + MELT_MS;

/// The name, in units of a letter's width; y points down from the middle of the small letters.
const LINE: f64 = 0.225;
const LEFT: f64 = -0.5;
const RIGHT: f64 = 6.5;
const WIDE: f64 = RIGHT - LEFT + LINE;
/// The sea's level, which is the line the letters stand on.
const SEA: f64 = 0.5;
/// How far up l and k reach, and where the k stands, which is also where the bird goes in.
const TALL: f64 = -1.22;
const PERCH: f64 = 1.5;
const LETTERS: usize = 6;
/// Each letter's feet, where the pieces of the sea's line draw in to.
const FEET: [(usize, f64); 9] = [(0, 0.0), (0, 0.5), (1, 1.0), (K, PERCH), (K, 2.1), (3, 3.0), (4, 4.5), (5, 5.5), (5, RIGHT)];
const K: usize = 2;

/// The notch at rest: a shape hanging from the top edge's middle, or floating under it.
#[derive(Clone, Copy, Debug)]
pub struct Rest {
    pub top: f64,
    pub width: f64,
    pub depth: f64,
    pub radius: f64,
    pub float: f64,
}

pub struct Colors {
    pub body: Rgb,
    pub ink: Rgb,
    pub accent: Rgb,
}

/// A stroke that grows both ways from where it touches the sea, or the stroke before it.
struct Piece {
    letter: usize,
    line: gsk::PathMeasure,
    /// How far along the line it starts from, and its wait after the letter begins, of 0 to 1.
    from: f64,
    wait: f64,
}

pub struct Mark(Vec<Piece>);

impl Mark {
    pub fn new() -> Self {
        // `from` is a part of the whole length here.
        let piece = |letter, from: f64, wait, d: &str| {
            let line = gsk::PathMeasure::new(&gsk::Path::parse(d).expect("a letter's path"));
            let from = from * line.length() as f64;
            Piece { letter, line, from, wait }
        };
        Mark(vec![
            piece(0, 0.5, 0.0, "M0 -0.5A0.5 0.5 0 0 0 0 0.5A0.5 0.5 0 0 0 0 -0.5"),
            piece(0, 0.0, 0.12, "M0.5 0.5V-0.5"),
            piece(1, 0.0, 0.0, "M1 0.5V-1.22"),
            piece(K, 0.0, 0.0, "M1.5 0.5V-1.22"),
            piece(K, 0.0, 0.1, "M2.1 0.5L1.74 -0.13"),
            piece(K, 0.0, 0.34, "M1.5 0.12L2.06 -0.5"),
            piece(3, 0.5, 0.0, "M2.5 -0.5V0A0.5 0.5 0 0 0 3.5 0V-0.5"),
            piece(3, 0.0, 0.34, "M3.5 0V0.62A0.5 0.5 0 0 1 2.617 0.9414"),
            piece(4, 0.5, 0.0, "M4.5 -0.5A0.5 0.5 0 0 0 4.5 0.5A0.5 0.5 0 0 0 4.5 -0.5"),
            piece(5, 0.0, 0.0, "M5.5 0.5V-0.5"),
            piece(5, 0.0, 0.1, "M6.5 0.5V0A0.5 0.5 0 0 0 5.5 0"),
        ])
    }
}

/// 0 to 1 over `ms` from `from`.
fn span(t: f64, from: f64, ms: f64) -> f64 {
    ((t - from) / ms).clamp(0.0, 1.0)
}

fn mix(a: f64, b: f64, k: f64) -> f64 {
    a + (b - a) * k
}

fn disc(s: &gtk::Snapshot, x: f64, y: f64, r: f64, color: Rgb) {
    let shape = gsk::RoundedRect::from_rect(graphene::Rect::new((x - r) as f32, (y - r) as f32, (2.0 * r) as f32, (2.0 * r) as f32), r as f32);
    s.push_rounded_clip(&shape);
    s.append_color(&color.rgba(), shape.bounds());
    s.pop();
}

fn round(width: f64) -> gsk::Stroke {
    let pen = gsk::Stroke::new(width as f32);
    pen.set_line_cap(gsk::LineCap::Round);
    pen.set_line_join(gsk::LineJoin::Round);
    pen
}

/// The sea's height at `x`: rolling waves that the splash stills, and the ring that runs out from it.
fn swell(x: f64, t: f64) -> f64 {
    let s = t / 1000.0;
    let rolling = 1.0 - motion::IN_OUT_CUBIC.at(span(t, SPLASH, CALM_MS));
    let waves = 0.20 * (0.95 * x - 3.4 * s).sin() + 0.11 * (1.9 * x + 2.6 * s + 1.0).sin() + 0.05 * (3.7 * x - 5.0 * s).sin();
    let age = (t - SPLASH) / 1000.0;
    let ring = if age > 0.0 {
        let (d, front) = ((x - PERCH).hypot(0.25), 15.0 * age);
        let reach = (1.0 - ((d - front * 0.6) / (0.5 + front * 0.5)).powi(2)).max(0.0).powi(2);
        -0.65 * (-5.0 * age).exp() * reach * (4.2 * (d - front)).cos()
    } else {
        0.0
    };
    SEA + waves * rolling + ring * (1.0 - span(t, GATHER + 200.0, 200.0))
}

/// The sea as one line, out to `reach` either side at first, then as wide as the name.
fn sea(s: &gtk::Snapshot, t: f64, reach: f64, colors: &Colors) {
    let born = motion::STANDARD.at(span(t, BORN, SEA_MS));
    let gather = motion::IN_OUT_CUBIC.at(span(t, GATHER, UNFOLD - GATHER));
    let (left, right) = (mix(PERCH - reach * born, LEFT, gather), mix(PERCH + reach * born, RIGHT, gather));
    let b = gsk::PathBuilder::new();
    const STEPS: usize = 480;
    for i in 0..=STEPS {
        let x = mix(left, right, i as f64 / STEPS as f64);
        let y = swell(x, t) as f32;
        if i == 0 { b.move_to(x as f32, y); } else { b.line_to(x as f32, y); }
    }
    s.append_stroke(&b.to_path(), &round(mix(0.07, LINE * 0.6, gather)), &colors.accent.alpha(born).rgba());
}

/// Two outlines of the bird with the same points: a dart with its beak along x, and perched with
/// its feet on the origin. The beak's tip, then curves as two controls and an end each.
const DART: [(f64, f64); 18] = [
    (0.80, 0.0), (0.66, 0.03), (0.52, 0.05), (0.40, 0.08), (0.25, 0.16), (0.05, 0.17), (-0.15, 0.12), (-0.25, 0.10), (-0.35, 0.07), (-0.42, 0.05),
    (-0.50, 0.05), (-0.60, 0.05), (-0.68, 0.0), (-0.50, -0.06), (-0.22, -0.18), (0.12, -0.17), (0.24, -0.17), (0.36, -0.13),
];
const PERCHED: [(f64, f64); 18] = [
    (0.74, -0.62), (0.58, -0.58), (0.42, -0.55), (0.29, -0.53), (0.33, -0.34), (0.27, -0.08), (0.06, 0.0), (-0.02, 0.03), (-0.08, 0.03), (-0.13, 0.05),
    (-0.18, 0.14), (-0.23, 0.22), (-0.30, 0.27), (-0.36, 0.02), (-0.33, -0.30), (-0.17, -0.56), (-0.14, -0.90), (0.20, -0.96),
];
/// Where the outline comes back to its beak, in both.
const BROW: [(f64, f64); 2] = [(0.42, -0.06), (0.31, -0.68)];

fn bird(perched: bool) -> gsk::Path {
    let (p, brow) = if perched { (&PERCHED, BROW[1]) } else { (&DART, BROW[0]) };
    let at = |i: usize| (p[i].0 as f32, p[i].1 as f32);
    let b = gsk::PathBuilder::new();
    b.move_to(at(0).0, at(0).1);
    for i in (1..16).step_by(3) {
        let (c, d, e) = (at(i), at(i + 1), at(i + 2));
        b.cubic_to(c.0, c.1, d.0, d.1, e.0, e.1);
    }
    b.cubic_to(at(16).0, at(16).1, at(17).0, at(17).1, brow.0 as f32, brow.1 as f32);
    b.close();
    b.to_path()
}

/// The dive, from above the screen's `top` into the sea at the k's place.
fn dive(s: &gtk::Snapshot, t: f64, top: f64, colors: &Colors) {
    let k = (t - DIVE) / (SPLASH - DIVE);
    if !(0.0..1.25).contains(&k) { return; }
    // A falling curve: over from the left, then ever steeper.
    let (x, y) = (PERCH - 3.4 * (1.0 - k.min(1.0)).powf(1.5), mix(top - 1.0, SEA - 0.7, k * k));
    let (dx, dy) = (3.4 * 1.5 * (1.0 - k.min(1.0)).powf(0.5), 2.0 * k * (SEA + 0.3 - top));
    s.push_clip(&graphene::Rect::new(-50.0, (top - 3.0) as f32, 100.0, (SEA - top + 3.0) as f32));
    s.save();
    s.translate(&graphene::Point::new(x as f32, y as f32));
    s.rotate(dy.atan2(dx).to_degrees() as f32);
    s.scale(1.15 + 0.25 * k.min(1.0) as f32, 1.15 - 0.15 * k.min(1.0) as f32);
    s.append_fill(&bird(false), gsk::FillRule::Winding, &colors.accent.rgba());
    s.restore();
    s.pop();
}

/// The drops it throws up.
fn drops(s: &gtk::Snapshot, t: f64, colors: &Colors) {
    let age = (t - SPLASH) / 1000.0;
    if !(0.0..0.7).contains(&age) { return; }
    for (vx, vy, r) in [(-2.3, -4.0, 0.07), (-1.1, -5.6, 0.10), (0.35, -6.4, 0.07), (1.3, -5.0, 0.09), (2.5, -3.5, 0.06)] {
        let (x, y) = (PERCH + vx * age, SEA + vy * age + 11.0 * age * age);
        if y < SEA { disc(s, x, y, r * (1.0 - 0.5 * age / 0.7), colors.accent); }
    }
}

/// How far letter `n` has come, 0 to 1.
fn risen(n: usize, t: f64) -> f64 {
    span(t, UNFOLD + n as f64 * STAGGER, UNFOLD_MS)
}

fn opening() -> Curve {
    Curve::new(0.3, 0.0, 0.1, 1.0)
}

/// One letter, `p` of the way out of the sea.
fn letter(s: &gtk::Snapshot, mark: &Mark, n: usize, p: f64, colors: &Colors) {
    let open = opening();
    let color = colors.ink.mix(colors.accent, motion::STANDARD.at(span(p, 0.25, 0.6)));
    let width = mix(LINE * 0.6, LINE, open.at((p * 1.6).min(1.0)));
    // What is left of the sea's line draws in to the letter's foot, and goes once the letter stands.
    let drawn = open.at((p * 1.5).min(1.0));
    if drawn < 1.0 {
        let b = gsk::PathBuilder::new();
        for (i, (_, foot)) in FEET.iter().enumerate().filter(|(_, f)| f.0 == n) {
            let left = if i == 0 { LEFT } else { (FEET[i - 1].1 + foot) / 2.0 };
            let right = FEET.get(i + 1).map_or(RIGHT, |next| (foot + next.1) / 2.0);
            b.move_to(mix(left, *foot, drawn) as f32, SEA as f32);
            b.line_to(mix(right, *foot, drawn) as f32, SEA as f32);
        }
        s.append_stroke(&b.to_path(), &round(width * (1.0 - drawn).powf(0.3)), &color.rgba());
    }
    for piece in mark.0.iter().filter(|m| m.letter == n) {
        let grown = open.at(span(p, piece.wait, 1.0 - piece.wait));
        if grown <= 0.0 { continue; }
        let length = piece.line.length() as f64;
        let (a, z) = (piece.from * (1.0 - grown), mix(piece.from, length, grown));
        if z - a < 1e-3 { continue; }
        let b = gsk::PathBuilder::new();
        match (piece.line.point(a as f32), piece.line.point(z as f32)) {
            (Some(from), Some(to)) if grown < 1.0 => b.add_segment(&piece.line.path(), &from, &to),
            _ => b.add_path(&piece.line.path()),
        }
        s.append_stroke(&b.to_path(), &round(width * (grown * 6.0).min(1.0)), &color.rgba());
    }
}

/// The bird on the k: it comes up with the stem, rocks once, and sits.
fn perched(s: &gtk::Snapshot, t: f64, colors: &Colors) {
    let p = risen(K, t);
    if p <= 0.0 { return; }
    let y = mix(SEA + 0.35, TALL - LINE / 2.0, opening().at(p));
    let after = (t - UNFOLD - K as f64 * STAGGER - UNFOLD_MS * 0.35).max(0.0) / 1000.0;
    let rock = 13.0 * (-4.2 * after).exp() * (9.0 * after).sin();
    s.push_clip(&graphene::Rect::new(-50.0, -50.0, 100.0, (SEA + 50.0) as f32));
    s.save();
    s.translate(&graphene::Point::new(PERCH as f32, y as f32));
    s.rotate(rock as f32);
    s.append_fill(&bird(true), gsk::FillRule::Winding, &colors.accent.rgba());
    disc(s, 0.13, -0.66, 0.042, colors.body);
    s.restore();
    s.pop();
}

/// The backdrop's shape `k` of the way from the whole screen to the notch.
fn closing(w: f64, h: f64, rest: &Rest, k: f64) -> Rest {
    Rest {
        top: mix(0.0, rest.top, k),
        width: mix(w, rest.width, k),
        depth: mix(h, rest.depth, k),
        // Rounder on the way, as the shell's large panels are, down to the notch's own corners.
        radius: rest.radius * k + 64.0 * (PI * k.sqrt()).sin().max(0.0),
        float: rest.float * (k * 12.0).min(1.0),
    }
}

/// Draws the moment `t` milliseconds in on a `w` by `h` screen, closing onto `rest`, or fading
/// where there is no notch.
pub fn draw(s: &gtk::Snapshot, mark: &Mark, t: f64, w: f64, h: f64, colors: &Colors, rest: Option<Rest>) {
    let k = motion::IN_OUT_CUBIC.at(span(t, CLOSE, CLOSE_MS));
    let gone = match rest {
        Some(_) => span(t, MELT, MELT_MS),
        None => k,
    };
    if gone >= 1.0 {
        return;
    }
    let body = colors.body.alpha(1.0 - gone);
    match rest.filter(|_| k > 0.0) {
        Some(rest) => {
            let r = closing(w, h, &rest, k);
            if let Some((slab, coves)) = shape::island_parts(w / 2.0, r.top, r.width, r.depth, r.radius, 6.0 * (1.0 - r.float), r.radius * r.float) {
                s.push_rounded_clip(&slab);
                s.append_color(&body.rgba(), slab.bounds());
                s.pop();
                if let Some(c) = coves { s.append_fill(&c, gsk::FillRule::Winding, &body.rgba()); }
            }
        }
        None => s.append_color(&body.rgba(), &graphene::Rect::new(0.0, 0.0, w as f32, h as f32)),
    }

    // The mark goes along with the backdrop while it clears.
    let slab = rest.map_or(Rest { top: 0.0, width: w, depth: h, radius: 0.0, float: 0.0 }, |r| closing(w, h, &r, k));
    let clear = motion::STANDARD.at(span(t, CLEAR, CLEAR_MS));
    if clear >= 1.0 {
        return;
    }
    if t <= BORN {
        return;
    }
    let size = (h * 0.068).min(w * 0.6 / WIDE);
    let unit = size * (slab.depth / h).sqrt();
    s.save();
    s.translate(&graphene::Point::new((w / 2.0 - (LEFT + RIGHT) / 2.0 * unit) as f32, (slab.top + slab.depth / 2.0 + 0.3 * unit) as f32));
    s.scale(unit as f32, unit as f32);
    // Faded as one, so strokes don't show through where they meet.
    s.push_opacity(1.0 - clear);
    if t < UNFOLD {
        dive(s, t, -h / 2.0 / size, colors);
        sea(s, t, w / size * 0.6, colors);
        drops(s, t, colors);
    } else {
        perched(s, t, colors);
        for n in 0..LETTERS { letter(s, mark, n, risen(n, t), colors); }
    }
    s.pop();
    s.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backdrop_closes_from_the_whole_screen_onto_the_notch() {
        let rest = Rest { top: 6.0, width: 116.0, depth: 30.0, radius: 15.0, float: 1.0 };
        let (from, to) = (closing(1920.0, 1080.0, &rest, 0.0), closing(1920.0, 1080.0, &rest, 1.0));
        assert_eq!((from.top, from.width, from.depth, from.radius), (0.0, 1920.0, 1080.0, 0.0));
        assert_eq!((to.top, to.width, to.depth, to.float), (rest.top, rest.width, rest.depth, rest.float));
        assert!((to.radius - rest.radius).abs() < 1e-9);
    }

    #[test]
    fn the_sea_is_still_before_it_gathers_into_the_name() {
        for i in 0..40 {
            let x = LEFT + i as f64 * 0.18;
            assert!((swell(x, UNFOLD) - SEA).abs() < 1e-3);
        }
        assert!((0..40).any(|i| (swell(i as f64 * 0.3, SPLASH) - SEA).abs() > 0.1));
    }

    #[test]
    fn the_bird_sits_on_the_k_and_the_name_rests_before_it_clears() {
        const { assert!(UNFOLD + 5.0 * STAGGER + UNFOLD_MS < CLOSE - 300.0 && CLOSE <= CLEAR) };
        let stem = Mark::new().0.into_iter().find(|p| p.letter == K).unwrap();
        let top = stem.line.path().end_point().unwrap().position(&stem.line.path());
        assert!((top.x() as f64 - PERCH).abs() < 1e-3 && (top.y() as f64 - TALL).abs() < 1e-3);
    }
}
