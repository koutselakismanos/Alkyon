//! Archives, for Files and the desktop alike: what opens with a double click, taking one apart
//! beside itself, and making one. Tools do the work; those that read files from others run where
//! they can write nothing but the folder they fill.

use crate::convert::{claim, split_ext, unique};
use gtk::{gio, glib, prelude::*};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// A password on its way to a tool, wiped when it has been used.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(text: &str) -> Self {
        // In one allocation, so no copy is left where it grew.
        let mut line = Vec::with_capacity(text.len() + 1);
        line.extend_from_slice(text.as_bytes());
        line.push(b'\n');
        Self(line)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        crate::secret::wipe(&mut self.0);
    }
}

/// Why nothing came of it.
#[derive(Debug, PartialEq)]
pub enum Fail {
    Stopped,
    /// It needs a password; `wrong` when the one given isn't it.
    Locked { wrong: bool },
    Said(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Seven,
    Tar,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Zip, Kind::Seven, Kind::Tar];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "Zip",
            Kind::Seven => "7z",
            Kind::Tar => "Tar",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Kind::Zip => ".zip",
            Kind::Seven => ".7z",
            Kind::Tar => ".tar.gz",
        }
    }

    /// Whether the tool that makes it is installed.
    pub fn available(self) -> bool {
        match self {
            Kind::Zip => has("7z") || has("zip"),
            Kind::Seven => has("7z"),
            Kind::Tar => has("tar") && has("gzip"),
        }
    }

    /// Only 7-Zip reads a password without showing it to every other program.
    pub fn locks(self) -> bool {
        self != Kind::Tar && has("7z")
    }

    fn of(name: &OsStr) -> Kind {
        let name = name.to_string_lossy().to_lowercase();
        if name.ends_with(".7z") { Kind::Seven } else if name.ends_with(".zip") { Kind::Zip } else { Kind::Tar }
    }
}

fn has(bin: &str) -> bool {
    glib::find_program_in_path(bin).is_some()
}

/// Whether a double click takes `name` apart. Packages, disk images and apps that happen to be
/// archives inside keep opening with what they are for.
pub fn opens(name: &str) -> bool {
    let n = name.to_lowercase();
    !n.contains(".pkg.tar") && (tarball(&n) || [".zip", ".7z", ".rar", ".gz", ".xz", ".zst", ".bz2"].iter().any(|e| n.len() > e.len() && n.ends_with(e)))
}

/// Whether "Extract" is offered for `name`, also where a double click does something else.
pub fn archive(name: &str) -> bool {
    let n = name.to_lowercase();
    opens(name) || n.contains(".pkg.tar") || [".iso", ".jar", ".apk", ".deb", ".rpm", ".cab"].iter().any(|e| n.ends_with(e))
}

fn tarball(name: &str) -> bool {
    let n = name.to_lowercase();
    [".tar", ".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tgz", ".txz", ".tbz2", ".tzst"].iter().any(|e| n.len() > e.len() && n.ends_with(e))
}

/// What one archive of `files` is called, without its ending.
pub fn stem(files: &[PathBuf]) -> String {
    match files {
        [one] => {
            let name = one.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if one.is_dir() { name } else { split_ext(&name).0 }
        }
        _ => "Archive".into(),
    }
}

/// Takes the name of the archive to be made at once, with an empty file for [`compress`] to fill.
pub fn reserve(dir: &Path, stem: &str, kind: Kind) -> Result<PathBuf, String> {
    claim(dir, format!("{stem}{}", kind.ext())).map_err(|e| format!("Couldn't compress: {}", reason(&e)))
}

fn reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => "this folder can't be written to".into(),
        std::io::ErrorKind::StorageFull => "there isn't enough free space".into(),
        _ => e.to_string(),
    }
}

