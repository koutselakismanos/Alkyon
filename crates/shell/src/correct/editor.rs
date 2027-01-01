//! Decides what to change, from the text before the cursor alone: it sees what an app shows of
//! its text field, never the keys.

use super::layout::{self, Layout};
use super::words::{self, Speller};

/// More typed at once than this was pasted or put there by the app.
const TYPED: usize = 3;
/// How much of the text is kept to tell what was added to it.
const TAIL: usize = 160;
/// How much the wrong-language key looks back.
const BACK: usize = 400;

/// Takes `delete` bytes before the cursor and `after` behind it away and writes `insert` there.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub delete: usize,
    pub after: usize,
    pub insert: String,
}

/// A change made, and what the text before the cursor is with it and was without it.
struct Made {
    with: String,
    without: String,
    /// The word that was typed, for a fix, and how long what ended it is.
    word: String,
    end: usize,
    /// The layouts it went from and to, for the wrong-language key.
    layouts: Option<(usize, usize)>,
}

/// Words to pick from for the one at the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub picks: Vec<String>,
    /// The first one is what the space bar would put there.
    pub sure: bool,
    /// The layout to go on with after picking the first one, which is the same keys' word there.
    pub layout: Option<usize>,
    /// The word as it is, and the text on either side of it, from a bit before to a bit after.
    word: String,
    before: String,
    after: String,
    /// How much of the word is before the cursor.
    at: usize,
}

impl Offer {
    pub fn word(&self) -> &str {
        &self.word
    }

    /// Whether `text` is what was there with one number typed at the cursor, and which
    /// pick that is. The one the space bar takes has no number.
    pub fn number(&self, text: &str, cursor: usize) -> Option<usize> {
        let (before, after) = text.split_at(cursor);
        let (rest, number) = before.char_indices().next_back().map(|(i, c)| (&before[..i], c))?;
        let same = cut(rest, &format!("{}{}", self.before, &self.word[..self.at])) && (after.starts_with(&format!("{}{}", &self.word[self.at..], self.after)));
        same.then(|| number.to_digit(10)).flatten().and_then(|n| (n as usize + usize::from(self.sure)).checked_sub(1)).filter(|i| (usize::from(self.sure)..self.picks.len()).contains(i))
    }

    /// Puts the pick at `i` in the word's place, and says which layout to go on with. `typed` is
    /// whether its number is in the text.
    pub fn take(&self, i: usize, typed: bool) -> Option<(Edit, Option<usize>)> {
        let edit = Edit { delete: self.at + usize::from(typed), after: self.word.len() - self.at, insert: self.picks.get(i)?.clone() };
        Some((edit, self.layout.filter(|_| i == 0)))
    }
}

/// What to offer for the word at the cursor, when it looks wrong.
pub fn offer(text: &str, cursor: usize, speller: &Speller, all: &[Layout], current: usize) -> Option<Offer> {
    let (before, after) = text.split_at(cursor);
    let letter = |c: &char| c.is_alphabetic() || words::quote(*c);
    // A Greek accent typed with English letters on is a ";" inside the word.
    let from = before.char_indices().rev().take_while(|(_, c)| letter(c)).last().map_or(cursor, |(i, _)| i);
    let to = cursor + after.chars().take_while(letter).map(char::len_utf8).sum::<usize>();
    let (word, ahead) = (&text[from..to], &text[..from]);
    let clear = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || "()\"“”«»‘,.!?;:·".contains(c));
    if from == cursor || !clear(ahead.chars().next_back()) || !clear(text[to..].chars().next()) {
        return None;
    }
    let mut picks = speller.offers(word, ahead);
    let sure = picks.first().is_some_and(|p| speller.fix(word, ahead, false).as_ref() == Some(p));
    let mut layout = None;
    if !sure && word.chars().count() > 2 && !speller.knows(word, false) && !speller.left(word)
        && let Some((a, b)) = pair(word, all, current) {
        let other = layout::convert(word, &all[a], &all[b]);
        if speller.knows(&other, true) {
            let other = speller.fix(&other, "", false).unwrap_or(other);
            picks.insert(0, other);
            picks.truncate(3);
            layout = Some(b);
        }
    }
    if picks.is_empty() {
        return None;
    }
    let after: String = text[to..].chars().take(20).collect();
    Some(Offer { picks, sure, layout, word: word.into(), before: tail(ahead, TAIL).into(), after, at: cursor - from })
}

/// A change on its way to the app. More may be typed before it gets there, and then it lands at
/// the end of that instead.
struct Sent {
    base: String,
    edit: Edit,
    /// What was typed on top of `base` meanwhile.
    more: String,
    /// How many times the app was heard since.
    heard: u32,
}

