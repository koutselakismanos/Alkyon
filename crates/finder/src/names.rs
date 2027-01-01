//! Every file and folder name under home, held in memory and matched as it's typed.
use crate::{Options, fold, fold_char, near, slips, words};
use rustix::fs::statfs;
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The most entries that are listed.
const CAP: usize = 1_000_000;
const MONTH: u32 = 30 * 24 * 3600;

pub struct NameHit {
    pub path: PathBuf,
    pub dir: bool,
    pub score: i32,
}

/// A name or a folder path made ready for matching: folded words with one space between them.
/// `soft` marks where camelCase or digits start a word without a space (first 64 bytes only),
/// `mask` which chars occur, so most names are ruled out without being read.
#[derive(Clone, Copy)]
struct Key<'a> {
    text: &'a str,
    soft: u64,
    mask: u64,
}

fn bit(c: char) -> u64 {
    let n = match c {
        'a'..='z' => c as u32 - 'a' as u32,
        '0'..='9' => 26 + (c as u32 - '0' as u32),
        'α'..='ω' => 36 + (c as u32 - 'α' as u32),
        ' ' => return 0,
        _ => c as u32,
    };
    1 << (n % 64)
}

fn mask(s: &str) -> u64 {
    s.chars().fold(0, |m, c| m | bit(c))
}

/// Appends the key of `name` to `out` and returns its soft word starts.
fn key(name: &str, out: &mut String) -> u64 {
    let (from, mut soft, mut prev) = (out.len(), 0u64, ' ');
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(f) = fold_char(c) else { continue };
        if !f.is_alphanumeric() {
            if out.len() > from && !out.ends_with(' ') {
                out.push(' ');
            }
            prev = ' ';
            continue;
        }
        let joint = prev != ' '
            && (prev.is_numeric() != c.is_numeric()
                || prev.is_lowercase() && c.is_uppercase()
                || prev.is_uppercase() && c.is_uppercase() && chars.peek().is_some_and(|n| n.is_lowercase()));
        if joint && out.len() - from < 64 {
            soft |= 1 << (out.len() - from);
        }
        out.push(f);
        prev = c;
    }
    if out.len() > from && out.ends_with(' ') {
        out.pop();
    }
    soft
}

impl Key<'_> {
    fn starts(&self, at: usize) -> bool {
        at == 0 || self.text.as_bytes()[at - 1] == b' ' || at < 64 && self.soft >> at & 1 == 1
    }

    fn ends(&self, at: usize) -> bool {
        at == self.text.len() || self.text.as_bytes()[at] == b' ' || at < 64 && self.soft >> at & 1 == 1
    }

    /// The best way `w` is written in here. Two letters or less only count at a word's start.
    fn strict(&self, w: &Word) -> Option<Level> {
        if w.mask & !self.mask != 0 {
            return None;
        }
        let (mut best, mut from) = (None, 0);
        while let Some(found) = self.text[from..].find(w.text) {
            let at = from + found;
            let level = match (self.starts(at), self.ends(at + w.text.len())) {
                (true, true) => return Some(Level::Whole),
                (true, false) => Some(Level::Prefix),
                _ => (w.chars.len() > 2).then_some(Level::Inside),
            };
            best = best.max(level);
            from = at + self.text[at..].chars().next().map_or(1, char::len_utf8);
        }
        best
    }

    /// The closest word that `w` may be a slip for.
    fn typo(&self, w: &Word) -> Option<Typo> {
        if w.slips == 0 || (w.mask & !self.mask).count_ones() as usize > w.slips {
            return None;
        }
        let mut best: Option<Typo> = None;
        for (at, first) in self.text.char_indices() {
            if first == ' ' || !self.starts(at) {
                continue;
            }
            let rest = &self.text[at..];
            let rest = &rest[..rest.find(' ').unwrap_or(rest.len())];
            let Some((distance, taken)) = near(&w.chars, rest.chars(), w.slips) else { continue };
            let end = at + rest.char_indices().nth(taken).map_or(rest.len(), |(i, _)| i);
            let found = Typo { distance, part: !self.ends(end), first: first != w.chars[0] };
            if best.is_none_or(|b| found.cost() < b.cost()) {
                best = Some(found);
            }
        }
        best
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Inside,
    Prefix,
    Whole,
}