/// Starts `cmd` away from any terminal: a tool that asks something there would wait for an
/// answer nobody sees it needs.
fn detach(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: the child only calls setsid, which is async-signal-safe and touches no memory.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// The command that reads `archive` with a tool that writes only into `out`.
fn jailed(argv: &[&str], archive: &Path, out: Option<&Path>) -> Result<Command, Fail> {
    let missing = |what: &str| Fail::Said(format!("Extracting this needs {what}"));
    let exe = glib::find_program_in_path(argv[0]).and_then(|p| std::fs::canonicalize(p).ok()).ok_or_else(|| missing("7-Zip (install 7zip)"))?;
    if !has("bwrap") {
        return Err(missing("bubblewrap (install bubblewrap)"));
    }
    let argv = crate::sandbox::build(argv.iter().map(|a| a.to_string()).collect(), exe, archive, out).ok_or_else(|| Fail::Said("Couldn't start the extractor".into()))?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    Ok(cmd)
}

/// Whether 7-Zip says the archive, or something in it, needs a password.
fn locked(path: &Path) -> bool {
    let Ok(mut cmd) = jailed(&["7z", "l", "-slt", "--", &path.to_string_lossy()], path, None) else { return false };
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    detach(&mut cmd);
    let Ok(mut child) = cmd.spawn() else { return false };
    let found = child.stdout.take().is_some_and(says_locked);
    // A long list is cut short once it has said so.
    let _ = child.kill();
    let _ = child.wait();
    found
}

/// Reads 7-Zip's list. A list that itself needs the password is only a question for it.
fn says_locked(list: impl Read) -> bool {
    use std::io::BufRead;
    std::io::BufReader::new(list).split(b'\n').map_while(Result::ok).any(|l| l.starts_with(b"Encrypted = +") || l.starts_with(b"Enter password"))
}

/// What a running tool is given to read.
enum Feed {
    Nothing,
    Secret(Secret),
    /// The file itself: how much of it has been read is how far the tool is.
    File(PathBuf),
}

/// How a tool says how far it is.
#[derive(Clone, Copy, PartialEq)]
enum Tells {
    /// By what it took of the file it was fed, or not at all.
    Nothing,
    /// "42%" on its output.
    Percent,
    /// "tar: 500" among its complaints: blocks of 10 KiB, of this many bytes.
    Blocks(u64),
}

const PARTS: u64 = 1000;

/// Runs `cmd` to its end. What it complained of comes back when it failed.
fn tool(mut cmd: Command, feed: Feed, tells: Tells, cancel: &gio::Cancellable, progress: &dyn Fn(f64)) -> Result<(), Fail> {
    cmd.stdin(if matches!(feed, Feed::Nothing) { Stdio::null() } else { Stdio::piped() }).stdout(if tells == Tells::Percent { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::piped());
    detach(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| Fail::Said(format!("{}: {e}", cmd.get_program().to_string_lossy())))?;
    let at = Arc::new(AtomicU64::new(0));
    let (given, seen) = (matches!(feed, Feed::Secret(_)), at.clone());
    if let Some(mut stdin) = child.stdin.take() {
        // A tool that stops reading ends this thread too: its pipe closes.
        std::thread::spawn(move || match feed {
            Feed::Secret(s) => drop(stdin.write_all(&s.0)),
            Feed::File(path) => {
                let Ok(mut file) = std::fs::File::open(path) else { return };
                let whole = file.metadata().map_or(0, |m| m.len()).max(1);
                let (mut buf, mut done) = (vec![0; 1 << 18], 0u64);
                while let Ok(n @ 1..) = file.read(&mut buf) {
                    if stdin.write_all(&buf[..n]).is_err() {
                        return;
                    }
                    done += n as u64;
                    seen.store((done * PARTS / whole).min(PARTS), Ordering::Relaxed);
                }
            }
            Feed::Nothing => {}
        });
    }
    if let Some(out) = child.stdout.take() {
        let seen = at.clone();
        std::thread::spawn(move || percents(out, |p| seen.store(p * PARTS / 100, Ordering::Relaxed)));
    }
    // Read while it runs: a full pipe would stop the tool for good.
    let seen = at.clone();
    let complaints = child.stderr.take().map(|e| std::thread::spawn(move || complaints(e, tells, &seen)));
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Fail::Stopped);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(Fail::Said(e.to_string())),
        }
        progress(at.load(Ordering::Relaxed) as f64 / PARTS as f64);
    };
    if status.success() {
        progress(1.0);
        return Ok(());
    }
    let said = complaints.and_then(|c| c.join().ok()).unwrap_or_default();
    Err(if given && said.contains("Wrong password") { Fail::Locked { wrong: true } } else { Fail::Said(said) })
}