/// How a change went.
#[derive(Debug, PartialEq)]
pub enum Landed {
    /// Nothing is on its way.
    Yes,
    /// Not there yet.
    Waiting,
    /// It hit what was typed meanwhile, which this puts right.
    Wrong(Edit),
}

#[derive(Default)]
pub struct Editor {
    last: Option<String>,
    sent: Option<Sent>,
    /// How much was typed while a change was on its way, which is no paste.
    ahead: usize,
    made: Option<Made>,
    /// The word a fix has just put there, until it's asked for.
    pub fixed: Option<String>,
    /// A word whose fix was taken back.
    pub refused: Option<String>,
}

fn tail(text: &str, most: usize) -> &str {
    let mut at = text.len().saturating_sub(most);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    &text[at..]
}

/// The change from `old` to `new`, both before the cursor, leaving what they share alone.
fn change(old: &str, new: &str) -> Edit {
    let same = old.char_indices().zip(new.chars()).take_while(|((_, a), b)| a == b).last().map_or(0, |((i, a), _)| i + a.len_utf8());
    Edit { delete: old.len() - same, after: 0, insert: new[same..].into() }
}

/// What ends a word. Enter isn't here: it may have sent the message already.
fn ends(c: char) -> bool {
    matches!(c, ' ' | ',' | '.' | '!' | '?' | ';' | ':' | '·' | '\u{a0}')
}

impl Editor {
    /// Another field, or the cursor went elsewhere: nothing was typed yet.
    pub fn forget(&mut self) {
        self.last = None;
        self.made = None;
        self.sent = None;
        self.ahead = 0;
    }

    /// `edit` goes to the app, which said that `before` is before the cursor.
    pub fn send(&mut self, before: &str, edit: &Edit) {
        self.sent = Some(Sent { base: tail(before, TAIL).into(), edit: edit.clone(), more: String::new(), heard: 0 });
    }

    /// Looks for the last change in what the app now says is before the cursor.
    pub fn landed(&mut self, before: &str) -> Landed {
        let Some(mut sent) = self.sent.take() else { return Landed::Yes };
        let now = tail(before, TAIL);
        let put = |text: &str| text.get(..text.len().saturating_sub(sent.edit.delete)).map(|t| format!("{t}{}", sent.edit.insert));
        let was = format!("{}{}", sent.base, sent.more);
        let (Some(right), Some(got)) = (put(&sent.base), put(&was)) else { return Landed::Yes };
        if cut(now, &got) {
            if sent.more.is_empty() {
                return Landed::Yes;
            }
            let want = format!("{right}{}", sent.more);
            let edit = change(&got, &want);
            self.made = None;
            // Words that ended meanwhile are looked at once it's right.
            if self.ahead == 0 {
                self.last = Some(tail(&right, TAIL).into());
            }
            self.ahead += sent.more.chars().count();
            self.sent = Some(Sent { base: got, edit: edit.clone(), more: String::new(), heard: 0 });
            return Landed::Wrong(edit);
        }
        sent.heard += 1;
        if cut(now, &was) {
        } else if let Some(more) = added(&was, now, TYPED) {
            sent.more.push_str(more);
        } else if !sent.more.is_empty() && was.char_indices().next_back().is_some_and(|(i, _)| cut(now, &was[..i])) {
            sent.more.pop();
        } else {
            self.forget();
            return Landed::Yes;
        }
        // An app that doesn't do it at all.
        if sent.heard > 20 {
            self.forget();
            return Landed::Yes;
        }
        self.sent = Some(sent);
        Landed::Waiting
    }

    fn put(&mut self, old: &str, new: String, word: String, end: usize, layouts: Option<(usize, usize)>) -> Edit {
        let edit = change(old, &new);
        self.last = Some(tail(&new, TAIL).into());
        // Both from the same place on, so one can be turned into the other.
        let from = (old.len() - tail(old, TAIL).len()).min(old.len() - edit.delete);
        self.made = Some(Made { with: new[from..].into(), without: old[from..].into(), word, end, layouts });
        edit
    }