#[derive(Clone, Copy)]
struct Typo {
    distance: usize,
    /// Only the start of the word was matched.
    part: bool,
    /// The first letter is another one.
    first: bool,
}

impl Typo {
    fn cost(self) -> i32 {
        self.distance as i32 * 15 + self.part as i32 * 5 + self.first as i32 * 15
    }
}

struct Word<'a> {
    text: &'a str,
    chars: Vec<char>,
    mask: u64,
    slips: usize,
}

struct Folder {
    path: PathBuf,
    key: Box<str>,
    mask: u64,
}

/// 100k of these and their names take a few MB.
struct Entry {
    soft: u64,
    mask: u64,
    folder: u32,
    name: u32,
    key: u32,
    mtime: u32,
    name_len: u16,
    key_len: u16,
    dir: bool,
}

pub struct Names {
    home: PathBuf,
    folders: Vec<Folder>,
    entries: Vec<Entry>,
    names: Vec<u8>,
    keys: String,
}

impl Names {
    fn empty(home: &Path) -> Names {
        Names { home: home.into(), folders: Vec::new(), entries: Vec::new(), names: Vec::new(), keys: String::new() }
    }

    pub fn walk(o: &Options) -> Names {
        let mut list = Names::empty(&o.home);
        walk_tree(o, CAP, |dir, name, meta| list.push(dir, name, meta.is_dir(), meta.mtime().clamp(0, u32::MAX as i64) as u32));
        list.folders.shrink_to_fit();
        list.entries.shrink_to_fit();
        list.names.shrink_to_fit();
        list.keys.shrink_to_fit();
        list
    }

    /// Adds one name. The names of one folder come one after the other.
    fn push(&mut self, dir: &Path, name: &OsStr, is_dir: bool, mtime: u32) {
        if self.folders.last().is_none_or(|f| f.path != dir) {
            let mut k = String::new();
            key(&dir.strip_prefix(&self.home).unwrap_or(dir).to_string_lossy(), &mut k);
            self.folders.push(Folder { path: dir.into(), mask: mask(&k), key: k.into() });
        }
        let (at, from) = (self.names.len(), self.keys.len());
        self.names.extend_from_slice(name.as_bytes());
        let soft = key(&name.to_string_lossy(), &mut self.keys);
        self.entries.push(Entry {
            soft,
            mask: mask(&self.keys[from..]),
            folder: self.folders.len() as u32 - 1,
            name: at as u32,
            key: from as u32,
            mtime,
            name_len: name.len() as u16,
            key_len: (self.keys.len() - from) as u16,
            dir: is_dir,
        });
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn name(&self, e: &Entry) -> &[u8] {
        &self.names[e.name as usize..e.name as usize + e.name_len as usize]
    }

    fn key_of(&self, e: &Entry) -> Key<'_> {
        Key { text: &self.keys[e.key as usize..e.key as usize + e.key_len as usize], soft: e.soft, mask: e.mask }
    }