/// Finds the percentages 7-Zip writes over one another.
fn percents(mut out: impl Read, mut found: impl FnMut(u64)) {
    let (mut buf, mut number) = ([0; 4096], None::<u64>);
    while let Ok(n @ 1..) = out.read(&mut buf) {
        for b in &buf[..n] {
            number = match b {
                b'0'..=b'9' => Some(number.unwrap_or(0).saturating_mul(10).saturating_add(u64::from(b - b'0'))),
                b'%' => {
                    if let Some(p) = number.filter(|p| *p <= 100) {
                        found(p);
                    }
                    None
                }
                _ => None,
            };
        }
    }
}

/// What a tool complained of, without the blocks tar counts there. Only the end of a lot is kept.
fn complaints(stream: impl Read, tells: Tells, at: &AtomicU64) -> String {
    use std::io::BufRead;
    let mut said = String::new();
    for line in std::io::BufReader::new(stream).split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if let Tells::Blocks(total) = tells
            && let Some(blocks) = line.strip_prefix("tar: ").and_then(|n| n.parse::<u64>().ok())
        {
            at.store((blocks.saturating_mul(10240 * PARTS) / total.max(1)).min(PARTS), Ordering::Relaxed);
            continue;
        }
        if line.is_empty() {
            continue;
        }
        // 7-Zip may name every file it couldn't read: the first ones say enough.
        if said.len() < 8192 {
            said.push_str(line);
            said.push('\n');
        }
    }
    said
}

/// A tool's words as something to read, about `name`.
fn plainly(said: &str, name: &str, extracting: bool) -> String {
    let any = |words: &[&str]| words.iter().any(|w| said.contains(w));
    if any(&["No space left", "not enough space"]) {
        return "There isn't enough free space".into();
    }
    if any(&["Permission denied"]) {
        return if extracting { format!("Couldn't extract “{name}”: permission denied") } else { "Some of it can't be read".into() };
    }
    if extracting && any(&["unable to get password", "need PK compat"]) {
        return "This archive needs 7-Zip to open (install 7zip)".into();
    }
    if extracting && any(&["as archive", "Is not archive", "Headers Error", "Unexpected end", "Data Error", "CRC Failed", "not look like a tar", "not in gzip format", "End-of-central-directory", "Error is not recoverable"]) {
        return format!("“{name}” is damaged or isn't an archive");
    }
    match said.lines().rfind(|l| !l.ends_with(':')) {
        Some(last) => last.to_string(),
        None => format!("Couldn't {} “{name}”", if extracting { "extract" } else { "make" }),
    }
}

/// The flag for what a tarball is packed with, told by how it begins: tar can't find out for
/// itself from a pipe.
fn packed(path: &Path) -> std::io::Result<Option<&'static str>> {
    let mut head = Vec::new();
    std::fs::File::open(path)?.take(6).read_to_end(&mut head)?;
    Ok(match head.as_slice() {
        [0x1f, 0x8b, ..] => Some("-z"),
        [b'B', b'Z', b'h', ..] => Some("-j"),
        [0xfd, b'7', b'z', b'X', b'Z', ..] => Some("-J"),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Some("--zstd"),
        _ => None,
    })
}

