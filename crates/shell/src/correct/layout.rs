//! What the same keys write in another keyboard layout, read from the system's own layouts.

use gtk::glib;
use kit::xkb::Id;
use std::collections::HashMap;
use xkbcommon::xkb;

/// A key with or without Shift.
type Press = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Out {
    Char(char),
    /// An accent that waits for its letter, as the combining character.
    Mark(char),
}

pub struct Layout {
    writes: HashMap<Press, Out>,
    keys: HashMap<Out, Press>,
}

const MARKS: [(u32, char); 12] = [
    (xkb::keysyms::KEY_dead_grave, '\u{300}'), (xkb::keysyms::KEY_dead_acute, '\u{301}'), (xkb::keysyms::KEY_dead_circumflex, '\u{302}'),
    (xkb::keysyms::KEY_dead_tilde, '\u{303}'), (xkb::keysyms::KEY_dead_macron, '\u{304}'), (xkb::keysyms::KEY_dead_breve, '\u{306}'),
    (xkb::keysyms::KEY_dead_abovedot, '\u{307}'), (xkb::keysyms::KEY_dead_diaeresis, '\u{308}'), (xkb::keysyms::KEY_dead_abovering, '\u{30a}'),
    (xkb::keysyms::KEY_dead_doubleacute, '\u{30b}'), (xkb::keysyms::KEY_dead_caron, '\u{30c}'), (xkb::keysyms::KEY_dead_cedilla, '\u{327}'),
];

fn normal(text: &str, mode: glib::NormalizeMode) -> String {
    glib::normalize(text, mode).to_string()
}

impl Layout {
    pub fn load(id: &Id) -> Option<Layout> {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(&context, "", "", id.0.as_str(), id.1.as_str(), None, xkb::KEYMAP_COMPILE_NO_FLAGS)?;
        let mut layout = Layout { writes: HashMap::new(), keys: HashMap::new() };
        for level in 0..2 {
            for code in map.min_keycode().raw()..=map.max_keycode().raw().min(255) {
                let &[sym] = map.key_get_syms_by_level(code.into(), 0, level) else { continue };
                let out = match MARKS.iter().find(|(s, _)| *s == sym.raw()) {
                    Some((_, mark)) => Out::Mark(*mark),
                    None => match char::from_u32(xkb::keysym_to_utf32(sym)) {
                        Some(c) if c > ' ' && c != '\u{7f}' => Out::Char(c),
                        _ => continue,
                    },
                };
                // The number pad comes after the keys people write with.
                layout.keys.entry(out).or_insert((code, level));
                layout.writes.insert((code, level), out);
            }
        }
        Some(layout)
    }

    /// The keys that write `c`.
    fn presses(&self, c: char) -> Option<Vec<Press>> {
        if let Some(p) = self.keys.get(&Out::Char(c)) {
            return Some(vec![*p]);
        }
        let apart = normal(c.encode_utf8(&mut [0; 4]), glib::NormalizeMode::Default);
        let mut parts = apart.chars();
        let base = parts.next()?;
        let mut all = parts.map(|m| self.keys.get(&Out::Mark(m)).copied()).collect::<Option<Vec<_>>>()?;
        if all.is_empty() {
            return None;
        }
        all.push(*self.keys.get(&Out::Char(base))?);
        Some(all)
    }

    /// Whether `text`'s letters can all be written with this layout.
    pub fn can(&self, text: &str) -> bool {
        text.chars().filter(|c| c.is_alphabetic()).all(|c| self.presses(c).is_some())
    }
}

/// `text`, typed with `from`, as the same keys write it with `to`.
pub fn convert(text: &str, from: &Layout, to: &Layout) -> String {
    let mut out = String::new();
    // Accents waiting for a letter, and what was typed for them.
    let (mut marks, mut typed) = (Vec::new(), String::new());
    for c in text.chars() {
        let Some(presses) = from.presses(c) else {
            out.push_str(&std::mem::take(&mut typed));
            marks.clear();
            out.push(c);
            continue;
        };
        for p in presses {
            match to.writes.get(&p) {
                Some(Out::Mark(m)) => {
                    marks.push(*m);
                    typed.push(c);
                }
                Some(Out::Char(k)) => {
                    let whole: String = std::iter::once(*k).chain(marks.drain(..)).collect();
                    let whole = normal(&whole, glib::NormalizeMode::DefaultCompose);
                    let waited = std::mem::take(&mut typed);
                    if whole.chars().count() == 1 {
                        out.push_str(&whole);
                    } else {
                        out.push_str(&waited);
                        out.push(*k);
                    }
                }
                None => out.push(c),
            }
        }
    }
    out.push_str(&typed);
    last_sigma(&out)
}

/// σ is ς at the end of a word.
fn last_sigma(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    (0..c.len()).map(|i| {
        let last = c[i] == 'σ' && i > 0 && c[i - 1].is_alphabetic() && c.get(i + 1).is_none_or(|n| !n.is_alphabetic());
        if last { 'ς' } else { c[i] }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_keys_write_the_other_language() {
        let load = |l: &str| Layout::load(&(l.into(), String::new()));
        let (Some(us), Some(gr)) = (load("us"), load("gr")) else { return };
        for (latin, greek) in [("geia", "γεια"), ("kalhm;era", "καλημέρα"), ("Ti k;aneiw", "Τι κάνεις"), ("hello", "ηελλο"), ("world,", "ςορλδ,"), ("p;ame;", "πάμε;")] {
            assert_eq!(convert(latin, &us, &gr), greek, "{latin}");
        }
        for (greek, latin) in [("ηελλο", "hello"), ("ςορλδ", "world"), ("τηε", "the"), ("καλημέρα", "kalhm;era"), ("ιτ'σ", "it's")] {
            assert_eq!(convert(greek, &gr, &us), latin, "{greek}");
        }
        assert_eq!(convert("geias", &us, &gr), "γειας");
        assert!(us.can("hello!") && !us.can("γεια") && gr.can("γειά") && !gr.can("hello"));
    }
}
