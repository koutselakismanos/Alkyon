//! Which words are right, and what a wrong one was meant to be. A word is only changed when the
//! dictionary doesn't know it and one other word stands out, so names, slang and other languages
//! stay as they were typed.

use gtk::glib;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tongue {
    English,
    Greek,
}

/// The language `word` is written in; None for a mix, or for letters of neither.
pub fn tongue(word: &str) -> Option<Tongue> {
    let mut found = None;
    for c in word.chars().filter(|c| !quote(*c)) {
        let now = match c {
            'a'..='z' | 'A'..='Z' => Tongue::English,
            'Ά'..='ώ' => Tongue::Greek,
            _ => return None,
        };
        if found.is_some_and(|f| f != now) {
            return None;
        }
        found = Some(now);
    }
    found
}

pub fn quote(c: char) -> bool {
    c == '\'' || c == '’'
}

/// `text` without accents, in small letters and with no special last σ, which is how words are
/// looked up where the accent may be what is missing.
pub fn plain(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|c| match c {
        'ά' => 'α', 'έ' => 'ε', 'ή' => 'η', 'ί' | 'ϊ' | 'ΐ' => 'ι', 'ό' => 'ο', 'ύ' | 'ϋ' | 'ΰ' => 'υ', 'ώ' => 'ω', 'ς' => 'σ',
        c => c,
    }).collect()
}

fn accented(c: char) -> bool {
    "άέήίόύώΐΰΆΈΉΊΌΎΏ".contains(c)
}

/// Mistakes that are another word's letters in a way no rule below would dare, and the ones too
/// short for it.
const ENGLISH: &[(&str, &str)] = &[
    ("i", "I"), ("im", "I'm"), ("ive", "I've"), ("i'm", "I'm"), ("i've", "I've"), ("i'll", "I'll"), ("i'd", "I'd"),
    ("dont", "don't"), ("cant", "can't"), ("wont", "won't"), ("didnt", "didn't"), ("doesnt", "doesn't"), ("isnt", "isn't"),
    ("wasnt", "wasn't"), ("werent", "weren't"), ("arent", "aren't"), ("havent", "haven't"), ("hasnt", "hasn't"), ("hadnt", "hadn't"),
    ("couldnt", "couldn't"), ("wouldnt", "wouldn't"), ("shouldnt", "shouldn't"), ("youre", "you're"), ("youve", "you've"), ("youll", "you'll"),
    ("theyre", "they're"), ("theyve", "they've"), ("theyll", "they'll"), ("weve", "we've"), ("thats", "that's"), ("whats", "what's"),
    ("theres", "there's"), ("hes", "he's"), ("shes", "she's"), ("teh", "the"), ("hte", "the"), ("adn", "and"), ("nad", "and"), ("taht", "that"),
    ("yuo", "you"), ("yoru", "your"), ("waht", "what"), ("wiht", "with"), ("jsut", "just"), ("liek", "like"), ("hwo", "how"), ("alot", "a lot"),
    ("recieve", "receive"), ("recieved", "received"), ("seperate", "separate"), ("definately", "definitely"), ("definetly", "definitely"),
    ("occured", "occurred"), ("untill", "until"), ("wich", "which"), ("becuase", "because"), ("becasue", "because"), ("tommorow", "tomorrow"),
    ("tommorrow", "tomorrow"), ("tomorow", "tomorrow"), ("neccessary", "necessary"), ("accomodate", "accommodate"), ("beleive", "believe"),
    ("freind", "friend"), ("wierd", "weird"), ("goverment", "government"), ("enviroment", "environment"), ("adress", "address"),
    ("succesful", "successful"), ("succesfully", "successfully"), ("calender", "calendar"), ("existance", "existence"), ("grammer", "grammar"),
    ("independant", "independent"), ("occurence", "occurrence"), ("publically", "publicly"), ("realy", "really"), ("truely", "truly"),
    ("wether", "whether"), ("writting", "writing"), ("responsability", "responsibility"), ("maintainance", "maintenance"), ("persistant", "persistent"),
];

/// After these a full stop doesn't end the sentence.
const SHORT: &[&str] = &["etc", "vs", "mr", "mrs", "ms", "dr", "prof", "st", "no", "approx", "inc", "ltd", "jr", "sr", "κ", "κα", "κτλ", "κλπ", "δηλ", "πχ", "βλ", "αρ", "τηλ", "σελ"];