/// Takes the archive at `path` apart beside it and says what came out: the one thing in it, or a
/// folder named after it. Nothing is replaced, and nothing is left behind when it fails.
pub fn extract(path: &Path, password: Option<Secret>, cancel: &gio::Cancellable, progress: &dyn Fn(f64)) -> Result<PathBuf, Fail> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(Fail::Said("Missing file name".into())) };
    let name = name.to_string_lossy().into_owned();
    if password.is_none() && !tarball(&name) && locked(path) {
        return Err(Fail::Locked { wrong: false });
    }
    // Aside, to keep the final name free even when the archive contains a folder of that name.
    let stage = glib::mkdtemp_full(dir.join(".alkyon-extract-XXXXXX"), 0o777).ok_or_else(|| Fail::Said("Couldn't extract: this folder can't be written to".into()))?;
    let (from, into) = (path.to_string_lossy(), stage.to_string_lossy());
    let run = || {
        if tarball(&name) {
            let flag = packed(path).map_err(|e| Fail::Said(e.to_string()))?;
            let argv: Vec<&str> = ["tar", "-x"].into_iter().chain(flag).chain(["-f", "-", "-C", &into]).collect();
            tool(jailed(&argv, path, Some(&stage))?, Feed::File(path.to_path_buf()), Tells::Nothing, cancel, progress)
        } else if !has("7z") && has("unzip") && name.to_lowercase().ends_with(".zip") {
            tool(jailed(&["unzip", "-q", "-n", &from, "-d", &into], path, Some(&stage))?, Feed::Nothing, Tells::Nothing, cancel, progress)
        } else {
            let out = format!("-o{into}");
            let argv = ["7z", "x", "-y", "-bso0", "-bsp1", &out, "--", &from];
            tool(jailed(&argv, path, Some(&stage))?, password.map_or(Feed::Nothing, Feed::Secret), Tells::Percent, cancel, progress)
        }
    };
    match run() {
        Ok(()) => finish(dir, &stage, &split_ext(&name).0).map_err(|e| Fail::Said(format!("Extracted to {}: {e}", stage.display()))),
        Err(e) => {
            sweep(&stage);
            Err(if let Fail::Said(said) = e { Fail::Said(plainly(&said, &name, true)) } else { e })
        }
    }
}

/// Removes a folder of ours, also where the archive made folders nobody may write to.
fn sweep(stage: &Path) {
    if std::fs::remove_dir_all(stage).is_ok() {
        return;
    }
    fn open(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                open(&entry.path());
            }
        }
    }
    open(stage);
    let _ = std::fs::remove_dir_all(stage);
}

/// Publish just the sole entry when possible. Never replace a sibling, even
/// if another extraction finishes between choosing a name and renaming.
fn finish(dir: &Path, stage: &Path, name: &str) -> std::io::Result<PathBuf> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let parent = gio::File::for_path(dir);
    let free = |name: &OsStr| unique(&parent, name).path().ok_or_else(|| std::io::Error::other("Missing destination"));
    let mut entries = std::fs::read_dir(stage)?;
    if let (Some(Ok(only)), None) = (entries.next(), entries.next()) {
        let dest = free(&only.file_name())?;
        if renameat_with(CWD, only.path(), CWD, &dest, RenameFlags::NOREPLACE).is_ok() {
            let _ = std::fs::remove_dir(stage);
            return Ok(dest);
        }
    }
    let dest = free(OsStr::new(name))?;
    renameat_with(CWD, stage, CWD, &dest, RenameFlags::NOREPLACE)?;
    Ok(dest)
}

/// How much is in `path`, as tar counts it: a header for each thing, and whole blocks.
fn measure(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else { return 0 };
    if meta.is_dir() {
        return 512 + std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| measure(&e.path())).sum::<u64>();
    }
    512 + if meta.is_file() { meta.len().next_multiple_of(512) } else { 0 }
}

/// Packs `files`, all of one folder, into `out`, a name from [`reserve`] whose ending says what
/// kind it is. When nothing comes of it, `out` goes too.
pub fn compress(files: &[PathBuf], out: &Path, password: Option<Secret>, cancel: &gio::Cancellable, progress: &dyn Fn(f64)) -> Result<(), Fail> {
    let result = pack(files, out, password, cancel, progress);
    if result.is_err() {
        let _ = std::fs::remove_file(out);
    }
    result
}