    /// The text before the cursor is now `before`. A fix for the word just ended, if it needs one.
    pub fn typed(&mut self, before: &str, speller: &Speller, sentences: bool) -> Option<Edit> {
        let now = tail(before, TAIL).to_string();
        let last = self.last.replace(now.clone());
        // Backspace right after a fix takes the fix back instead.
        if let Some(made) = self.made.take() {
            if cut(&now, &made.with) {
                self.made = Some(made);
                return None;
            }
            let back = made.with.char_indices().next_back().is_some_and(|(i, _)| cut(&now, &made.with[..i]));
            if back && made.end > 0 && made.layouts.is_none() {
                let (with, without) = (made.with.char_indices().next_back().map_or("", |(i, _)| &made.with[..i]), made.without.char_indices().next_back().map_or("", |(i, _)| &made.without[..i]));
                let edit = change(with, without);
                self.last = Some(without.into());
                self.refused = Some(made.word);
                return Some(edit);
            }
        }
        let last = last?;
        let most = TYPED + std::mem::take(&mut self.ahead);
        let added = added(&last, &now, most)?;
        if added.chars().count() > most {
            return None;
        }
        let (at, end) = added.char_indices().find(|(_, c)| ends(*c))?;
        let stop = before.len() - added.len() + at;
        let text = &before[..stop];
        let from = text.char_indices().rev().take_while(|(_, c)| c.is_alphabetic() || words::quote(*c)).last()?.0;
        let word = &text[from..];
        let ahead = &text[..from];
        // Inside an address, a path, a name with digits or the like, it isn't a word.
        if !ahead.chars().next_back().is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '"' | '“' | '«' | '‘')) {
            return None;
        }
        if word == "i" && end == '.' {
            return None;
        }
        let right = speller.fix(word, ahead, sentences)?;
        let (word, rest) = (word.to_string(), &before[stop..]);
        let new = format!("{ahead}{right}{rest}");
        self.fixed = Some(right);
        Some(self.put(before, new, word, rest.len(), None))
    }

    /// The last words as the same keys write them in the next layout, and which layout that is.
    /// Pressed again right after, it puts them back.
    pub fn flip(&mut self, before: &str, selected: Option<&str>, all: &[Layout], current: usize, speller: &Speller) -> Option<(Edit, usize)> {
        if let Some(text) = selected {
            let (from, to) = pair(text, all, current)?;
            let new = layout::convert(text, &all[from], &all[to]);
            self.forget();
            // What is written takes the selection's place.
            return Some((Edit { delete: 0, after: 0, insert: new }, to));
        }
        if let Some(made) = self.made.take_if(|m| m.layouts.is_some() && cut(before, &m.with)) {
            let (from, to) = made.layouts?;
            let edit = change(&made.with, &made.without);
            self.last = Some(made.without.clone());
            self.made = Some(Made { with: made.without, without: made.with, layouts: Some((to, from)), ..made });
            return Some((edit, from));
        }
        let line = tail(before, BACK);
        let line = line.rsplit('\n').next().unwrap_or(line);
        // Each word's start, from the last one back.
        let mut tokens: Vec<(usize, &str)> = Vec::new();
        let mut at = 0;
        for part in line.split_inclusive(char::is_whitespace) {
            let word = part.trim_end();
            if !word.is_empty() {
                tokens.push((at, word));
            }
            at += part.len();
        }
        let (end, last) = *tokens.iter().rev().find(|(_, w)| w.chars().any(char::is_alphabetic))?;
        let (from, to) = pair(last, all, current)?;
        // Words before it go along while they are clearly wrong as well. One that is right in both
        // languages goes with the ones around it.
        let (mut start, mut maybe) = (end, None);
        let mut whole = true;
        for (i, word) in tokens.iter().rev().skip_while(|(i, _)| *i >= end) {
            if !word.chars().any(char::is_alphabetic) {
                continue;
            }
            let other = layout::convert(word, &all[from], &all[to]);
            let bare = |w: &str| w.trim_matches(|c: char| !c.is_alphabetic()).to_string();
            let (wrong, right) = (bare(word), bare(&other));
            let reads = speller.knows(&right, true) || speller.knows(&right.to_lowercase(), true);
            if pair(word, all, from) != Some((from, to)) || !reads {
                whole = false;
                break;
            }
            if speller.knows(&wrong, false) {
                maybe = Some(*i);
            } else {
                start = *i;
                maybe = None;
            }
        }
        if whole && let Some(i) = maybe {
            start = i;
        }
        let from_at = before.len() - line.len() + start;
        let old = &before[from_at..];
        let new = layout::convert(old, &all[from], &all[to]);
        if new == old {
            return None;
        }
        let new = format!("{}{new}", &before[..from_at]);
        Some((self.put(before, new, String::new(), 0, Some((from, to))), to))
    }
}

/// Whether two ends of the same text agree, where one may reach further back.
fn cut(a: &str, b: &str) -> bool {
    a.ends_with(b) || !a.is_empty() && b.ends_with(a)
}