const KEYS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
const GREEK_KEYS: [&str; 3] = [";ςερτυθιοπ", "ασδφγηξκλ", "ζχψωβνμ"];

fn beside(a: char, b: char, keys: &[&str; 3]) -> bool {
    let at = |c: char| keys.iter().enumerate().find_map(|(y, row)| row.chars().position(|k| k == c).map(|x| (x as i32, y as i32)));
    matches!((at(a), at(b)), (Some(a), Some(b)) if (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1)
}

/// A hunspell dictionary.
enum Book {
    Rules(Box<spellbook::Dictionary>),
    /// Every form written out, as the Greek one has its 830,000; their hashes, sorted, take a
    /// tenth of the memory.
    List(Vec<u64>),
}

fn hash(word: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    word.hash(&mut h);
    h.finish()
}

impl Book {
    fn check(&self, word: &str) -> bool {
        match self {
            Book::Rules(d) => d.check(word),
            Book::List(all) => {
                let has = |w: &str| all.binary_search(&hash(w)).is_ok();
                has(word) || word.chars().next().is_some_and(char::is_uppercase) && has(&word.to_lowercase())
            }
        }
    }
}

struct Words {
    right: Option<Book>,
    /// The other way of spelling it, such as British beside American.
    also: Option<Book>,
    /// By their [`plain`] form: the ways it is written, and how often each is.
    often: HashMap<Box<str>, Vec<(Box<str>, f32)>>,
}

impl Words {
    fn load(name: &str, also: Option<&str>, list: &str) -> Words {
        let mut often: HashMap<Box<str>, Vec<(Box<str>, f32)>> = HashMap::new();
        for (word, n) in list.lines().filter_map(|l| l.split_once(' ')) {
            let n = n.parse::<f32>().unwrap_or(0.0) / 10.0;
            often.entry(plain(word).into()).or_default().push((word.into(), n));
        }
        Words { right: dictionary(name), also: also.and_then(dictionary), often }
    }

    fn right(&self, word: &str) -> bool {
        self.right.iter().chain(&self.also).any(|d| d.check(word))
    }

    /// Everyday Greek that the dictionary lacks, such as "πάμε", is known by how often it's seen.
    /// Without an accent it may just as often be the mistake.
    fn good(&self, word: &str, often: f32) -> bool {
        self.right(word) || often >= 8.0 && self.right.is_some() && word.chars().any(accented)
    }

    fn everyday(&self, word: &str) -> bool {
        self.often.get(plain(word).as_str()).is_some_and(|all| all.iter().any(|(w, n)| **w == *word && self.good(w, *n)))
    }

    /// The likeliest way to write `plain`, when it is clearly that one.
    fn written(&self, plain: &str) -> Option<(&str, f32)> {
        let all = self.often.get(plain)?;
        // A second accent comes from the word after it.
        let of = |good: &dyn Fn(&str, f32) -> bool| all.iter().filter(|(w, n)| good(w, *n) && w.chars().filter(|c| accented(*c)).count() < 2).map(|(w, n)| (&**w, *n)).collect::<Vec<(&str, f32)>>();
        let mut right = of(&|w, _| self.right(w));
        if right.is_empty() {
            right = of(&|w, n| self.good(w, n));
        }
        right.sort_by(|a, b| b.1.total_cmp(&a.1));
        match right.as_slice() {
            [one] => Some(*one),
            // e² is about seven times as often.
            [one, two, ..] if one.1 - two.1 >= 2.0 => Some(*one),
            _ => None,
        }
    }
}

fn dictionary(name: &str) -> Option<Book> {
    let (aff, dic) = dictionary_files(name)?;
    let aff = std::fs::read(aff).ok()?;
    // Older ones, Greek among them, are in their language's own encoding.
    let set = aff.split(|b| *b == b'\n').find_map(|l| std::str::from_utf8(l).ok()?.strip_prefix("SET ").map(|s| s.trim().to_string()));
    let set = set.filter(|s| !s.eq_ignore_ascii_case("UTF-8")).map(|s| s.replacen("ISO8859-", "ISO-8859-", 1));
    let text = |bytes: Vec<u8>| match &set {
        Some(set) => String::from_utf8(glib::convert(&bytes, "UTF-8", set).ok()?.0.to_vec()).ok(),
        None => String::from_utf8(bytes).ok(),
    };
    let (aff, dic) = (text(aff)?, text(std::fs::read(dic).ok()?)?);
    if !dic.contains('/') {
        let mut all: Vec<u64> = dic.lines().skip(1).map(|w| hash(w.trim())).collect();
        all.sort_unstable();
        return Some(Book::List(all));
    }
    spellbook::Dictionary::new(&aff, &dic)
        .map(|d| Book::Rules(d.into()))
        .map_err(|e| eprintln!("alkyon correct: {name}: {e}"))
        .ok()
}

fn dictionary_files(name: &str) -> Option<(PathBuf, PathBuf)> {
    let dirs = std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs()).chain([PathBuf::from("/usr/share")]);
    dirs.flat_map(|d| [d.join("hunspell"), d.join("myspell")])
        .map(|d| (d.join(format!("{name}.aff")), d.join(format!("{name}.dic"))))
        .find(|(aff, dic)| aff.is_file() && dic.is_file())
}

