//! Finds a person's files by name (`names`) and by the words inside them (`index`).
pub mod extract;
pub mod index;
pub mod names;

pub use extract::Extracted;
pub use index::{Error, Status, TextHit, search, status, update};
pub use names::{NameHit, Names, Query};

use std::path::PathBuf;

pub struct Options {
    /// The folder that is searched.
    pub home: PathBuf,
    /// Folders and files left out, as full paths.
    pub skip: Vec<PathBuf>,
    /// Whether words inside files are indexed too.
    pub inside: bool,
}

/// `$XDG_CACHE_HOME/alkyon/search`, or `~/.cache/alkyon/search`.
pub fn cache_dir() -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    cache.unwrap_or_else(|| std::env::home_dir().unwrap_or_else(|| "/tmp".into()).join(".cache")).join("alkyon/search")
}

/// Lowercase without accents, so that what's typed plainly finds what's written properly.
pub fn fold(s: &str) -> String {
    s.chars().filter_map(fold_char).collect()
}

/// `fold`, plus the byte offset in `s` of every folded char.
pub fn fold_map(s: &str) -> (String, Vec<usize>) {
    let (mut out, mut at) = (String::with_capacity(s.len()), Vec::with_capacity(s.len()));
    for (i, c) in s.char_indices() {
        if let Some(f) = fold_char(c) {
            out.push(f);
            at.push(i);
        }
    }
    (out, at)
}

/// One char in, one out, or none for an accent written on its own.
pub(crate) fn fold_char(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    if ('\u{300}'..='\u{36f}').contains(&c) {
        return None;
    }
    // Only İ lowercases to more than one char, and the rest of it is a combining dot.
    let c = c.to_lowercase().next().unwrap_or(c);
    Some(match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ạ'..='ặ' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ẹ'..='ệ' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | 'ỉ' | 'ị' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | 'ọ'..='ợ' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ŧ' | 'ț' => 't',
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | 'ụ'..='ự' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' | 'ỳ'..='ỹ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        '\u{3ac}' | '\u{1f00}'..='\u{1f07}' | '\u{1f70}' | '\u{1f71}' | '\u{1f80}'..='\u{1f87}' | '\u{1fb0}'..='\u{1fb7}' => 'α',
        '\u{3ad}' | '\u{1f10}'..='\u{1f15}' | '\u{1f72}' | '\u{1f73}' => 'ε',
        '\u{3ae}' | '\u{1f20}'..='\u{1f27}' | '\u{1f74}' | '\u{1f75}' | '\u{1f90}'..='\u{1f97}' | '\u{1fc2}'..='\u{1fc7}' => 'η',
        '\u{3af}' | '\u{3ca}' | '\u{390}' | '\u{1f30}'..='\u{1f37}' | '\u{1f76}' | '\u{1f77}' | '\u{1fd0}'..='\u{1fd7}' => 'ι',
        '\u{3cc}' | '\u{1f40}'..='\u{1f45}' | '\u{1f78}' | '\u{1f79}' => 'ο',
        '\u{3cd}' | '\u{3cb}' | '\u{3b0}' | '\u{1f50}'..='\u{1f57}' | '\u{1f7a}' | '\u{1f7b}' | '\u{1fe0}'..='\u{1fe3}' | '\u{1fe6}' | '\u{1fe7}' => 'υ',
        '\u{3ce}' | '\u{1f60}'..='\u{1f67}' | '\u{1f7c}' | '\u{1f7d}' | '\u{1fa0}'..='\u{1fa7}' | '\u{1ff2}'..='\u{1ff7}' => 'ω',
        '\u{1fe4}' | '\u{1fe5}' => 'ρ',
        'ς' => 'σ',
        _ => c,
    })
}

/// The words of a folded query: split at anything that isn't a letter or a number.
pub(crate) fn words(folded: &str) -> Vec<&str> {
    folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect()
}

/// How many slips a word of `len` chars may have and still be meant.
pub(crate) fn slips(word: &str) -> usize {
    match word.chars().count() {
        _ if word.chars().any(char::is_numeric) => 0,
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// The longest word that typos are looked for in.
const LONG: usize = 40;

/// Damerau (optimal string alignment) distance of the typed `q` from `word` or from a start of
/// it, if within `k`: the distance, and how many chars of `word` that took (the most on a tie).
pub(crate) fn near(q: &[char], word: impl Iterator<Item = char>, k: usize) -> Option<(usize, usize)> {
    let m = q.len();
    if m == 0 || m > LONG {
        return None;
    }
    // Rows go over the word, columns over what was typed.
    let (mut before, mut last, mut row) = ([0usize; LONG + 1], [0usize; LONG + 1], [0usize; LONG + 1]);
    for (j, v) in last.iter_mut().enumerate() {
        *v = j;
    }
    let (mut best, mut prev) = (None::<(usize, usize)>, '\0');
    for (i, c) in word.take(m + k).enumerate() {
        row[0] = i + 1;
        let mut low = row[0];
        for j in 1..=m {
            let mut d = (last[j - 1] + (q[j - 1] != c) as usize).min(last[j] + 1).min(row[j - 1] + 1);
            if i > 0 && j > 1 && q[j - 1] == prev && q[j - 2] == c {
                d = d.min(before[j - 2] + 1);
            }
            row[j] = d;
            low = low.min(d);
        }
        if row[m] <= k && best.is_none_or(|(d, _)| row[m] <= d) {
            best = Some((row[m], i + 1));
        }
        // A swap can still reach back one row, never further below what this one holds.
        if low > k {
            break;
        }
        (before, last, prev) = (last, row, c);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_strips_case_and_accents() {
        assert_eq!(fold("Crème BRÛLÉE Ağaç IŞIK ışık İzmir"), "creme brulee agac isik isik izmir");
        assert_eq!(fold("Συμβόλαιο ΣΠΊΤΙΟΥ ς ϊ ϋ ΐ ΰ Ώ ἄ"), "συμβολαιο σπιτιου σ ι υ ι υ ω α");
        assert_eq!(fold("e\u{301}t\u{e9}"), "ete");
        let (folded, at) = fold_map("Ne\u{301}ά!");
        assert_eq!((folded.as_str(), at), ("neα!", vec![0, 1, 4, 6]));
    }

    #[test]
    fn typo_distance_counts_swaps_once() {
        let d = |a: &str, b: &str, k| near(&a.chars().collect::<Vec<_>>(), b.chars(), k);
        assert_eq!(d("ocotber", "october", 1), Some((1, 7)));
        assert_eq!(d("invoise", "invoice", 1), Some((1, 7)));
        assert_eq!(d("invi", "invoice", 1), Some((1, 5)));
        assert_eq!(d("abcd", "wxyz", 1), None);
        assert_eq!((slips("the"), slips("word"), slips("absolute"), slips("ab12")), (0, 1, 2, 0));
    }
}