fn pack(files: &[PathBuf], out: &Path, password: Option<Secret>, cancel: &gio::Cancellable, progress: &dyn Fn(f64)) -> Result<(), Fail> {
    let (Some(dir), Some(name)) = (out.parent(), out.file_name()) else { return Err(Fail::Said("Missing file name".into())) };
    if files.is_empty() || files.iter().any(|f| f.parent() != Some(dir)) {
        return Err(Fail::Said("Compressing works on files in one folder".into()));
    }
    let kind = Kind::of(name);
    if password.is_some() && !kind.locks() {
        return Err(Fail::Said("A password needs 7-Zip (install 7zip)".into()));
    }
    // zip and 7z take an empty file for a broken archive: they write beside it.
    let stage = glib::mkdtemp_full(dir.join(".alkyon-compress-XXXXXX"), 0o777).ok_or_else(|| Fail::Said("Couldn't compress in this folder".into()))?;
    let made = stage.join(format!("archive{}", kind.ext()));
    let seven = has("7z");
    let (bin, flags, tells): (_, Vec<&str>, _) = match kind {
        Kind::Zip if !seven => ("zip", vec!["-r", "-q", "-y"], Tells::Nothing),
        Kind::Tar => ("tar", vec!["-c", "-z", "--checkpoint=100", "--checkpoint-action=echo=%u", "-f"], Tells::Blocks(files.iter().map(|f| measure(f)).sum())),
        _ => {
            // Links stay links, and a name with a star in it is only that name.
            let mut flags = vec!["a", "-y", "-bso0", "-bsp1", "-snl", "-spd"];
            flags.extend(if kind == Kind::Zip { ["-tzip", "-mcu=on"] } else { ["-t7z", "-ms=on"] });
            if password.is_some() {
                flags.extend(["-p", if kind == Kind::Zip { "-mem=AES256" } else { "-mhe=on" }]);
            }
            ("7z", flags, Tells::Percent)
        }
    };
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir).args(flags).arg(&made).arg("--").args(files.iter().filter_map(|f| f.file_name()).map(OsString::from));
    // It asks for a new password twice.
    let twice = password.map(|p| {
        let mut both = Vec::with_capacity(p.0.len() * 2);
        both.extend_from_slice(&p.0);
        both.extend_from_slice(&p.0);
        Secret(both)
    });
    let name = name.to_string_lossy();
    let result = tool(cmd, twice.map_or(Feed::Nothing, Feed::Secret), tells, cancel, progress)
        .map_err(|e| if let Fail::Said(said) = e { Fail::Said(plainly(&said, &name, false)) } else { e })
        .and_then(|()| std::fs::rename(&made, out).map_err(|e| Fail::Said(format!("Couldn't make “{name}”: {}", reason(&e)))));
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// What "Compress As…" was told.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub stem: String,
    pub kind: Kind,
    /// One archive for each file, named after it.
    pub each: bool,
    /// Empty for none.
    pub password: String,
}

impl Order {
    /// What "Compress" does without asking: a zip, or what there is a tool for.
    pub fn plain(files: &[PathBuf]) -> Result<Order, String> {
        let kind = Kind::ALL.into_iter().find(|k| k.available()).ok_or("Compressing needs 7-Zip (install 7zip)")?;
        Ok(Order { stem: stem(files), kind, each: false, password: String::new() })
    }

    /// The archives to make: what goes into each, and its name without the ending.
    pub fn groups(&self, files: &[PathBuf]) -> Vec<(Vec<PathBuf>, String)> {
        if self.each && files.len() > 1 { files.iter().map(|f| (vec![f.clone()], stem(std::slice::from_ref(f)))).collect() } else { vec![(files.to_vec(), self.stem.clone())] }
    }

    /// For the desktop, which has Files ask and reads this from it.
    pub fn write(&self) -> String {
        format!("{}\n{}\n{}\n{}\n", self.stem, self.kind.label(), self.each, self.password)
    }

    pub fn read(text: &str) -> Option<Order> {
        let mut lines = text.split('\n');
        let (stem, kind, each, password) = (lines.next()?, lines.next()?, lines.next()?, lines.next()?);
        Some(Order { stem: stem.into(), kind: Kind::ALL.into_iter().find(|k| k.label() == kind)?, each: each == "true", password: password.into() })
    }
}