/// What languages can be checked with the dictionaries installed.
pub struct Speller {
    english: Words,
    greek: Words,
    /// Words the user wants left alone, in small letters.
    own: HashSet<String>,
}

impl Speller {
    pub fn load(own: impl Iterator<Item = String>) -> Speller {
        let greek = std::thread::spawn(|| Words::load("el_GR", None, include_str!("../../../../data/words/el.txt")));
        let english = Words::load("en_US", Some("en_GB"), include_str!("../../../../data/words/en.txt"));
        Speller { english, greek: greek.join().unwrap_or_else(|_| Words { right: None, also: None, often: HashMap::new() }), own: own.collect() }
    }

    fn of(&self, tongue: Tongue) -> &Words {
        match tongue {
            Tongue::English => &self.english,
            Tongue::Greek => &self.greek,
        }
    }

    /// Whether the user wants `word` left alone.
    pub fn left(&self, word: &str) -> bool {
        self.own.contains(&word.to_lowercase())
    }

    pub fn leave(&mut self, word: &str) {
        self.own.insert(word.to_lowercase());
    }

    /// The words to leave alone, in place of the ones so far.
    pub fn own(&mut self, words: impl Iterator<Item = String>) {
        self.own = words.collect();
    }

    /// Whether `word` is one, as it stands. Greek counts without its accents where `loose`.
    pub fn knows(&self, word: &str, loose: bool) -> bool {
        let Some(t) = tongue(word) else { return false };
        let straight = word.replace('’', "'");
        let words = self.of(t);
        words.right(&straight) || t == Tongue::Greek && words.everyday(&straight.to_lowercase()) || self.own.contains(&straight.to_lowercase())
            || t == Tongue::English && ENGLISH.iter().any(|(_, r)| *r == straight)
            || loose && t == Tongue::Greek && words.often.get(plain(&straight).as_str()).is_some_and(|all| all.iter().any(|(w, n)| words.good(w, *n)))
    }

    /// What `word` should have been, where that is clear. `before` is what stands before it.
    pub fn fix(&self, word: &str, before: &str, sentences: bool) -> Option<String> {
        let t = tongue(word)?;
        let low = word.to_lowercase();
        if self.own.contains(&low) {
            return None;
        }
        let fixed = self.spell(word, &low, t, before);
        let now = fixed.as_deref().unwrap_or(word);
        if sentences && now.chars().next().is_some_and(char::is_lowercase) && now.chars().skip(1).all(|c| !c.is_uppercase()) && ended(before) {
            return Some(capital(now));
        }
        fixed
    }