/// What was typed between `last` and `now`, the same text's end before and after.
fn added<'a>(last: &str, now: &'a str, most: usize) -> Option<&'a str> {
    now.char_indices().rev().take(most + 1).map(|(i, _)| i).find(|i| {
        let rest = &now[..*i];
        // A full window moves along with the text.
        rest == last || now.len() + 4 >= TAIL && !rest.is_empty() && last.ends_with(rest)
    }).map(|i| &now[i..])
}

/// The layout `text` was typed with, and the one it was meant for.
fn pair(text: &str, all: &[Layout], current: usize) -> Option<(usize, usize)> {
    if all.len() < 2 || !text.chars().any(char::is_alphabetic) {
        return None;
    }
    let from = (0..all.len()).map(|i| (current + i) % all.len()).find(|i| all[*i].can(text))?;
    Some((from, (from + 1) % all.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reading the dictionaries takes a while, so the tests share them.
    fn speller() -> std::sync::MutexGuard<'static, Speller> {
        static ONE: std::sync::LazyLock<std::sync::Mutex<Speller>> = std::sync::LazyLock::new(|| Speller::load(std::iter::empty()).into());
        let mut one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        one.own(std::iter::empty());
        one
    }

    /// Types `keys` one at a time into `text`, fixing as it goes. `<` is Backspace.
    fn write(e: &mut Editor, s: &Speller, text: &mut String, keys: &str) {
        e.typed(text, s, true);
        for k in keys.chars() {
            if k == '<' { text.pop(); } else { text.push(k); }
            if let Some(edit) = e.typed(text, s, true) {
                text.truncate(text.len() - edit.delete);
                text.push_str(&edit.insert);
                assert_eq!(e.typed(text, s, true), None);
            }
        }
    }

    fn after(start: &str, keys: &str) -> String {
        let mut text = start.to_string();
        write(&mut Editor::default(), &speller(), &mut text, keys);
        text
    }

    #[test]
    fn small_mistakes_go_as_they_are_typed() {
        assert_eq!(after("", "i think i dont know. maybe"), "I think I don't know. maybe");
        assert_eq!(after("", "i know. maybe teh one,"), "I know. Maybe the one,");
        assert_eq!(after("", "see www.teh.com and /teh i.e. a_teh "), "see www.teh.com and /teh i.e. a_teh ");
        let long = "word ".repeat(60);
        assert_eq!(after(&long, "teh "), format!("{long}the "));
    }

    /// Types into an app that hears of changes only `lag` keys later.
    fn late(keys: &str, lag: usize) -> String {
        let (mut e, s) = (Editor::default(), speller());
        let (mut text, mut told, mut way) = (String::new(), std::collections::VecDeque::from([String::new()]), std::collections::VecDeque::new());
        let keys = keys.chars().map(Some).chain(std::iter::repeat_n(None, 40));
        for (at, key) in keys.enumerate() {
            while way.front().is_some_and(|(due, _)| *due <= at) {
                let Some((_, edit)): Option<(usize, Edit)> = way.pop_front() else { break };
                text.truncate(text.len() - edit.delete);
                text.push_str(&edit.insert);
                told.push_back(text.clone());
            }
            if let Some(c) = key {
                text.push(c);
                told.push_back(text.clone());
            }
            while let Some(now) = told.pop_front() {
                let edit = match e.landed(&now) {
                    Landed::Waiting => None,
                    Landed::Wrong(edit) => Some(edit),
                    Landed::Yes => e.typed(&now, &s, true),
                };
                if let Some(edit) = edit {
                    e.send(&now, &edit);
                    way.push_back((at + lag, edit));
                }
            }
        }
        text
    }

    #[test]
    fn typing_on_while_a_fix_is_on_its_way_harms_nothing() {
        for lag in 0..7 {
            assert_eq!(late("i will send it", lag), "I will send it", "{lag}");
            assert_eq!(late("so teh other one", lag), "so the other one", "{lag}");
        }
        assert_eq!(late("i dont know", 3), "I don't know");
    }

    #[test]
    fn backspace_takes_a_fix_back_and_it_stays_back() {
        let (mut e, mut s, mut text) = (Editor::default(), speller(), String::new());
        write(&mut e, &s, &mut text, "so teh <");
        assert_eq!(text, "so teh");
        assert_eq!(e.refused.as_deref(), Some("teh"));
        s.leave("teh");
        write(&mut e, &s, &mut text, " x");
        assert_eq!(text, "so teh x");
        // A Backspace later on is only that.
        let mut text = String::new();
        write(&mut e, &s, &mut text, "hte x<<");
        assert_eq!(text, "the");
    }

    #[test]
    fn a_paste_or_a_moved_cursor_changes_nothing() {
        let (mut e, s) = (Editor::default(), speller());
        assert_eq!(e.typed("so", &s, true), None);
        assert_eq!(e.typed("so and teh ", &s, true), None);
        assert_eq!(e.typed("so and teh ", &s, true), None);
        assert_eq!(e.typed("so and teh", &s, true), None);
    }

    fn flipped(text: &str) -> Option<(String, usize)> {
        let all: Vec<Layout> = ["us", "gr"].iter().filter_map(|l| Layout::load(&((*l).into(), String::new()))).collect();
        let (edit, to) = Editor::default().flip(text, None, &all, 0, &speller())?;
        Some((format!("{}{}", &text[..text.len() - edit.delete], edit.insert), to))
    }

    #[test]
    fn the_last_words_change_language() {
        let says = |t: &str| flipped(t).map(|f| f.0);
        assert_eq!(flipped("geia"), Some(("γεια".into(), 1)));
        assert_eq!(flipped("ηελλο "), Some(("hello ".into(), 0)));
        assert_eq!(says("12 !"), None);
        // The rest needs the dictionaries.
        let both = { let s = speller(); s.knows("hello", false) && s.knows("είναι", false) };
        if both {
            assert_eq!(says("I said kalhm;era").as_deref(), Some("I said καλημέρα"));
            assert_eq!(says("I don't know, pame geia").as_deref(), Some("I don't know, παμε γεια"));
            assert_eq!(says("kalhm;era ti k;aneiw").as_deref(), Some("καλημέρα τι κάνεις"));
            assert_eq!(says("πάμε τηισ ςεεκ").as_deref(), Some("πάμε this week"));
        }
    }

    #[test]
    fn the_same_key_again_puts_the_words_back() {
        let all: Vec<Layout> = ["us", "gr"].iter().filter_map(|l| Layout::load(&((*l).into(), String::new()))).collect();
        let (mut e, s) = (Editor::default(), speller());
        let first = e.flip("geia", None, &all, 0, &s);
        assert_eq!(first, Some((Edit { delete: 4, after: 0, insert: "γεια".into() }, 1)));
        assert_eq!(e.flip("γεια", None, &all, 1, &s), Some((Edit { delete: 8, after: 0, insert: "geia".into() }, 0)));
        assert_eq!(e.flip("geia", None, &all, 0, &s), Some((Edit { delete: 4, after: 0, insert: "γεια".into() }, 1)));
        assert_eq!(e.flip("x geia", Some("geia"), &all, 0, &s), Some((Edit { delete: 0, after: 0, insert: "γεια".into() }, 1)));
    }

    fn pick(text: &str, n: usize) -> Option<(String, Option<usize>)> {
        let all: Vec<Layout> = ["us", "gr"].iter().filter_map(|l| Layout::load(&((*l).into(), String::new()))).collect();
        // "|" is the cursor.
        let (at, text) = (text.find('|')?, text.replace('|', ""));
        let offer = offer(&text, at, &speller(), &all, 0)?;
        let typed = format!("{}{n}{}", &text[..at], &text[at..]);
        assert_eq!(offer.number(&format!("{}x{}", &text[..at], &text[at..]), at + 1), None);
        let (edit, layout) = offer.take(offer.number(&typed, at + 1)?, true)?;
        Some((format!("{}{}{}", &typed[..at + 1 - edit.delete], edit.insert, &typed[at + 1 + edit.after..]), layout))
    }

    #[test]
    fn a_number_picks_a_word_and_is_gone_again() {
        let both = { let s = speller(); s.knows("hello", false) && s.knows("είναι", false) };
        if !both {
            return;
        }
        let says = |t: &str, n| pick(t, n).map(|p| p.0);
        // The space bar takes the first one here, so 1 is the one after it.
        let first = offer("open the windwo", 15, &speller(), &[], 0);
        let second = first.as_ref().filter(|o| o.sure && o.picks[0] == "window").and_then(|o| o.picks.get(1)).cloned();
        assert!(first.is_some_and(|o| o.sure));
        assert_eq!(says("open the windwo|", 1), second.as_ref().map(|w| format!("open the {w}")));
        assert_eq!(says("open the win|dwo now", 1), second.map(|w| format!("open the {w} now")));
        assert_eq!(says("open the windwo|", 0), None);
        assert!(says("τα λέμε ποτε|", 2).is_some_and(|t| t == "τα λέμε πότε" || t == "τα λέμε ποτέ"));
        assert_eq!(says("open the window|", 1), None);
        assert_eq!(says("open /the/windwo|", 1), None);
        assert_eq!(pick("kalhmera|", 1), Some(("καλημέρα".into(), Some(1))));
    }
}