/// Why `password` can't lock an archive of this kind, if it can't.
pub fn refuses(kind: Kind, password: &str) -> Option<&'static str> {
    (kind == Kind::Zip && !password.is_ascii()).then_some("A zip password takes only English letters, digits and signs. 7z takes any.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("alkyon-archive-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn names(&self) -> Vec<String> {
            let mut all: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            all.sort();
            all
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Everything is here, and a sandbox may start: a build container has bwrap but may forbid it.
    fn tools() -> bool {
        ["7z", "tar", "gzip"].iter().all(|b| has(b)) && Command::new("bwrap").args(["--ro-bind", "/", "/", "--unshare-all", "true"]).output().is_ok_and(|o| o.status.success())
    }
    fn go() -> gio::Cancellable {
        gio::Cancellable::new()
    }

    #[test]
    fn a_double_click_opens_archives_and_nothing_that_only_looks_like_one() {
        for name in ["a.zip", "A.ZIP", "a.7z", "a.rar", "a.tar", "a.tar.gz", "a.tgz", "a.tar.zst", "notes.txt.gz", "δοκιμή.zip"] {
            assert!(opens(name) && archive(name), "{name}");
        }
        for name in ["a.deb", "a.rpm", "a.iso", "a.jar", "a.apk", "a.pkg.tar.zst"] {
            assert!(!opens(name) && archive(name), "{name}");
        }
        for name in ["a.docx", "a.epub", "zip", ".zip", "a.zip.part", "tar.txt", "my.tar.notes"] {
            assert!(!opens(name) && !archive(name), "{name}");
        }
    }

    #[test]
    fn an_order_survives_the_way_to_the_desktop() {
        let order = Order { stem: "Ferry trip".into(), kind: Kind::Seven, each: true, password: "a b é".into() };
        assert_eq!(Order::read(&order.write()), Some(order.clone()));
        assert_eq!(Order::read("half"), None);
        let files = [PathBuf::from("/d/a.jpg"), PathBuf::from("/d/b.pdf")];
        assert_eq!(order.groups(&files).into_iter().map(|g| g.1).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(Order { each: false, ..order }.groups(&files), [(files.to_vec(), "Ferry trip".to_string())]);
    }

    #[test]
    fn percentages_are_found_between_what_is_wiped_out() {
        let mut seen = Vec::new();
        percents(&b"  0%\x08\x08\x08\x08 60% 4 + d/50 files\x08\x08\x08100%"[..], |p| seen.push(p));
        assert_eq!(seen, [0, 60, 100]);
    }

    #[test]
    fn a_list_says_whether_a_password_is_needed() {
        assert!(says_locked(&b"Path = a.txt\nEncrypted = -\nPath = b.txt\nEncrypted = +\n"[..]));
        assert!(says_locked(&b"\nListing archive: a.7z\n\nEnter password:"[..]));
        assert!(!says_locked(&b"Path = Encrypted = +\nEncrypted = -\n"[..]));
    }

    #[test]
    fn every_kind_comes_back_as_it_was_and_beside_what_is_there() {
        if !tools() {
            return;
        }
        for kind in Kind::ALL {
            let t = Scratch::new(kind.label());
            let trip = t.0.join("Ferry trip");
            std::fs::create_dir(&trip).unwrap();
            std::fs::write(trip.join("Ελλάδα.txt"), "hello").unwrap();
            std::fs::write(trip.join("run"), "#!/bin/sh\n").unwrap();
            // Hard to pack, so it takes long enough to be seen on the way.
            let mut dice = 1u32;
            let noise: Vec<u8> = std::iter::repeat_with(|| { dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (dice >> 24) as u8 }).take(24_000_000).collect();
            std::fs::write(trip.join("big"), noise).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(trip.join("run"), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("run", trip.join("link")).unwrap();
            let files = [trip.clone()];
            assert_eq!(stem(&files), "Ferry trip");
            let out = reserve(&t.0, &stem(&files), kind).unwrap();
            let steps = RefCell::new(Vec::new());
            compress(&files, &out, None, &go(), &|p| steps.borrow_mut().push(p)).unwrap();
            assert_eq!(steps.borrow().last(), Some(&1.0));
            assert!(steps.borrow().is_sorted() && steps.borrow().iter().any(|p| *p > 0.0 && *p < 1.0), "{kind:?} {steps:?}");
            let made = extract(&out, None, &go(), &|_| {}).unwrap();
            assert_eq!(made, t.0.join("Ferry trip (2)"), "{kind:?}");
            assert_eq!(std::fs::read_to_string(made.join("Ελλάδα.txt")).unwrap(), "hello");
            assert_eq!(std::fs::read_link(made.join("link")).unwrap(), Path::new("run"), "{kind:?}");
            assert_ne!(std::fs::metadata(made.join("run")).unwrap().permissions().mode() & 0o100, 0, "{kind:?}");
            assert_eq!(t.names(), ["Ferry trip".to_string(), "Ferry trip (2)".into(), format!("Ferry trip{}", kind.ext())]);
        }
    }

    #[test]
    fn several_things_go_into_a_folder_named_after_the_archive_and_odd_names_are_only_names() {
        if !tools() {
            return;
        }
        for kind in Kind::ALL {
            let t = Scratch::new(&format!("odd-{}", kind.label()));
            let odd = ["-x", "@list", "a*", "ab"];
            for name in odd {
                std::fs::write(t.0.join(name), name).unwrap();
            }
            let files: Vec<PathBuf> = odd[..3].iter().map(|n| t.0.join(n)).collect();
            let out = reserve(&t.0, &stem(&files), kind).unwrap();
            compress(&files, &out, None, &go(), &|_| {}).unwrap();
            let made = extract(&out, None, &go(), &|_| {}).unwrap();
            assert_eq!(made, t.0.join("Archive"));
            let mut inside: Vec<_> = std::fs::read_dir(&made).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            inside.sort();
            assert_eq!(inside, ["-x", "@list", "a*"], "{kind:?}");
        }
    }

    #[test]
    fn a_password_locks_and_opens_and_a_wrong_one_leaves_nothing_behind() {
        if !tools() {
            return;
        }
        for (kind, word) in [(Kind::Zip, "pass word"), (Kind::Seven, "paß λέξη")] {
            let t = Scratch::new(&format!("lock-{}", kind.label()));
            std::fs::write(t.0.join("a.txt"), "hello").unwrap();
            let out = reserve(&t.0, "safe", kind).unwrap();
            compress(&[t.0.join("a.txt")], &out, Some(Secret::new(word)), &go(), &|_| {}).unwrap();
            std::fs::remove_file(t.0.join("a.txt")).unwrap();
            let open = |p: Option<&str>| extract(&out, p.map(Secret::new), &go(), &|_| {});
            assert_eq!(open(None), Err(Fail::Locked { wrong: false }), "{kind:?}");
            assert_eq!(open(Some("wrong")), Err(Fail::Locked { wrong: true }), "{kind:?}");
            assert_eq!(t.names(), [format!("safe{}", kind.ext())]);
            assert_eq!(std::fs::read_to_string(open(Some(word)).unwrap()).unwrap(), "hello");
        }
        assert!(refuses(Kind::Zip, "λέξη").is_some() && refuses(Kind::Seven, "λέξη").is_none());
    }

    #[test]
    fn a_broken_archive_or_a_stop_leaves_the_folder_as_it_was() {
        if !tools() {
            return;
        }
        let t = Scratch::new("broken");
        for name in ["a.zip", "a.7z", "a.tar.gz", "a.rar"] {
            std::fs::write(t.0.join(name), "this is no archive at all").unwrap();
            assert_eq!(extract(&t.0.join(name), None, &go(), &|_| {}), Err(Fail::Said(format!("“{name}” is damaged or isn't an archive"))));
            std::fs::remove_file(t.0.join(name)).unwrap();
        }
        std::fs::write(t.0.join("a.txt"), "hello").unwrap();
        let stopped = go();
        stopped.cancel();
        let out = reserve(&t.0, "a", Kind::Zip).unwrap();
        assert_eq!(compress(&[t.0.join("a.txt")], &out, None, &stopped, &|_| {}), Err(Fail::Stopped));
        let out = reserve(&t.0, "a", Kind::Tar).unwrap();
        assert!(matches!(compress(&[t.0.join("gone")], &out, None, &go(), &|_| {}), Err(Fail::Said(_))));
        assert_eq!(t.names(), ["a.txt"]);
    }
}
