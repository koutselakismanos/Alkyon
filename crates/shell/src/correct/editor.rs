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
    /// It landed in the wrong place and left `base`, which should have been this.
    want: Option<String>,
    /// How many times the app was heard since.
    heard: u32,
}

#[derive(Default)]
pub struct Editor {
    /// The text as far as it was looked at, and as it was told last.
    last: Option<String>,
    seen: Option<String>,
    sent: Option<Sent>,
    /// How much was typed after `last`, key by key, so it is no paste.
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
        self.seen = None;
        self.made = None;
        self.sent = None;
        self.ahead = 0;
    }

    /// `edit` goes to the app, which said that `before` is before the cursor.
    pub fn send(&mut self, before: &str, edit: &Edit) {
        self.sent = Some(Sent { base: tail(before, TAIL).into(), edit: edit.clone(), more: String::new(), want: None, heard: 0 });
    }

    /// Whether a change hasn't shown up yet, or is in the wrong place.
    pub fn open(&self) -> bool {
        self.sent.is_some()
    }

    pub fn wrong(&self) -> bool {
        self.sent.as_ref().is_some_and(|s| s.want.is_some())
    }

    /// Looks for the last change in what the app now says is before the cursor.
    pub fn heard(&mut self, before: &str) {
        let Some(mut sent) = self.sent.take() else { return };
        let now = tail(before, TAIL);
        let was = format!("{}{}", sent.base, sent.more);
        if sent.want.is_none() {
            let put = |text: &str| text.get(..text.len().saturating_sub(sent.edit.delete)).map(|t| format!("{t}{}", sent.edit.insert));
            let (Some(right), Some(got)) = (put(&sent.base), put(&was)) else { return };
            if cut(now, &got) {
                if sent.more.is_empty() {
                    return;
                }
                self.made = None;
                // Words that ended meanwhile are looked at once it's right.
                if self.ahead == 0 {
                    self.last = Some(tail(&right, TAIL).into());
                }
                self.ahead += sent.more.chars().count();
                self.sent = Some(Sent { want: Some(format!("{right}{}", sent.more)), base: got, more: String::new(), heard: 0, ..sent });
                return;
            }
        }
        sent.heard += 1;
        // GTK tells what is left before the new words are in.
        let left = was.get(..was.len().saturating_sub(sent.edit.delete)).unwrap_or_default();
        let half = sent.want.is_none() && sent.edit.delete > 0 && (now == left || !left.is_empty() && cut(now, left));
        if half || cut(now, &was) {
        } else if let Some(more) = added(&was, now, TYPED) {
            sent.more.push_str(more);
        } else if !sent.more.is_empty() && was.char_indices().next_back().is_some_and(|(i, _)| cut(now, &was[..i])) {
            sent.more.pop();
        } else {
            return self.forget();
        }
        // An app that doesn't do it at all.
        if sent.heard > 40 {
            return self.forget();
        }
        self.sent = Some(sent);
    }

    /// Puts a change right that hit what was typed meanwhile. For when the app has been quiet, so
    /// that this doesn't happen again. An app can only take away what it told, which is `before`.
    pub fn mend(&mut self, before: &str) -> Option<Edit> {
        let sent = self.sent.take_if(|s| s.want.is_some())?;
        let (got, want) = (format!("{}{}", sent.base, sent.more), format!("{}{}", sent.want?, sent.more));
        let edit = change(&got, &want);
        if edit.delete > before.len() || !cut(tail(before, TAIL), &got) {
            self.forget();
            return None;
        }
        self.ahead += sent.more.chars().count();
        self.seen = Some(tail(&want, TAIL).into());
        self.sent = Some(Sent { base: got, edit: edit.clone(), more: String::new(), want: None, heard: 0 });
        Some(edit)
    }

    /// Keeps up with what is typed until `typed` looks at it.
    pub fn follow(&mut self, before: &str) {
        let now = tail(before, TAIL);
        let seen = self.seen.replace(now.into());
        let Some(seen) = seen.filter(|_| self.last.is_some()) else {
            self.last = Some(now.into());
            self.ahead = 0;
            return;
        };
        if cut(now, &seen) {
        } else if let Some(more) = added(&seen, now, TYPED) {
            self.ahead += more.chars().count();
        } else if seen.char_indices().next_back().is_some_and(|(i, _)| cut(now, &seen[..i])) {
            if self.ahead > 0 {
                self.ahead -= 1;
            } else if self.made.is_none() {
                self.last = Some(now.into());
            }
        } else {
            self.last = Some(now.into());
            self.made = None;
            self.ahead = 0;
        }
    }

    fn put(&mut self, old: &str, new: String, word: String, end: usize, layouts: Option<(usize, usize)>) -> Edit {
        let edit = change(old, &new);
        self.last = Some(tail(&new, TAIL).into());
        self.seen = self.last.clone();
        // Both from the same place on, so one can be turned into the other.
        let from = (old.len() - tail(old, TAIL).len()).min(old.len() - edit.delete);
        self.made = Some(Made { with: new[from..].into(), without: old[from..].into(), word, end, layouts });
        edit
    }

    /// The text before the cursor is now `before`. A fix for the word just ended, if it needs one.
    pub fn typed(&mut self, before: &str, speller: &Speller, sentences: bool) -> Option<Edit> {
        let now = tail(before, TAIL).to_string();
        let last = self.last.replace(now.clone());
        let ahead = std::mem::take(&mut self.ahead);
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
                self.seen = self.last.clone();
                self.refused = Some(made.word);
                return Some(edit);
            }
        }
        // An app may tell less than that by now.
        let added = match ahead {
            0 => added(&last?, &now, TYPED)?,
            n => now.char_indices().rev().take(n).last().map(|(i, _)| &now[i..])?,
        };
        let start = before.len() - added.len();
        let (stop, word, right) = added.char_indices().filter(|(_, c)| ends(*c)).find_map(|(at, end)| {
            let text = &before[..start + at];
            let from = text.char_indices().rev().take_while(|(_, c)| c.is_alphabetic() || words::quote(*c)).last()?.0;
            let (ahead, word) = text.split_at(from);
            // Inside an address, a path, a name with digits or the like, it isn't a word.
            let clear = ahead.chars().next_back().is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '"' | '“' | '«' | '‘'));
            if !clear || word == "i" && end == '.' {
                return None;
            }
            Some((text.len(), word.to_string(), speller.fix(word, ahead, sentences)?))
        })?;
        let rest = &before[stop..];
        let new = format!("{}{right}{rest}", &before[..stop - word.len()]);
        let done = new.len() - rest.len() + rest.chars().next().map_or(0, char::len_utf8);
        let more = new[done..].chars().count();
        let edit = self.put(before, new.clone(), word, rest.len(), None);
        self.fixed = Some(right);
        // What was typed after that word is looked at next, and Backspace belongs to it.
        if more > 0 {
            self.last = Some(tail(&new[..done], TAIL).into());
            self.ahead = more;
            self.made = None;
        }
        Some(edit)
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
            self.seen = self.last.clone();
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
        // Some apps tell only the last few words, so the start moves along with the text.
        rest == last || rest.len().min(last.len()) > 2 && (last.ends_with(rest) || rest.ends_with(last))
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

    /// Types into an app where a change arrives `lag` after what it answers, with a key every
    /// `gap`, and which tells a few words at most, as GTK does.
    fn late(keys: &str, gap: usize, lag: usize) -> String {
        let (mut e, s) = (Editor::default(), speller());
        let (mut text, mut told, mut quiet) = (String::new(), vec![String::new()], 0);
        let mut way: std::collections::VecDeque<(usize, Edit)> = Default::default();
        let mut keys = keys.chars();
        let (mut known, mut wrote, mut think) = (None::<usize>, 0, None);
        for at in 0..2000 {
            while way.front().is_some_and(|(due, _)| *due <= at) {
                let Some((_, edit)) = way.pop_front() else { break };
                text.truncate(text.len() - edit.delete);
                told.push(text.clone());
                text.push_str(&edit.insert);
                told.push(text.clone());
            }
            if at % gap == 0 && let Some(c) = keys.next() {
                text.push(c);
                told.push(text.clone());
            }
            let hold = match known { Some(l) if l < 3 => 0, l => l.map_or(40, |l| (2 * l).max(40)) };
            let window = |t: &str| t[t.rmatch_indices(' ').nth(3).map_or(0, |(i, _)| i + 1)..].to_string();
            quiet = if told.is_empty() { quiet + 1 } else { 0 };
            let mut send = |e: &mut Editor, now: &str, edit: Edit, mend: bool| {
                if !mend { e.send(now, &edit); }
                way.push_back((at + lag, edit));
            };
            for now in told.drain(..) {
                let (now, open) = (window(&now), e.open() && !e.wrong());
                e.heard(&now);
                if open && (!e.open() || e.wrong()) { known = Some(at - wrote); }
                if !e.open() {
                    e.follow(&now);
                    think = Some(at + hold);
                }
            }
            if think.is_some_and(|t| t <= at) && !e.open() {
                think = None;
                let now = window(&text);
                if let Some(edit) = e.typed(&now, &s, true) {
                    wrote = at;
                    send(&mut e, &now, edit, false);
                }
            }
            if quiet > hold.max(3) && e.wrong() {
                let now = window(&text);
                if let Some(edit) = e.mend(&now) {
                    send(&mut e, &now, edit, true);
                }
            }
        }
        text
    }

    #[test]
    fn typing_on_while_a_fix_is_on_its_way_harms_nothing() {
        for (gap, lag) in [(10, 1), (10, 4), (10, 9), (10, 11), (10, 25), (3, 1), (3, 2), (1, 1), (1, 4)] {
            assert_eq!(late("i will", gap, lag), "I will", "{gap} {lag}");
            assert_eq!(late("so teh other", gap, lag), "so the other", "{gap} {lag}");
        }
        assert_eq!(late("i send tommorow", 10, 4), "I send tommorow");
        // This one needs the dictionary.
        if speller().knows("hello", false) {
            assert_eq!(late("it is one of those and we will tihnk ", 10, 4), "it is one of those and we will think ");
        }
        assert_eq!(late("i dont ", 10, 4), "I don't ");
        // Whatever the app is like, a word is as it was typed or as it's fixed.
        for (gap, lag) in [(10, 1), (20, 1), (10, 4), (20, 5), (20, 9), (30, 20), (8, 2), (4, 2), (10, 25), (10, 60)] {
            let text = late("so i dont know teh way and i think so", gap, lag);
            let words: Vec<&str> = text.split(' ').collect();
            let fine = ["so", "i|I", "dont|don't", "know", "teh|the", "way", "and", "i|I", "think", "so"];
            assert!(words.len() == fine.len() && words.iter().zip(fine).all(|(w, f)| f.split('|').any(|f| f == *w)), "{gap} {lag}: {text}");
        }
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