    pub fn find(&self, query: &str, limit: usize, stop: &AtomicBool) -> Vec<NameHit> {
        let folded = fold(query);
        let typed = words(&folded);
        if typed.is_empty() || typed.iter().map(|w| w.chars().count()).sum::<usize>() < 2 {
            return Vec::new();
        }
        let joined = typed.join(" ");
        let words: Vec<Word> = typed.iter().map(|w| Word { text: w, chars: w.chars().collect(), mask: mask(w), slips: slips(w) }).collect();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32);
        let mut hits = Vec::new();
        for (i, e) in self.entries.iter().enumerate() {
            if i % 1024 == 0 && stop.load(Ordering::Relaxed) {
                break;
            }
            if let Some(score) = self.score(e, &words, &joined, now, false) {
                hits.push((score, e.mtime, i));
            }
        }
        // Typos are only guessed at when what was typed finds next to nothing. Their scores are
        // all under the strict ones.
        if hits.len() < 4 && words.iter().any(|w| w.slips > 0) {
            for (i, e) in self.entries.iter().enumerate() {
                if i % 1024 == 0 && stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(score) = self.score(e, &words, &joined, now, true) {
                    hits.push((score, e.mtime, i));
                }
            }
        }
        let best = |a: &(i32, u32, usize), b: &(i32, u32, usize)| (b.0, b.1, a.2).cmp(&(a.0, a.1, b.2));
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit, best);
            hits.truncate(limit);
        }
        hits.sort_unstable_by(best);
        hits.into_iter()
            .map(|(score, _, i)| {
                let e = &self.entries[i];
                NameHit { path: self.folders[e.folder as usize].path.join(OsString::from_vec(self.name(e).to_vec())), dir: e.dir, score }
            })
            .collect()
    }

    /// `e`'s score, if every word is found. With `typos` it's only for those that need one.
    fn score(&self, e: &Entry, words: &[Word], joined: &str, now: u32, typos: bool) -> Option<i32> {
        let name = self.key_of(e);
        let folder = &self.folders[e.folder as usize];
        // A folder path has no camelCase marks, which only matter for ranking names.
        let around = Key { text: &folder.key, soft: 0, mask: folder.mask };
        let (mut worst, mut in_name, mut elsewhere, mut slipped, mut cost) = (Level::Whole, false, false, false, 0);
        for w in words {
            if let Some(level) = name.strict(w) {
                (worst, in_name) = (worst.min(level), true);
            } else if around.strict(w).is_some() {
                elsewhere = true;
            } else if !typos {
                return None;
            } else if let Some(t) = name.typo(w) {
                (slipped, in_name, cost) = (true, true, cost + t.cost());
            } else {
                let t = around.typo(w)?;
                (slipped, elsewhere, cost) = (true, true, cost + t.cost() + 10);
            }
        }
        if !in_name || typos != slipped {
            return None;
        }
        let stem = name.text.rsplit_once(' ').filter(|_| !e.dir && self.name(e).contains(&b'.')).map(|s| s.0);
        if !slipped && !elsewhere && (name.text == joined || stem == Some(joined)) {
            return Some(860);
        }
        // Where in its band: shorter names first, then fresher ones, then files.
        let short = 60 - (e.name_len as i32).min(60);
        let fresh = (MONTH.saturating_sub(now.saturating_sub(e.mtime)) / (MONTH / 25)) as i32;
        let points = short + fresh + if e.dir { 0 } else { 9 };
        Some(if slipped {
            300 + points * 6 / 10 + (40 - cost).max(0)
        } else if elsewhere || worst == Level::Inside {
            450 + points * 7 / 10 + if elsewhere { 0 } else { 35 }
        } else if worst == Level::Prefix {
            560 + points * 14 / 10
        } else {
            700 + points
        })
    }
}

/// The same matching for one name at a time, without its folders: for Files, which reads the
/// folder it searches itself.
pub struct Query {
    folded: String,
}

impl Query {
    pub fn new(typed: &str) -> Query {
        Query { folded: fold(typed) }
    }

    /// Whether every word is in `name`, in any order and a few slips aside.
    pub fn matches(&self, name: &str) -> bool {
        let mut text = String::new();
        let soft = key(name, &mut text);
        let name = Key { text: &text, soft, mask: mask(&text) };
        let typed = words(&self.folded);
        !typed.is_empty() && typed.iter().all(|w| {
            let w = Word { text: w, chars: w.chars().collect(), mask: mask(w), slips: slips(w) };
            name.strict(&w).is_some() || name.typo(&w).is_some()
        })
    }
}

/// A mount that is slow or can hang: network shares and FUSE.
fn remote(path: &Path) -> bool {
    // NFS, SMB, CIFS, SMB2 and FUSE magic numbers.
    statfs(path).is_ok_and(|s| matches!(s.f_type as u64 & 0xffff_ffff, 0x6969 | 0x517b | 0xff53_4d42 | 0xfe53_4d42 | 0x6573_5546))
}