    fn spell(&self, word: &str, low: &str, t: Tongue, before: &str) -> Option<String> {
        let words = self.of(t);
        let first = word.chars().next().is_some_and(char::is_uppercase);
        let inner = word.chars().skip(1).filter(|c| c.is_uppercase()).count();
        let n = word.chars().count();
        if inner > 0 {
            // "THis" is a Shift held for too long; any other capital inside is meant.
            let two = first && inner == 1 && n >= 4 && word.chars().nth(1).is_some_and(char::is_uppercase);
            return (two && self.knows(low, false)).then(|| capital(low));
        }
        let dress = |w: &str| if first { capital(w) } else { w.to_string() };
        if t == Tongue::English {
            let straight = low.replace('’', "'");
            if let Some((_, right)) = ENGLISH.iter().find(|(wrong, _)| *wrong == straight) {
                let right = if word.contains('’') { right.replace('\'', "’") } else { right.to_string() };
                return Some(dress(&right)).filter(|r| r != word);
            }
        }
        if words.right.is_none() || word.chars().any(quote) || self.knows(word, false) || words.right(&capital(low)) || words.right(&low.to_uppercase()) {
            return None;
        }
        let plain_word = plain(low);
        if t == Tongue::Greek {
            let marks = low.chars().filter(|c| accented(*c)).count();
            if marks == 0 && let Some((right, _)) = words.written(&plain_word) {
                return Some(dress(right));
            }
            // Its letters are right and only the accent is unclear, or it has a second one from
            // the word after it, as in "πρόσεχέ με".
            if marks > 1 || self.knows(&plain_word, true) {
                return None;
            }
        }
        // A capital inside a sentence is a name.
        if n < 4 || first && !starts(before) || !self.at_home(before, t) {
            return None;
        }
        let found = self.near(words, &plain_word, t);
        let (best, score) = found.first()?.clone();
        let (least, lead) = if n == 4 { (9.0, 3.0) } else { (6.0, 1.6) };
        let clear = found.get(1).is_none_or(|second| score - second.1 >= lead);
        (score >= least && clear).then(|| dress(&best))
    }

