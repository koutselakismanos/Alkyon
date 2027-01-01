//! The words inside files, in an SQLite database that a background run of `update` keeps and
//! `search` reads. The database holds folded text, so accents and case don't matter.
use crate::names::walk_tree;
use crate::{Options, cache_dir, extract, fold, fold_char, fold_map, near, slips, words};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use rustix::fs::{FlockOperation, flock};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SCHEMA: i64 = 1;
/// The largest plain text file that's read.
const PLAIN_MAX: u64 = 2 << 20;
const PLAIN: &str = "txt md markdown org rst tex csv tsv log json yaml yml toml ini conf xml html htm css scss js mjs ts tsx jsx py rs c h cpp hpp cc cxx go java kt swift rb php pl sh bash zsh fish lua sql r m jl scala cs dart vue svelte nix cmake make gradle srt vtt bib";
const NAMED: [&str; 6] = ["README", "LICENSE", "Makefile", "Dockerfile", "TODO", "NOTES"];
// What `files.kind` says.
const READ: i64 = 0;
const EXTRACTED: i64 = 1;
const EMPTY: i64 = 2;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Db(rusqlite::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Db(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

impl Error {
    /// The database is damaged, so it's worth starting over.
    fn corrupt(&self) -> bool {
        matches!(self, Error::Db(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
    }
}

pub struct TextHit {
    pub path: PathBuf,
    pub snippet: String,
    /// Byte ranges in `snippet`.
    pub marks: Vec<(usize, usize)>,
}

#[derive(serde::Serialize, serde::Deserialize, Default, Debug)]
pub struct Status {
    /// "reading", "ready" or "off".
    pub state: String,
    pub done: u64,
    pub total: u64,
    /// Files searchable inside.
    pub files: u64,
    /// Size on disk.
    pub bytes: u64,
    pub at: i64,
    pub no_pdf: bool,
}

pub fn status() -> Option<Status> {
    status_in(&cache_dir())
}

fn status_in(dir: &Path) -> Option<Status> {
    let mut s: Status = serde_json::from_slice(&fs::read(dir.join("status.json")).ok()?).ok()?;
    // Left behind by a run that was killed. A shared lock, so two of these don't see each other.
    if s.state == "reading" && File::open(dir.join("lock")).is_ok_and(|f| flock(&f, FlockOperation::NonBlockingLockShared).is_ok()) {
        s.state = "ready".into();
    }
    Some(s)
}

fn write_status(dir: &Path, s: &mut Status) -> Result<(), Error> {
    s.at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    s.bytes = ["files.db", "files.db-wal"].iter().filter_map(|f| fs::metadata(dir.join(f)).ok()).map(|m| m.len()).sum();
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&serde_json::to_vec(s).map_err(std::io::Error::from)?)?;
    temp.persist(dir.join("status.json")).map_err(|e| e.error)?;
    Ok(())
}

fn delete_db(dir: &Path) -> Result<(), Error> {
    for f in ["files.db", "files.db-wal", "files.db-shm"] {
        match fs::remove_file(dir.join(f)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// The database, made new if there is none or it was made by another version.
fn open(dir: &Path) -> Result<Connection, Error> {
    let file = dir.join("files.db");
    // Made before SQLite opens it, so that it and its WAL are private from the start.
    OpenOptions::new().append(true).create(true).mode(0o600).open(&file)?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    let mut db = Connection::open(&file)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let tables: i64 = db.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
    if version != SCHEMA && (version != 0 || tables != 0) {
        drop(db);
        delete_db(dir)?;
        return open(dir);
    }
    db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    db.execute_batch("PRAGMA synchronous=NORMAL")?;
    if version == 0 {
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE files(id INTEGER PRIMARY KEY, path BLOB NOT NULL UNIQUE, mtime INTEGER NOT NULL, size INTEGER NOT NULL, kind INTEGER NOT NULL);
             CREATE VIRTUAL TABLE fts USING fts5(body, content='', contentless_delete=1, tokenize='unicode61', prefix='3');
             CREATE TABLE texts(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE VIRTUAL TABLE terms USING fts5vocab(fts, 'row');",
        )?;
        tx.pragma_update(None, "user_version", SCHEMA)?;
        tx.commit()?;
    }
    Ok(db)
}

/// The background process's whole job: brings the index up to date with what's under home.
pub fn update(o: &Options, rebuild: bool) -> Result<(), Error> {
    update_in(&cache_dir(), o, rebuild)
}

fn update_in(dir: &Path, o: &Options, rebuild: bool) -> Result<(), Error> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let lock = OpenOptions::new().append(true).create(true).mode(0o600).open(dir.join("lock"))?;
    // Tried more than once: `status` holds it for an instant to see whether a run is going.
    let mut tries = 0;
    while flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
        tries += 1;
        if tries == 5 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !o.inside {
        delete_db(dir)?;
        return write_status(dir, &mut Status { state: "off".into(), ..Default::default() });
    }
    // Without this an unmounted home would empty the index.
    fs::read_dir(&o.home)?;
    if rebuild {
        delete_db(dir)?;
    }
    match read_all(dir, o) {
        Err(e) if e.corrupt() => {
            delete_db(dir)?;
            read_all(dir, o)
        }
        done => done,
    }
}

struct Found {
    path: PathBuf,
    mtime: i64,
    size: u64,
}

fn plain(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    ext.is_some_and(|e| PLAIN.split(' ').any(|p| p == e)) || path.file_name().and_then(|n| n.to_str()).is_some_and(|n| NAMED.contains(&n))
}

/// What's kept of a file: its kind and text, or nothing when it should be tried again later.
fn read(f: &Found) -> Option<(i64, String)> {
    if extract::matches(&f.path) {
        return match extract::text(&f.path) {
            extract::Extracted::Text(t) => Some((EXTRACTED, t)),
            extract::Extracted::Nothing => Some((EMPTY, String::new())),
            extract::Extracted::Unavailable => None,
        };
    }
    Some(read_plain(&f.path).map_or((EMPTY, String::new()), |t| (READ, t)))
}

fn read_plain(path: &Path) -> Option<String> {
    let mut data = Vec::new();
    // It may have become a pipe since the walk: never wait on one.
    let file = OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32).open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.take(PLAIN_MAX + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > PLAIN_MAX || data.contains(&0) {
        return None;
    }
    String::from_utf8(data).ok()
}

fn forget(db: &Connection, id: i64) -> rusqlite::Result<()> {
    for sql in ["DELETE FROM fts WHERE rowid = ?1", "DELETE FROM texts WHERE id = ?1", "DELETE FROM files WHERE id = ?1"] {
        db.prepare(sql)?.execute([id])?;
    }
    Ok(())
}

/// A file read and waiting to be written: its row from before, and what it holds now.
type Read1 = (usize, Option<i64>, Option<(i64, String)>);

fn write(db: &mut Connection, todo: &[(Found, Option<i64>)], batch: &mut Vec<Read1>) -> Result<(), Error> {
    let tx = db.transaction()?;
    for (i, old, new) in batch.drain(..) {
        if let Some(id) = old {
            forget(&tx, id)?;
        }
        let Some((kind, text)) = new else { continue };
        let f = &todo[i].0;
        tx.prepare("INSERT INTO files(path, mtime, size, kind) VALUES (?1, ?2, ?3, ?4)")?.execute(params![f.path.as_os_str().as_bytes(), f.mtime, f.size as i64, kind])?;
        let id = tx.last_insert_rowid();
        if kind != EMPTY {
            tx.prepare("INSERT INTO fts(rowid, body) VALUES (?1, ?2)")?.execute(params![id, fold(&text)])?;
        }
        if kind == EXTRACTED {
            tx.prepare("INSERT INTO texts(id, body) VALUES (?1, ?2)")?.execute(params![id, text])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn searchable(db: &Connection) -> Result<u64, Error> {
    Ok(db.query_row("SELECT count(*) FROM files WHERE kind != ?1", [EMPTY], |r| r.get::<_, i64>(0))? as u64)
}

fn read_all(dir: &Path, o: &Options) -> Result<(), Error> {
    let mut db = open(dir)?;
    let mut s = Status { state: "reading".into(), files: searchable(&db)?, ..Default::default() };
    write_status(dir, &mut s)?;

    // What's indexed and not met again on the walk is gone, or skipped from now on.
    let mut known: HashMap<Vec<u8>, (i64, i64, i64)> = HashMap::new();
    let mut all = db.prepare("SELECT path, id, mtime, size FROM files")?;
    for row in all.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))? {
        let (path, what) = row?;
        known.insert(path, what);
    }
    drop(all);
    let mut todo: Vec<(Found, Option<i64>)> = Vec::new();
    walk_tree(o, 1_000_000, |parent, name, meta| {
        if !meta.is_file() {
            return;
        }
        let path = parent.join(name);
        if !plain(&path) && !extract::matches(&path) {
            return;
        }
        let f = Found { mtime: meta.mtime().saturating_mul(1_000_000_000) + meta.mtime_nsec(), size: meta.size(), path };
        match known.remove(f.path.as_os_str().as_bytes()) {
            Some((_, mtime, size)) if mtime == f.mtime && size == f.size as i64 => {}
            old => todo.push((f, old.map(|o| o.0))),
        }
    });
    let gone = known.len();
    let tx = db.transaction()?;
    for (id, ..) in known.into_values() {
        forget(&tx, id)?;
    }
    tx.commit()?;

    // Newest first: what was just worked on is what gets searched for.
    todo.sort_by_key(|(f, _)| std::cmp::Reverse(f.mtime));
    s.total = todo.len() as u64;
    let (mut batch, mut held, mut since, mut told) = (Vec::new(), 0, Instant::now(), Instant::now());
    for (i, (f, old)) in todo.iter().enumerate() {
        let new = read(f);
        s.no_pdf |= new.is_none();
        held += new.as_ref().map_or(0, |n| n.1.len());
        batch.push((i, *old, new));
        // Small transactions, so searching works meanwhile.
        if batch.len() >= 100 || held > 4 << 20 || since.elapsed() > Duration::from_millis(500) || i + 1 == todo.len() {
            write(&mut db, &todo, &mut batch)?;
            (held, since) = (0, Instant::now());
        }
        if told.elapsed() >= Duration::from_secs(1) {
            (s.done, s.files, told) = (i as u64 + 1, searchable(&db)?, Instant::now());
            write_status(dir, &mut s)?;
        }
    }
    // Merges away what deleted files left in the word list.
    if gone + todo.iter().filter(|t| t.1.is_some()).count() > 200 {
        db.execute("INSERT INTO fts(fts) VALUES ('optimize')", [])?;
    }
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    (s.state, s.done, s.files) = ("ready".into(), s.total, searchable(&db)?);
    write_status(dir, &mut s)
}

pub fn search(query: &str, limit: usize, stop: &AtomicBool) -> Vec<TextHit> {
    search_in(&cache_dir(), query, limit, stop).unwrap_or_default()
}

/// The words in the index closest to `word`, which isn't in it: same first letter, at most three.
fn closest(db: &Connection, word: &str, stop: &AtomicBool) -> rusqlite::Result<Vec<String>> {
    let k = slips(word);
    let Some(first) = word.chars().next().filter(|_| k > 0) else { return Ok(Vec::new()) };
    let after = char::from_u32(first as u32 + 1).unwrap_or(char::MAX);
    let typed: Vec<char> = word.chars().collect();
    let mut found = Vec::new();
    let mut terms = db.prepare("SELECT term, doc FROM terms WHERE term >= ?1 AND term < ?2")?;
    let mut rows = terms.query(params![first.to_string(), after.to_string()])?;
    while let Some(r) = rows.next()? {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let term = r.get_ref(0)?.as_str()?;
        if let Some((distance, _)) = near(&typed, term.chars(), k) {
            found.push((distance, std::cmp::Reverse(r.get::<_, i64>(1)?), term.to_string()));
        }
    }
    found.sort();
    Ok(found.into_iter().take(3).map(|f| f.2).collect())
}

fn search_in(dir: &Path, query: &str, limit: usize, stop: &AtomicBool) -> Result<Vec<TextHit>, Error> {
    let folded = fold(query);
    let mut typed = words(&folded);
    typed.retain(|w| w.chars().count() > 1);
    if limit == 0 || typed.iter().map(|w| w.chars().count()).sum::<usize>() < 3 {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(dir.join("files.db"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_millis(200))?;
    // For each typed word, the starts of words that will do for it.
    let mut groups: Vec<Vec<String>> = Vec::new();
    for w in typed {
        let known: Option<i64> = db.query_row("SELECT 1 FROM terms WHERE term >= ?1 AND term < ?2 LIMIT 1", [w, &format!("{w}\u{10ffff}")], |r| r.get(0)).optional()?;
        let mut group = if known.is_none() { closest(&db, w, stop)? } else { Vec::new() };
        if group.is_empty() {
            group.push(w.to_string());
        }
        groups.push(group);
    }
    // Every term is letters and digits inside quotes, so nothing typed is ever FTS syntax.
    let every: Vec<String> = groups.iter().map(|g| format!("({})", g.iter().map(|w| format!("\"{w}\"*")).collect::<Vec<_>>().join(" OR "))).collect();
    let mut matching = db.prepare("SELECT f.id, f.path, f.kind FROM fts JOIN files f ON f.id = fts.rowid WHERE fts MATCH ?1 ORDER BY rank")?;
    let mut rows = matching.query([every.join(" AND ")])?;
    let mut hits = Vec::new();
    while let Some(r) = rows.next()? {
        if hits.len() == limit || stop.load(Ordering::Relaxed) {
            break;
        }
        let path = PathBuf::from(OsString::from_vec(r.get(1)?));
        if !path.is_file() {
            continue;
        }
        let text = if r.get::<_, i64>(2)? == EXTRACTED {
            db.query_row("SELECT body FROM texts WHERE id = ?1", [r.get::<_, i64>(0)?], |t| t.get(0)).optional()?
        } else {
            read_plain(&path)
        };
        let (snippet, marks) = snippet(&text.unwrap_or_default(), &groups);
        hits.push(TextHit { path, snippet, marks });
    }
    Ok(hits)
}

/// About how many chars of context a snippet has.
const AROUND: usize = 72;

/// A line of `text` from where the words are closest together, with those words marked.
fn snippet(text: &str, groups: &[Vec<String>]) -> (String, Vec<(usize, usize)>) {
    let (folded, at) = fold_map(text);
    // Where each char of `folded` ends in `text`, with the accents that were dropped after it.
    let end_of = |i: usize| at.get(i + 1).copied().unwrap_or(text.len());
    // Words that match: their byte range in `text` and which typed words they do for.
    let mut found: Vec<(usize, usize, u64)> = Vec::new();
    let mut chars = folded.char_indices().enumerate().peekable();
    while let Some((i, (from, c))) = chars.next() {
        if !c.is_alphanumeric() {
            continue;
        }
        let (mut last, mut to) = (i, from + c.len_utf8());
        while let Some(&(j, (b, d))) = chars.peek().filter(|(_, (_, d))| d.is_alphanumeric()) {
            (last, to) = (j, b + d.len_utf8());
            chars.next();
        }
        let word = &folded[from..to];
        let which = groups.iter().take(64).enumerate().filter(|(_, g)| g.iter().any(|p| word.starts_with(p.as_str()))).fold(0u64, |m, (n, _)| m | 1 << n);
        if which != 0 {
            found.push((at[i], end_of(last), which));
        }
    }
    // The shortest stretch holding all of them (or as many as there are).
    let wanted = found.iter().fold(0, |m, f| m | f.2);
    let (mut best, mut count, mut left) = (None::<(usize, usize)>, [0usize; 64], 0);
    let mut have = 0u64;
    for right in 0..found.len() {
        for (n, c) in count.iter_mut().enumerate() {
            if found[right].2 >> n & 1 == 1 {
                *c += 1;
                have |= 1 << n;
            }
        }
        while have == wanted {
            let (a, b) = (found[left].0, found[right].1);
            if best.is_none_or(|(x, y)| b - a < y - x) {
                best = Some((a, b));
            }
            for (n, c) in count.iter_mut().enumerate() {
                if found[left].2 >> n & 1 == 1 {
                    *c -= 1;
                    if *c == 0 {
                        have &= !(1 << n);
                    }
                }
            }
            left += 1;
        }
    }
    let (first, last) = best.unwrap_or((0, 0));
    // Room left is shared between before and after.
    let span = text[first..last].chars().take(AROUND).count();
    let spare = AROUND - span;
    let from = text[..first].char_indices().rev().take(spare / 2).last().map_or(first, |c| c.0);
    let before = text[from..first].chars().count();
    let to = text[from..].char_indices().nth((before + span + (AROUND - before - span)).min(AROUND)).map_or(text.len(), |c| from + c.0);
    // Cut at spaces, never into a match.
    let inside_word = |i: usize| i > 0 && i < text.len() && !text[..i].ends_with(char::is_whitespace) && !text[i..].starts_with(char::is_whitespace);
    let from = if inside_word(from) { text[from..first].find(char::is_whitespace).map_or(first, |n| from + n) } else { from };
    let to = if inside_word(to) {
        let floor = last.min(to);
        text[floor..to].rfind(char::is_whitespace).map_or(if last > first && last <= to { last } else { to }, |n| floor + n)
    } else {
        to
    };

    let mut out = String::new();
    if !text[..from].trim().is_empty() {
        out.push('…');
    }
    let (mut marks, mut next, mut open, mut space) = (Vec::new(), found.partition_point(|f| f.1 <= from), None, false);
    for (i, c) in text[from..to].char_indices() {
        let i = from + i;
        if open.is_some() && next < found.len() && i >= found[next].1 {
            marks.push((open.take().unwrap_or(0), out.len()));
            next += 1;
        }
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty() && out != "…";
            continue;
        }
        if std::mem::take(&mut space) {
            out.push(' ');
        }
        if open.is_none() && next < found.len() && i >= found[next].0 && fold_char(c).is_some() {
            open = Some(out.len());
        }
        out.push(c);
    }
    if let Some(start) = open {
        marks.push((start, out.len()));
    }
    if !text[to..].trim().is_empty() {
        out.push('…');
    }
    (out, marks)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::extract::tests::zipped;

    /// One page saying "Hello sandbox"; poppler mends the missing cross references.
    pub(crate) const PDF: &str = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n4 0 obj<</Length 44>>stream\nBT /F1 12 Tf 20 100 Td (Hello sandbox) Tj ET\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

    struct Home {
        _temp: tempfile::TempDir,
        dir: PathBuf,
        o: Options,
    }

    fn home() -> Home {
        let temp = tempfile::tempdir().unwrap();
        let (dir, home) = (temp.path().join("cache/alkyon/search"), temp.path().join("home"));
        fs::create_dir(&home).unwrap();
        Home { dir, o: Options { home, skip: Vec::new(), inside: true }, _temp: temp }
    }

    impl Home {
        fn put(&self, name: &str, body: &[u8]) {
            let path = self.o.home.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        fn update(&self) -> Status {
            update_in(&self.dir, &self.o, false).unwrap();
            status_in(&self.dir).unwrap()
        }
        fn search(&self, q: &str) -> Vec<String> {
            let hits = search_in(&self.dir, q, 10, &AtomicBool::new(false)).unwrap();
            let mut names: Vec<String> = hits.iter().map(|h| h.path.strip_prefix(&self.o.home).unwrap().display().to_string()).collect();
            names.sort();
            names
        }
    }

    #[test]
    fn adding_changing_deleting_and_skipping() {
        let mut h = home();
        h.put("a.txt", b"the quarterly budget");
        h.put("sub/b.md", "Συμβόλαιο για το σπίτι".as_bytes());
        h.put("README", b"plumbing");
        h.put("bin.txt", b"plumbing\0");
        h.put("latin.txt", b"plumbing \xff");
        h.put("pic.jpg", b"plumbing");
        h.put("big.txt", &b"plumbing ".repeat(300_000));
        let s = h.update();
        assert_eq!((s.state.as_str(), s.files, s.done, s.total), ("ready", 3, 6, 6));
        assert!(s.bytes > 0 && s.at > 0);
        assert_eq!(h.search("budg quart"), ["a.txt"]);
        assert_eq!(h.search("συμβολαιο σπιτι"), ["sub/b.md"]);
        assert_eq!(h.search("plumbing"), ["README"]);
        assert_eq!(fs::metadata(&h.dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(h.dir.join("files.db")).unwrap().mode() & 0o777, 0o600);
        assert_eq!(h.update().total, 0, "nothing changed, nothing read again");

        h.put("a.txt", b"the yearly forecast, longer");
        h.put("c.txt", b"forecast");
        fs::remove_file(h.o.home.join("README")).unwrap();
        assert!(h.search("plumbing").is_empty(), "a deleted file is left out before the next run");
        h.o.skip = vec![h.o.home.join("sub")];
        let s = h.update();
        assert_eq!((s.files, s.total), (2, 2));
        assert!(h.search("budget").is_empty() && h.search("συμβολαιο").is_empty() && h.search("plumbing").is_empty());
        assert_eq!(h.search("forecast"), ["a.txt", "c.txt"]);

        h.o.inside = false;
        let s = h.update();
        assert_eq!((s.state.as_str(), s.files), ("off", 0));
        assert!(!h.dir.join("files.db").exists() && search_in(&h.dir, "forecast", 5, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn typos_and_queries_that_look_like_syntax() {
        let h = home();
        h.put("a.txt", b"invoice for october NEAR the OR gate, invoicing");
        h.update();
        assert_eq!(h.search("invoise ocotber"), ["a.txt"]);
        assert!(h.search("xnvoice").is_empty(), "the first letter narrows the guess");
        for q in ["\"", "\"invoice", "invoice\"*", "NEAR(invoice", "-invoice", "body:invoice", "invoice AND (", "^invoice +"] {
            let found = h.search(q);
            assert!(found.is_empty() || found == ["a.txt"], "{q}");
        }
        assert_eq!(h.search("OR gate"), ["a.txt"]);
        assert!(h.search("in").is_empty() && h.search("a b c").is_empty() && h.search("").is_empty());
    }

    #[test]
    fn office_text_is_kept_for_snippets() {
        let h = home();
        zipped(&h.o.home.join("a.docx"), &[("word/document.xml", "<w:p><w:r><w:t>Ανα</w:t></w:r><w:r><w:t>κοίνωση ΠΛΗΡΩΜΉΣ</w:t></w:r></w:p>")]);
        assert_eq!(h.update().files, 1);
        let hits = search_in(&h.dir, "ανακοινωση πληρωμης", 5, &AtomicBool::new(false)).unwrap();
        let marked: Vec<&str> = hits[0].marks.iter().map(|&(a, b)| &hits[0].snippet[a..b]).collect();
        assert_eq!(marked, ["Ανακοίνωση", "ΠΛΗΡΩΜΉΣ"]);
    }

    #[test]
    fn pdf_is_read_or_tried_again() {
        let h = home();
        h.put("a.pdf", PDF.as_bytes());
        let s = h.update();
        if s.no_pdf {
            assert_eq!(s.files, 0);
            assert!(h.update().no_pdf, "not recorded, so it's tried again");
        } else {
            assert_eq!(h.search("sandbox"), ["a.pdf"]);
        }
    }

    #[test]
    fn snippets_mark_accented_greek() {
        let groups = |w: &[&str]| w.iter().map(|w| vec![w.to_string()]).collect::<Vec<_>>();
        let filler = "λέξη ".repeat(60);
        let text = format!("σπίτι μόνο του {filler}\n\nΤο Συμβόλαιο\tγια το σπίτι,   υπογράφηκε. {filler}");
        let (s, marks) = snippet(&text, &groups(&["συμβολ", "σπιτι"]));
        let marked: Vec<&str> = marks.iter().map(|&(a, b)| &s[a..b]).collect();
        assert_eq!(marked, ["Συμβόλαιο", "σπίτι"], "{s}");
        assert!(s.starts_with('…') && s.ends_with('…') && s.contains("για το σπίτι, υπογράφηκε"), "{s}");
        assert!(s.chars().count() <= AROUND + 2, "{s}");
        assert!(s.trim_matches('…').split(' ').all(|w| ["λέξη", "Το", "Συμβόλαιο", "για", "το", "σπίτι,", "υπογράφηκε."].contains(&w)), "cut inside a word: {s}");

        let (s, marks) = snippet("cafe\u{301} au lait", &groups(&["cafe"]));
        assert_eq!((s.as_str(), marks), ("cafe\u{301} au lait", vec![(0, 6)]));
        assert_eq!(snippet("", &groups(&["x"])), (String::new(), Vec::new()));
        assert_eq!(snippet("short text", &groups(&["gone"])), ("short text".into(), Vec::new()));
        let long = "x".repeat(300);
        for text in [long.clone(), format!("{long} tail {long}"), format!("a {long}")] {
            let (s, marks) = snippet(&text, &groups(&["x", "tail"]));
            assert!(marks.iter().all(|&(a, b)| s.get(a..b).is_some()), "{s}");
        }
    }

    #[test]
    fn a_damaged_database_is_made_again() {
        let h = home();
        h.put("a.txt", b"findable");
        h.update();
        fs::write(h.dir.join("files.db"), b"this is not a database ".repeat(500)).unwrap();
        assert!(search_in(&h.dir, "findable", 5, &AtomicBool::new(false)).is_err());
        assert_eq!(h.update().files, 1);
        assert_eq!(h.search("findable"), ["a.txt"]);
        // Damage past the header is met later, while reading the tables.
        let mut data = fs::read(h.dir.join("files.db")).unwrap();
        data[4096..].fill(0xa5);
        fs::write(h.dir.join("files.db"), data).unwrap();
        h.put("b.txt", b"findable too");
        assert_eq!(h.update().files, 2);
        // Another version of the schema starts over.
        Connection::open(h.dir.join("files.db")).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert_eq!(h.update().total, 2);
    }

    #[test]
    fn one_run_at_a_time() {
        let h = home();
        h.put("a.txt", b"findable");
        h.update();
        let mut s = Status { state: "reading".into(), ..Default::default() };
        write_status(&h.dir, &mut s).unwrap();
        assert_eq!(status_in(&h.dir).unwrap().state, "ready", "a dead run's status");
        let lock = File::open(h.dir.join("lock")).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        h.put("b.txt", b"findable");
        update_in(&h.dir, &h.o, false).unwrap();
        assert_eq!(status_in(&h.dir).unwrap().state, "reading");
        assert_eq!(h.search("findable"), ["a.txt"]);
    }

    #[test]
    #[ignore = "timing: run in release with --nocapture"]
    fn timing_index() {
        let h = home();
        let words: Vec<String> = (0..20_000u32).map(|i| (0..4 + i % 6).map(|k| (b'a' + ((i / 7u32.pow(k % 5) + k * 11 + i) % 26) as u8) as char).collect()).collect();
        for f in 0..5_000usize {
            let body: Vec<&str> = (0..600).map(|i| words[(f * 31 + i * i * 7 + i) % words.len()].as_str()).collect();
            h.put(&format!("d{}/f{f}.txt", f / 100), format!("{} budget report {}", body.join(" "), if f % 100 == 0 { "zanzibar" } else { "" }).as_bytes());
        }
        let t = Instant::now();
        let s = h.update();
        println!("indexed {} files in {:?}, {:.1} MB on disk", s.files, t.elapsed(), s.bytes as f64 / 1e6);
        let t = Instant::now();
        h.update();
        println!("unchanged run {:?}", t.elapsed());
        for q in ["zanzibar", "budget report", "budg", "zanzibat", "nothinghere"] {
            let t = Instant::now();
            let n = h.search(q).len();
            println!("{q:16} {:?} {n} hits", t.elapsed());
        }
    }
}