/// Calls `visit` for every file and folder under home that a person would look for, one folder
/// at a time. Links aren't listed or followed.
pub(crate) fn walk_tree(o: &Options, cap: usize, mut visit: impl FnMut(&Path, &OsStr, &Metadata)) {
    let Ok(root) = std::fs::metadata(&o.home) else { return };
    let go = o.home.join("go/pkg");
    let (mut todo, mut count) = (vec![(o.home.clone(), root.dev())], 0);
    while let Some((dir, dev)) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        let list: Vec<_> = list.flatten().collect();
        let has = |names: &[&str]| list.iter().any(|e| names.iter().any(|n| e.file_name() == *n));
        // Build output, told apart from a folder that just has the name by what lies next to it.
        let target = has(&["Cargo.toml", "pom.xml"]);
        let build = has(&["CMakeLists.txt", "build.gradle", "build.gradle.kts", "meson.build"]);
        for entry in &list {
            let name = entry.file_name();
            let bytes = name.as_bytes();
            if bytes.starts_with(b".") || bytes.ends_with(b"~") {
                continue;
            }
            // `metadata` of a directory entry doesn't follow links.
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_symlink() {
                continue;
            }
            let path = entry.path();
            if o.skip.contains(&path) {
                continue;
            }
            if meta.is_dir() {
                let made = name == "node_modules" || name == "__pycache__" || target && name == "target" || build && name == "build" || path == go;
                if made || ["CACHEDIR.TAG", "pyvenv.cfg"].iter().any(|m| path.join(m).exists()) || meta.dev() != dev && remote(&path) {
                    continue;
                }
            }
            if count == cap {
                return;
            }
            count += 1;
            visit(&dir, &name, &meta);
            if meta.is_dir() {
                todo.push((path, meta.dev()));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn one_name_is_matched_like_the_list() {
        let q = |typed: &str, name: &str| Query::new(typed).matches(name);
        assert!(q("invoise ocotber", "Invoice October 2026.pdf"));
        assert!(q("συμβολαιο", "Συμβόλαιο σπίτι.pdf"));
        assert!(!q("2025", "Invoice October 2026.pdf"));
        assert!(!q("  ", "Invoice.pdf"));
    }
    use std::fs;

    pub(crate) fn list(files: &[&str]) -> Names {
        let mut n = Names::empty(Path::new("/h"));
        let mut files = files.to_vec();
        files.sort_by_key(|f| Path::new(f).parent().map(Path::to_path_buf));
        for f in files {
            let path = Path::new("/h").join(f);
            n.push(path.parent().unwrap(), path.file_name().unwrap(), false, 0);
        }
        n
    }

    fn find(n: &Names, q: &str) -> Vec<(String, i32)> {
        n.find(q, 20, &AtomicBool::new(false)).into_iter().map(|h| (h.path.strip_prefix("/h").unwrap().display().to_string(), h.score)).collect()
    }

    fn first(n: &Names, q: &str) -> String {
        find(n, q).first().map(|h| h.0.clone()).unwrap_or_default()
    }

    #[test]
    fn matching_rules() {
        let n = list(&["Invoice October 2026.pdf", "Συμβόλαιο σπίτι.pdf", "Documents/taxes/return.pdf", "PowerPoint.pptx", "IMG2026.jpg", "report 2025.txt"]);
        for q in ["invoise ocotber", "october invoice", "invo octo", "nvoic"] {
            assert_eq!(first(&n, q), "Invoice October 2026.pdf", "{q}");
        }
        assert_eq!(first(&n, "συμβολαιο σπιτι"), "Συμβόλαιο σπίτι.pdf");
        assert_eq!(first(&n, "ΣΥΜΒΟΛΑΙΟ"), "Συμβόλαιο σπίτι.pdf");
        assert_eq!(first(&n, "taxes return"), "Documents/taxes/return.pdf");
        assert!(find(&n, "taxes").is_empty(), "a folder word alone finds nothing");
        assert_eq!(first(&n, "point"), "PowerPoint.pptx");
        assert_eq!(first(&n, "powerpoint"), "PowerPoint.pptx");
        assert_eq!(first(&n, "img 2026"), "IMG2026.jpg");
        assert!(find(&n, "2027").is_empty(), "digits never typo-match");
        assert!(find(&n, "report 2026").is_empty());
        assert!(find(&n, "i").is_empty());
        assert!(find(&n, "oi").is_empty(), "two letters only at a word's start");
        assert_eq!(first(&n, "xnvoice"), "Invoice October 2026.pdf", "the first letter may differ");
    }

    #[test]
    fn score_bands() {
        let n = list(&["budget.ods", "budget plan.ods", "budgeting.ods", "oldbudget.ods", "work/budget/plan.txt", "bugdet.txt"]);
        let score = |q: &str, name: &str| find(&n, q).into_iter().find(|h| h.0 == name).map(|h| h.1);
        assert_eq!(score("budget", "budget.ods"), Some(860));
        assert_eq!(score("budget.ods", "budget.ods"), Some(860));
        assert!((700..800).contains(&score("budget", "budget plan.ods").unwrap()));
        assert!((560..700).contains(&score("budget", "budgeting.ods").unwrap()));
        assert!((450..560).contains(&score("budget", "oldbudget.ods").unwrap()));
        assert!((450..560).contains(&score("budget plan", "work/budget/plan.txt").unwrap()));
        // Enough strict hits: no guessing.
        assert_eq!(score("budget", "bugdet.txt"), None);
        // Few strict hits: the typo ones come after them.
        let hits = find(&n, "bugdet");
        assert_eq!(hits[0].0, "bugdet.txt");
        assert!(hits.len() > 1 && hits[1..].iter().all(|h| (300..=400).contains(&h.1)), "{hits:?}");
        assert!(n.find("budget", 2, &AtomicBool::new(false)).len() == 2);
        assert!(n.find("budget", 9, &AtomicBool::new(true)).is_empty());
    }

    #[test]
    fn walk_skips() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        for f in [
            "keep.txt", ".hidden", "old~", "node_modules/a", "__pycache__/a", "skipped/a", "cache/CACHEDIR.TAG", "env/pyvenv.cfg", "rs/Cargo.toml", "rs/target/a",
            "c/meson.build", "c/build/a", "plain/target/a", "plain/build/a", "go/pkg/a", "go/src/a", ".config/a",
        ] {
            fs::create_dir_all(h.join(f).parent().unwrap()).unwrap();
            fs::write(h.join(f), "x").unwrap();
        }
        std::os::unix::fs::symlink(h.join("plain"), h.join("link")).unwrap();
        let o = Options { home: h.into(), skip: vec![h.join("skipped")], inside: true };
        let mut seen = Vec::new();
        walk_tree(&o, CAP, |dir, name, _| seen.push(dir.join(name).strip_prefix(h).unwrap().display().to_string()));
        seen.sort();
        assert_eq!(seen, ["c", "c/meson.build", "go", "go/src", "go/src/a", "keep.txt", "plain", "plain/build", "plain/build/a", "plain/target", "plain/target/a", "rs", "rs/Cargo.toml"]);
        let names = Names::walk(&o);
        assert_eq!(names.len(), seen.len());
        assert_eq!(names.find("keep", 5, &AtomicBool::new(false))[0].path, h.join("keep.txt"));
        let mut capped = 0;
        walk_tree(&o, 3, |_, _, _| capped += 1);
        assert_eq!(capped, 3);
    }

    #[test]
    #[ignore = "timing: run in release with --nocapture"]
    fn timing_names() {
        const WORDS: [&str; 24] = ["invoice", "october", "report", "photo", "holiday", "budget", "meeting", "notes", "project", "draft", "final", "contract", "house", "travel", "music", "video", "backup", "summary", "plan", "design", "Συμβόλαιο", "σπίτι", "letter", "scan"];
        let mut n = Names::empty(Path::new("/h"));
        for i in 0..100_000usize {
            let w = |k: usize| WORDS[(i / k + i * k) % WORDS.len()];
            let dir = PathBuf::from(format!("/h/Documents/{}/{}", WORDS[i / 20000], i / 50));
            n.push(&dir, OsStr::new(&format!("{} {} {}-{}.pdf", w(1), w(7), w(31), i % 997)), false, 0);
        }
        let heap = n.entries.capacity() * std::mem::size_of::<Entry>() + n.names.capacity() + n.keys.capacity() + n.folders.iter().map(|f| f.key.len() + f.path.as_os_str().len() + std::mem::size_of::<Folder>()).sum::<usize>();
        println!("{} names, about {:.1} MB", n.len(), heap as f64 / 1e6);
        for q in ["in", "invoice", "invoice october", "oct bud", "συμβολαιο σπιτι", "documents report", "zzzz", "invoise ocotber", "contarct", "presentation"] {
            let t = std::time::Instant::now();
            let hits = n.find(q, 20, &AtomicBool::new(false));
            println!("{q:18} {:?} {} hits, best {}", t.elapsed(), hits.len(), hits.first().map_or(0, |h| h.score));
        }
    }
}