    /// The words one slip away from `plain_word`, the likeliest first.
    fn near(&self, words: &Words, plain_word: &str, t: Tongue) -> Vec<(String, f32)> {
        let n = plain_word.chars().count();
        let keys = if t == Tongue::Greek { &GREEK_KEYS } else { &KEYS };
        // Seen here and there as it is, it's a name, slang or another language's word. Only a longer
        // one with letters swapped or left out is taken for a mistake then.
        let seen = words.often.contains_key(plain_word);
        if seen && n < 7 {
            return Vec::new();
        }
        let mut found: Vec<(String, f32)> = Vec::new();
        for (near, cost) in edits(plain_word, keys) {
            let short = near.chars().count() > n || near.chars().count() == n && anagram(&near, plain_word);
            if seen && !short || near.strip_suffix('g').is_some_and(|w| w == plain_word) {
                continue;
            }
            let Some((right, often)) = words.written(&near) else { continue };
            let score = often - cost;
            match found.iter_mut().find(|(w, _)| w == right) {
                Some(f) => f.1 = f.1.max(score),
                None => found.push((right.to_string(), score)),
            }
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        found
    }

    /// What `word` may have been meant to be, up to three, for the user to pick from. Nothing for a
    /// word that is right, a name or another language's.
    pub fn offers(&self, word: &str, before: &str) -> Vec<String> {
        let Some(t) = tongue(word) else { return Vec::new() };
        let (words, low) = (self.of(t), word.to_lowercase());
        let first = word.chars().next().is_some_and(char::is_uppercase);
        let inner = word.chars().skip(1).any(char::is_uppercase);
        if word.chars().count() < 2 || inner || words.right.is_none() || self.own.contains(&low) || self.knows(word, false) || self.knows(&capital(&low), false) || first && !starts(before) {
            return Vec::new();
        }
        let mut all: Vec<String> = self.spell(word, &low, t, before).into_iter().collect();
        let bare = plain(&low);
        let mut ways: Vec<&(Box<str>, f32)> = words.often.get(bare.as_str()).into_iter().flatten().filter(|(w, n)| words.good(w, *n)).collect();
        ways.sort_by(|a, b| b.1.total_cmp(&a.1));
        let ways: Vec<String> = ways.into_iter().map(|w| w.0.to_string()).collect();
        // Where the letters are right, other words aren't what was meant.
        let more = if !ways.is_empty() { ways } else if word.chars().count() > 2 && (all.len() == 1 || self.home(before, t)) { self.near(words, &bare, t).into_iter().filter(|w| w.1 >= 5.0).map(|w| w.0).collect() } else { Vec::new() };
        for w in more {
            let w = if first { capital(&w) } else { w };
            if !all.contains(&w) { all.push(w); }
        }
        all.truncate(3);
        all
    }

    /// As [`Self::at_home`], but the first words of a text get the benefit of the doubt.
    fn home(&self, before: &str, t: Tongue) -> bool {
        self.at_home(before, t) || !before.split(|c: char| !c.is_alphabetic() && !quote(c)).filter(|w| tongue(w) == Some(t)).any(|w| !self.knows(w, true) && !self.knows(&w.to_lowercase(), true))
    }

    /// Whether the words before are this language's, which Greek in Latin letters isn't, for one.
    fn at_home(&self, before: &str, t: Tongue) -> bool {
        let near: Vec<&str> = before.split(|c: char| !c.is_alphabetic() && !quote(c)).filter(|w| !w.is_empty() && tongue(w) == Some(t)).collect();
        let near = &near[near.len().saturating_sub(6)..];
        let strange = near.iter().filter(|w| !self.knows(w, true) && !self.knows(&w.to_lowercase(), true)).count();
        near.len() >= 2 && strange * 4 <= near.len()
    }
}

pub fn capital(word: &str) -> String {
    let mut c = word.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Whether a word after `before` starts the text or a sentence.
fn starts(before: &str) -> bool {
    before.trim().is_empty() || before.ends_with('\n') || ended(before)
}

/// Whether `before` ends with a finished sentence and a space.
fn ended(before: &str) -> bool {
    let text = before.trim_end();
    if text.len() == before.len() {
        return false;
    }
    if text.ends_with(['!', '?']) {
        return true;
    }
    let Some(rest) = text.strip_suffix('.') else { return false };
    let last = rest.rsplit(char::is_whitespace).next().unwrap_or("");
    // "...", "e.g.", "1." and "p." go on.
    last.chars().count() > 1 && !last.contains('.') && last.chars().all(|c| c.is_alphabetic() || quote(c)) && !SHORT.contains(&last.to_lowercase().as_str())
}

fn anagram(a: &str, b: &str) -> bool {
    let sorted = |w: &str| { let mut c: Vec<char> = w.chars().collect(); c.sort_unstable(); c };
    sorted(a) == sorted(b)
}

/// Everything one slip away from `word`, and how unlikely the slip is, as a logarithm.
fn edits(word: &str, keys: &[&str; 3]) -> Vec<(String, f32)> {
    let w: Vec<char> = word.chars().collect();
    let letters: Vec<char> = keys.iter().flat_map(|r| r.chars()).filter(|c| c.is_alphabetic() && *c != 'ς').collect();
    let mut all = Vec::new();
    let text = |c: &[char]| c.iter().collect::<String>();
    for i in 0..=w.len() {
        // The first letter is rarely the wrong one.
        let first = if i == 0 { 3.0 } else { 0.0 };
        if i + 1 < w.len() && w[i] != w[i + 1] {
            let mut s = w.clone();
            s.swap(i, i + 1);
            all.push((text(&s), first / 2.0));
        }
        if i < w.len() {
            let mut s = w.clone();
            let gone = s.remove(i);
            let twice = i > 0 && w[i - 1] == gone;
            let slip = i > 0 && beside(w[i - 1], gone, keys) || i + 1 < w.len() && beside(w[i + 1], gone, keys);
            all.push((text(&s), first + if twice { 0.5 } else if slip { 1.2 } else { 2.5 }));
        }
        for &c in &letters {
            if i < w.len() && c != w[i] {
                let mut s = w.clone();
                s[i] = c;
                all.push((text(&s), first + if beside(c, w[i], keys) { 1.5 } else { 3.0 }));
            }
            let mut s = w.clone();
            s.insert(i, c);
            let twice = i > 0 && w[i - 1] == c;
            all.push((text(&s), first + if twice { 0.5 } else { 1.2 }));
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_end_where_they_do() {
        for yes in ["Done. ", "Really? ", "Τέλος. ", "no way! "] {
            assert!(ended(yes), "{yes}");
        }
        for no in ["", "Done.", "see e.g. ", "etc. ", "1. ", "wait... ", "π.χ. ", "a word ", "p. "] {
            assert!(!ended(no), "{no}");
        }
    }

    #[test]
    fn a_word_has_one_language() {
        assert_eq!(tongue("don't"), Some(Tongue::English));
        assert_eq!(tongue("Καλημέρα"), Some(Tongue::Greek));
        for none in ["καλimera", "naïve", "", "x1"] {
            assert_eq!(tongue(none), None, "{none}");
        }
    }

    /// Needs the hunspell dictionaries; without them there is nothing to check.
    #[test]
    fn small_mistakes_are_fixed_and_the_rest_is_left() {
        let s = Speller::load(std::iter::empty());
        for (name, words) in [("en_US", &s.english), ("el_GR", &s.greek)] {
            assert_eq!(words.right.is_some(), dictionary_files(name).is_some(), "{name}");
        }
        assert_eq!(s.fix("i", "and then ", true).as_deref(), Some("I"));
        assert_eq!(s.fix("dont", "", true).as_deref(), Some("don't"));
        assert_eq!(s.fix("Dont", "", true).as_deref(), Some("Don't"));
        assert_eq!(s.fix("hello", "Done. ", true).as_deref(), Some("Hello"));
        assert_eq!(s.fix("hello", "Done. ", false), None);
        assert_eq!(s.fix("hello", "", true), None);
        if s.english.right.is_some() {
            let before = "this is what we ";
            for (wrong, right) in [("becuase", "because"), ("tomorroww", "tomorrow"), ("keybaord", "keyboard"), ("diferent", "different"), ("problme", "problem"), ("THis", "This"), ("poeple", "people"), ("somethign", "something"), ("windwo", "window")] {
                assert_eq!(s.fix(wrong, before, false).as_deref(), Some(right), "{wrong}");
            }
            for fine in ["because", "Manos", "Hyprland", "kubectl", "gonna", "lol", "haha", "Alkyon", "iPhone", "NASA", "color", "github", "repo", "app", "config", "btw", "Quickshell", "wifi", "emoji", "podcast", "omg", "yeah", "hmm", "nope", "siri", "goto", "todo", "fibre", "somethin", "matteo", "colour", "nicht", "theatre", "apologise", "async", "url"] {
                assert_eq!(s.fix(fine, before, false), None, "{fine}");
            }
            // Greek in Latin letters isn't bad English.
            for (word, before) in [("pame", "ela re file "), ("thelo", "kalimera den "), ("spiti", "pame sto ")] {
                assert_eq!(s.fix(word, before, false), None, "{word}");
            }
        }
        if s.greek.right.is_some() {
            let before = "αυτό είναι που ";
            for (wrong, right) in [("ειναι", "είναι"), ("οτι", "ότι"), ("καλημερα", "καλημέρα"), ("Καλημερα", "Καλημέρα"), ("σημερα", "σήμερα"), ("θελω", "θέλω"), ("καλημρέα", "καλημέρα"), ("αλλα", "αλλά"), ("παμε", "πάμε"), ("τηλεφωνο", "τηλέφωνο"), ("προσωπο", "πρόσωπο")] {
                assert_eq!(s.fix(wrong, before, false).as_deref(), Some(right), "{wrong}");
            }
            for fine in ["είναι", "που", "και", "πως", "Μάνος", "Αλκυόνα", "το", "ποτέ", "πότε", "ποτε", "πρόσεχέ", "διαφορα"] {
                assert_eq!(s.fix(fine, before, false), None, "{fine}");
            }
        }
    }

    #[test]
    fn words_to_pick_from_are_the_likely_ones() {
        let s = Speller::load(std::iter::once("teh".to_string()));
        if s.english.right.is_some() {
            assert_eq!(s.offers("windwo", "open the ").first().map(String::as_str), Some("window"));
            assert!(s.offers("tghe", "open ").contains(&"the".to_string()));
            for none in ["window", "teh", "Manos", "iPhone", "x"] {
                assert_eq!(s.offers(none, "open the "), Vec::<String>::new(), "{none}");
            }
            assert_eq!(s.offers("spiti", "thelo pame sto "), Vec::<String>::new());
        }
        if s.greek.right.is_some() {
            let both = s.offers("ποτε", "τα λέμε ");
            assert!(both.contains(&"πότε".to_string()) && both.contains(&"ποτέ".to_string()), "{both:?}");
        }
    }
}
