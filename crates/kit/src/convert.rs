//! Turning a file into another format with the tools that are here, for Files and the notch.
//! Nothing here draws: [`convert`] blocks, so it is called away from the window.

use gtk::{gio, glib, prelude::*};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    Image,
    Vector,
    Video,
    Audio,
    Word,
    Sheet,
    Slides,
    Pdf,
    Text,
    Other,
}

/// What kind of file this is, from its content type and name. Folders are for the caller to leave out.
pub fn family(content_type: &str, name: &str) -> Family {
    let c = content_type;
    let ext = extension(name);
    if c == "inode/directory" {
        Family::Other
    } else if c == "application/pdf" {
        Family::Pdf
    } else if c.starts_with("image/svg+xml") {
        Family::Vector
    } else if c.starts_with("image/") {
        Family::Image
    } else if c.starts_with("video/") {
        Family::Video
    } else if c.starts_with("audio/") {
        Family::Audio
    } else if matches!(ext.as_str(), "doc" | "docx" | "odt" | "rtf") || c == "application/msword" || c == "application/rtf" || c.starts_with("application/vnd.openxmlformats-officedocument.wordprocessingml") || c.starts_with("application/vnd.oasis.opendocument.text") {
        Family::Word
    } else if matches!(ext.as_str(), "xlsx" | "xls" | "ods" | "csv" | "tsv") || c == "application/vnd.ms-excel" || c == "text/csv" || c == "text/tab-separated-values" || c.starts_with("application/vnd.openxmlformats-officedocument.spreadsheetml") || c.starts_with("application/vnd.oasis.opendocument.spreadsheet") {
        Family::Sheet
    } else if matches!(ext.as_str(), "pptx" | "ppt" | "odp") || c == "application/vnd.ms-powerpoint" || c.starts_with("application/vnd.openxmlformats-officedocument.presentationml") || c.starts_with("application/vnd.oasis.opendocument.presentation") || ext == "odg" {
        Family::Slides
    } else if ext == "txt" || reader(c, name).is_some() {
        Family::Text
    } else {
        Family::Other
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// What pandoc reads the file as, if it does.
fn reader(content_type: &str, name: &str) -> Option<&'static str> {
    Some(match extension(name).as_str() {
        "md" | "markdown" | "mkd" => "markdown",
        "html" | "htm" | "xhtml" => "html",
        "epub" => "epub",
        "rst" => "rst",
        "org" => "org",
        "tex" | "latex" => "latex",
        "fb2" => "fb2",
        "ipynb" => "ipynb",
        "opml" => "opml",
        "docx" => "docx",
        "odt" => "odt",
        "rtf" => "rtf",
        "txt" | "doc" => return None,
        _ => match content_type {
            "text/markdown" | "text/x-markdown" => "markdown",
            "text/html" | "application/xhtml+xml" => "html",
            "application/epub+zip" => "epub",
            "text/x-rst" => "rst",
            "text/org" | "text/x-org" => "org",
            "text/x-tex" => "latex",
            "application/x-fictionbook+xml" => "fb2",
            "application/x-ipynb+json" => "ipynb",
            "text/x-opml+xml" | "text/x-opml" => "opml",
            _ => return None,
        },
    })
}

/// "Word (DOCX)", "Word", "docx"
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Format {
    pub label: &'static str,
    pub short: &'static str,
    pub ext: &'static str,
}

const fn f(label: &'static str, short: &'static str, ext: &'static str) -> Format {
    Format { label, short, ext }
}

/// The formats a picture can be turned into.
const PICTURES: [Format; 7] = [f("PNG", "PNG", "png"), f("JPEG", "JPEG", "jpg"), f("WebP", "WebP", "webp"), f("AVIF", "AVIF", "avif"), f("JPEG XL", "JPEG XL", "jxl"), f("Icon (ICO)", "Icon", "ico"), PDF];
const PDF: Format = f("PDF", "PDF", "pdf");
const DOCX: Format = f("Word (DOCX)", "Word", "docx");
const ODT: Format = f("OpenDocument (ODT)", "ODT", "odt");
const EPUB: Format = f("E-book (EPUB)", "E-book", "epub");
const HTML: Format = f("Web page (HTML)", "Web page", "html");
const MARKDOWN: Format = f("Markdown", "Markdown", "md");
const TXT: Format = f("Plain text", "Text", "txt");
/// Made from a text, rather than from slides.
const DECK: Format = f("Slides (PPTX)", "Slides", "pptx");
const PPTX: Format = f("PowerPoint (PPTX)", "PowerPoint", "pptx");

fn has(bin: &str) -> bool {
    glib::find_program_in_path(bin).is_some()
}

/// What turns pictures into others, the better one first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Painter {
    Magick,
    Ffmpeg,
}

impl Painter {
    const ALL: [Painter; 2] = [Painter::Magick, Painter::Ffmpeg];

    fn bin(self) -> &'static str {
        match self {
            Painter::Magick => "magick",
            Painter::Ffmpeg => "ffmpeg",
        }
    }

    /// The formats of [`PICTURES`] it writes, from its own `list`. Both leave some out, by how
    /// they were built and which libraries are here.
    fn listed(self, list: &str) -> Vec<&'static str> {
        let lines: Vec<Vec<&str>> = list.lines().map(|l| l.split_whitespace().collect()).collect();
        let writes = |ext: &str| match self {
            // "JXL* JXL rw+ JPEG XL": its name, its module, and whether it reads and writes.
            Painter::Magick => lines.iter().any(|l| l.len() > 2 && l[0].trim_end_matches('*').eq_ignore_ascii_case(ext) && l[2].len() == 3 && l[2].as_bytes()[1] == b'w'),
            Painter::Ffmpeg => {
                let by: &[&str] = match ext {
                    "png" | "ico" => &["png"],
                    "jpg" => &["mjpeg"],
                    "webp" => &["libwebp", "libwebp_anim"],
                    "avif" => &["libaom-av1", "librav1e", "libsvtav1"],
                    "jxl" => &["libjxl"],
                    _ => &[],
                };
                lines.iter().any(|l| l.len() > 1 && by.contains(&l[1]))
            }
        };
        PICTURES.iter().map(|p| p.ext).filter(|ext| writes(ext)).collect()
    }

    fn ask(self) -> Option<Vec<&'static str>> {
        let args: &[&str] = match self {
            Painter::Magick => &["-list", "format"],
            Painter::Ffmpeg => &["-hide_banner", "-encoders"],
        };
        Some(self.listed(&said(self.bin(), args)?)).filter(|l| !l.is_empty())
    }

    /// Whether it writes `ext`. Until it has said so itself, what it does nearly everywhere.
    fn writes(self, ext: &str, said: Option<&[&str]>) -> bool {
        said.map_or(self == Painter::Magick || ext != "pdf", |s| s.contains(&ext))
    }
}

/// What a tool prints when asked about itself.
fn said(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

static SAID: OnceLock<[Option<Vec<&'static str>>; 2]> = OnceLock::new();
/// Whether ffmpeg has libx264. A plain Fedora's has not, and its libopenh264 is an empty stub.
static X264: OnceLock<bool> = OnceLock::new();

fn x264() -> bool {
    *X264.get_or_init(|| said("ffmpeg", &["-hide_banner", "-encoders"]).is_none_or(|list| list.split_whitespace().any(|w| w == "libx264")))
}

/// Asks the tools once, away from the window, what they write: the menu that offers it can't wait.
pub fn learn() {
    std::thread::spawn(|| {
        SAID.get_or_init(|| Painter::ALL.map(Painter::ask));
        x264();
    });
}

/// What makes a picture of format `ext` here.
fn painter(ext: &str) -> Option<Painter> {
    let said = |p: Painter| SAID.get().and_then(|s| s[p as usize].as_deref());
    Painter::ALL.into_iter().find(|p| p.writes(ext, said(*p)) && has(p.bin()))
}

/// The command that turns the picture `src` into `out`, of format `ext`.
fn paint(with: Painter, src: &Path, out: &Path, ext: &str) -> Command {
    // A moving GIF to a still format: its first frame, not a numbered file per frame.
    let still = !matches!(ext, "gif" | "webp" | "avif" | "pdf");
    let mut a = Command::new(with.bin());
    match with {
        Painter::Magick => {
            let mut from = src.as_os_str().to_os_string();
            if still {
                from.push("[0]");
            }
            a.arg(from).arg("-auto-orient");
            match ext {
                "jpg" => a.args(["-background", "white", "-flatten", "-quality", "90"]),
                "webp" | "avif" | "jxl" => a.args(["-quality", "85"]),
                "ico" => a.args(["-resize", "256x256>", "-define", "icon:auto-resize=256,128,64,48,32,16"]),
                _ => &mut a,
            };
        }
        Painter::Ffmpeg => {
            a.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(src);
            if still {
                a.args(["-frames:v", "1"]);
            }
            if ext == "ico" {
                // An icon is 256 px at most, and only as PNG does every size come out right.
                a.args(["-vf", "scale=w='max(1,iw*min(1,256/max(iw,ih)))':h='max(1,ih*min(1,256/max(iw,ih)))'", "-c:v", "png", "-pix_fmt", "rgba"]);
            }
        }
    }
    a.arg(out);
    a
}

/// The dots per inch an SVG is drawn at: 96 is its own size, and a small one is drawn larger,
/// until its longer side has some 1600 px.
fn density(src: &Path) -> u32 {
    let size = Command::new("magick").args(["identify", "-format", "%w %h\n"]).arg(src).stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
    let longest = size.and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().take(2).filter_map(|n| n.parse::<f64>().ok()).reduce(f64::max));
    longest.filter(|l| *l > 0.0).map_or(288, |l| (96.0 * (1600.0 / l).clamp(1.0, 128.0)).round() as u32)
}

/// How an MP4 is encoded: H.264, or AV1 where ffmpeg can't write that. `smaller` trades quality
/// for size.
pub fn mp4_args(smaller: bool) -> &'static [&'static str] {
    mp4_with(x264(), smaller)
}

fn mp4_with(x264: bool, smaller: bool) -> &'static [&'static str] {
    match (x264, smaller) {
        (true, false) => &["-c:v", "libx264", "-preset", "medium", "-crf", "22", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"],
        (true, true) => &["-c:v", "libx264", "-preset", "slow", "-crf", "28", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart"],
        (false, false) => &["-c:v", "libsvtav1", "-crf", "34", "-preset", "8", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"],
        (false, true) => &["-c:v", "libsvtav1", "-crf", "42", "-preset", "8", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart"],
    }
}

/// Everything one file can become with what is here, the format it is in included.
fn offers(content_type: &str, name: &str) -> Vec<Format> {
    let office = has("soffice");
    let pandoc = has("pandoc");
    let when = |yes: bool, all: &[Format]| if yes { all.to_vec() } else { Vec::new() };
    match family(content_type, name) {
        Family::Image => PICTURES.into_iter().filter(|p| painter(p.ext).is_some()).collect(),
        Family::Vector => when(has("magick"), &[PICTURES[0], PICTURES[1], PICTURES[2], PDF]),
        Family::Video => {
            let mp4 = if X264.get().copied().unwrap_or(true) { f("MP4 (H.264)", "MP4", "mp4") } else { f("MP4 (AV1)", "MP4", "mp4") };
            when(has("ffmpeg"), &[mp4, f("WebM (VP9)", "WebM", "webm"), f("MKV (AV1)", "MKV", "mkv"), f("GIF", "GIF", "gif"), f("MP3 (audio only)", "MP3", "mp3")])
        }
        Family::Audio => when(has("ffmpeg"), &[f("MP3", "MP3", "mp3"), f("Opus", "Opus", "opus"), f("FLAC", "FLAC", "flac"), f("WAV", "WAV", "wav"), f("M4A (AAC)", "M4A", "m4a")]),
        Family::Word => {
            let mut all = when(office, &[PDF, DOCX, ODT]);
            if pandoc && matches!(reader(content_type, name), Some("docx" | "odt" | "rtf")) {
                all.extend([EPUB, HTML, MARKDOWN]);
            }
            all.extend(when(office, &[TXT]));
            all
        }
        Family::Sheet => when(office, &[PDF, f("Excel (XLSX)", "Excel", "xlsx"), f("OpenDocument (ODS)", "ODS", "ods"), f("CSV", "CSV", "csv")]),
        // A drawing is laid out like slides, but only goes out as a page.
        Family::Slides if extension(name) == "odg" => when(office, &[PDF]),
        Family::Slides => when(office, &[PDF, PPTX, f("OpenDocument (ODP)", "ODP", "odp")]),
        Family::Pdf => {
            let mut all = when(has("pdftoppm"), &[f("PNG pages", "PNG", "png"), f("JPEG pages", "JPEG", "jpg")]);
            all.extend(when(office, &[DOCX]));
            all.extend(when(has("pdftotext"), &[TXT]));
            all
        }
        // A .txt file is not Markdown: it is only laid out as a page.
        Family::Text => match reader(content_type, name) {
            None => when(office, &[PDF, DOCX, ODT]),
            Some(from) => {
                let mut all = when(pandoc && office, &[PDF]);
                all.extend(when(pandoc, &[DOCX, EPUB, HTML, ODT]));
                all.extend(when(pandoc && from == "markdown", &[DECK]));
                all.extend(when(pandoc, &[MARKDOWN, TXT]));
                all
            }
        },
        Family::Other => Vec::new(),
    }
}

/// What all of these (content type, name) can become here, best first: the formats every one of
/// them shares.
pub fn targets(files: &[(String, String)]) -> Vec<Format> {
    let mut each = files.iter().map(|(c, n)| offers(c, n));
    let mut all = each.next().unwrap_or_default();
    // A folder of pages is not one picture, for all that both are PNG.
    let kind = |f: &Format| (f.ext, f.label.ends_with("pages"));
    for theirs in each {
        all.retain(|f| theirs.iter().any(|t| kind(t) == kind(f)));
    }
    // The format they are all in already isn't offered: that would only make a copy.
    all.retain(|f| !files.iter().all(|(_, n)| same_format(n, f.ext)));
    all
}

fn content_type(path: &Path) -> Option<String> {
    let info = gio::File::for_path(path).query_info("standard::type,standard::fast-content-type", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>).ok()?;
    if info.file_type() == gio::FileType::Directory {
        return Some("inode/directory".into());
    }
    Some(info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default())
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// [`targets`] for paths: asks for each one's fast content type. A folder among them gives none.
pub fn targets_of(paths: &[PathBuf]) -> Vec<Format> {
    let Some(files) = paths.iter().map(|p| Some((content_type(p)?, file_name(p)))).collect::<Option<Vec<_>>>() else { return Vec::new() };
    targets(&files)
}

/// Whether the file `name` is already in the format `ext` names (`.jpeg` is `jpg`).
fn same_format(name: &str, ext: &str) -> bool {
    let canon = |e: &str| match e {
        "jpeg" | "jpe" | "jfif" => "jpg".to_string(),
        "htm" => "html".to_string(),
        "markdown" | "mkd" => "md".to_string(),
        e => e.to_string(),
    };
    canon(&extension(name)) == canon(ext)
}

/// Also true for a symlink whose target is gone.
pub fn exists(f: &gio::File, cancel: Option<&gio::Cancellable>) -> bool {
    f.query_info("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, cancel).is_ok()
}

pub fn split_ext(name: &str) -> (String, String) {
    for multi in [".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2"] {
        if name.len() > multi.len() && name.to_lowercase().ends_with(multi) {
            let at = name.len() - multi.len();
            return (name[..at].to_string(), name[at..].to_string());
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

/// `wanted` in `dir`, or its first numbered name that is free.
pub fn unique(dir: &gio::File, wanted: impl AsRef<OsStr>) -> gio::File {
    let wanted = wanted.as_ref();
    let first = dir.child(Path::new(wanted));
    if !exists(&first, None) {
        return first;
    }
    let (stem, ext) = if let Some(text) = wanted.to_str() {
        let (stem, ext) = split_ext(text);
        (OsString::from(stem), OsString::from(ext))
    } else {
        let path = Path::new(wanted);
        let mut ext = OsString::new();
        if let Some(e) = path.extension() {
            ext.push(".");
            ext.push(e);
        }
        (path.file_stem().unwrap_or(wanted).to_os_string(), ext)
    };
    for n in 2..10_000 {
        let mut candidate = stem.clone();
        candidate.push(format!(" ({n})"));
        candidate.push(&ext);
        let candidate = dir.child(Path::new(&candidate));
        if !exists(&candidate, None) {
            return candidate;
        }
    }
    first
}

/// [`unique`], and taken at once with an empty file: of two jobs that want one name, the second
/// gets the next. The file is the caller's to fill, or to remove when nothing comes of it.
pub fn claim(dir: &Path, wanted: impl AsRef<OsStr>) -> std::io::Result<PathBuf> {
    claim_as(dir, wanted.as_ref(), |path| std::fs::OpenOptions::new().write(true).create_new(true).open(path).map(drop))
}

fn claim_as(dir: &Path, wanted: &OsStr, make: impl Fn(&Path) -> std::io::Result<()>) -> std::io::Result<PathBuf> {
    let folder = gio::File::for_path(dir);
    for _ in 0..100 {
        let path = unique(&folder, wanted).path().ok_or_else(|| std::io::Error::other("no such folder"))?;
        match make(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// Takes out of pandoc's document all that would have a writer open a file or an address: raw
/// markup, slide backgrounds, and pictures other than those that came inside the source (in
/// `media`, or written out in the link itself).
fn defang(v: &mut serde_json::Value, media: &str) {
    use serde_json::{Value, json};
    match v {
        Value::Object(o) => match o.get("t").and_then(Value::as_str) {
            Some("RawBlock") => *v = json!({"t": "Plain", "c": []}),
            Some("RawInline") => *v = json!({"t": "Str", "c": ""}),
            Some("Image") if !o["c"][2][0].as_str().is_some_and(|u| u.starts_with("data:") || u.starts_with(media) && !u.contains("..")) => {
                let mut alt = o["c"][1].take();
                defang(&mut alt, media);
                *v = json!({"t": "Span", "c": [["", [], []], alt]});
            }
            _ => o.values_mut().for_each(|v| defang(v, media)),
        },
        Value::Array(a) => {
            // An element's attributes: its id, classes, and pairs.
            if a.len() == 3 && a[0].is_string() && a[1].is_array() && let Some(pairs) = a[2].as_array_mut() {
                pairs.retain(|p| !p[0].as_str().is_some_and(|k| k.contains("background")));
            }
            a.iter_mut().for_each(|v| defang(v, media));
        }
        _ => {}
    }
}

/// One conversion under way: what its tools are told and what they tell.
struct Job<'a> {
    name: String,
    cancel: &'a gio::Cancellable,
    progress: &'a dyn Fn(f64),
    started: Instant,
}

impl Job<'_> {
    fn failed(&self) -> String {
        format!("Couldn't convert “{}”", self.name)
    }

    /// Runs a tool to its end, in a process group of its own so that cancelling takes what it
    /// started along. With `length` (seconds), it is ffmpeg saying how far it is on its output;
    /// other tools say nothing, and the progress creeps with time.
    fn run(&self, mut cmd: Command, length: Option<f64>) -> Result<(), String> {
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        if self.cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        cmd.stdin(Stdio::null()).stdout(if length.is_some() { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::piped()).process_group(0);
        let program = cmd.get_program().to_string_lossy().into_owned();
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start {program}: {e}"))?;
        let lines = |stream: Box<dyn std::io::Read + Send>| std::io::BufReader::new(stream).split(b'\n').map_while(Result::ok).map(|l| String::from_utf8_lossy(&l).trim().to_string());
        // Both read while it runs: a full pipe would stop the tool for good.
        let complaint = child.stderr.take().map(|e| std::thread::spawn(move || lines(Box::new(e)).filter(|l| !l.is_empty()).last()));
        let reached = Arc::new(AtomicU64::new(0));
        let told = child.stdout.take().map(|o| {
            let reached = reached.clone();
            std::thread::spawn(move || {
                for line in lines(Box::new(o)) {
                    if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<u64>().ok()) {
                        reached.store(us, Ordering::Relaxed);
                    }
                }
            })
        });
        let group = -(child.id() as libc::pid_t);
        // SAFETY: kill takes plain numbers; this is the group made above for this child alone.
        let kill = |signal| unsafe { libc::kill(group, signal) };
        let status = loop {
            if self.cancel.is_cancelled() {
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => break None,
            }
            (self.progress)(match length {
                Some(all) => (reached.load(Ordering::Relaxed) as f64 / 1e6 / all).clamp(0.0, 0.99),
                None => 0.9 * (1.0 - (-self.started.elapsed().as_secs_f64() / 8.0).exp()),
            });
            std::thread::sleep(Duration::from_millis(60));
        };
        // Whatever of the group is still there goes, before the folder it writes in does.
        kill(libc::SIGKILL);
        let _ = child.wait();
        let gone = Instant::now();
        while kill(0) == 0 && gone.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let last = complaint.and_then(|c| c.join().ok()).flatten();
        if let Some(t) = told {
            let _ = t.join();
        }
        match status {
            _ if self.cancel.is_cancelled() => Err("Cancelled".into()),
            Some(s) if s.success() => Ok(()),
            _ => {
                // Its own words help whoever looks into it, but say little on a card.
                let last = last.unwrap_or_default();
                eprintln!("alkyon: {program}: {last}");
                Err(if last.contains("No space left") { "The disk is full".into() } else { self.failed() })
            }
        }
    }

    /// LibreOffice turns `src` into `to` inside `stage`, and says nothing reliable when it can't.
    fn office(&self, src: &Path, infilter: Option<&str>, to: &str, stage: &Path) -> Result<PathBuf, String> {
        // A profile of its own: an open LibreOffice, or a second conversion, would swallow the job.
        let profile = tempfile::Builder::new().prefix("alkyon-office-").tempdir().map_err(|_| self.failed())?;
        let out = stage.join("office");
        std::fs::create_dir(&out).map_err(|_| self.failed())?;
        let mut cmd = Command::new("soffice");
        cmd.arg(format!("-env:UserInstallation={}", gio::File::for_path(profile.path()).uri())).args(["--headless", "--norestore"]).env("SAL_USE_VCLPLUGIN", "svp");
        if let Some(filter) = infilter {
            cmd.arg(format!("--infilter={filter}"));
        }
        cmd.args(["--convert-to", to, "--outdir"]).arg(&out).arg(src);
        // Stopped half way, it would leave its lock beside the file.
        let mut lock = OsString::from(".~lock.");
        lock.push(src.file_name().unwrap_or_default());
        lock.push("#");
        let lock = src.with_file_name(lock);
        let locked = lock.exists();
        self.run(cmd, None).inspect_err(|_| {
            if !locked {
                let _ = std::fs::remove_file(&lock);
            }
        })?;
        std::fs::read_dir(&out).ok().and_then(|mut d| d.next()?.ok()).map(|e| e.path()).ok_or_else(|| self.failed())
    }

    /// pandoc reads `src` as `from` and writes `out`, of format `ext`.
    fn pandoc(&self, src: &Path, from: &str, ext: &str, out: &Path, stage: &Path) -> Result<(), String> {
        let to = match ext {
            "md" => "markdown",
            "txt" => "plain",
            e => e,
        };
        // A page or a book someone sent must not pull in other files, or reach the network. What
        // one writes oneself may take its own pictures along.
        let trusted = matches!(from, "markdown" | "rst" | "org" | "latex");
        // Fedora's pandoc keeps the parts of a DOCX, ODT or EPUB in files, which the sandbox won't
        // let it read. So it only reads inside one, and what it read is cleaned before writing.
        let aside = !trusted && matches!(ext, "docx" | "odt" | "epub");
        let read = stage.join("read.json");
        if aside {
            let media = stage.join("media");
            let mut cmd = Command::new("pandoc");
            cmd.args(["--sandbox", "-f", from, "-t", "json"]).arg(format!("--extract-media={}", media.to_string_lossy())).arg("-o").arg(&read).arg(src);
            self.run(cmd, None)?;
            let mut doc: serde_json::Value = std::fs::read(&read).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| self.failed())?;
            if let Some(meta) = doc.get_mut("meta").and_then(|m| m.as_object_mut()) {
                // Others name files for the writer to take in: a cover, a style sheet.
                meta.retain(|k, _| matches!(k.as_str(), "title" | "subtitle" | "author" | "date" | "lang" | "abstract"));
            }
            defang(&mut doc, &format!("{}/", media.to_string_lossy()));
            std::fs::write(&read, doc.to_string()).map_err(|_| self.failed())?;
        }
        let mut cmd = Command::new("pandoc");
        if !trusted && !aside {
            cmd.arg("--sandbox");
        }
        if let Some(dir) = if aside { Some(stage) } else { src.parent() } {
            cmd.current_dir(dir);
        }
        cmd.args(["-f", if aside { "json" } else { from }, "-t", to]);
        if matches!(ext, "epub" | "html") {
            // Only asked for when the document has none of its own.
            let stem = src.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let meta = stage.join("meta.json");
            let key = if ext == "epub" { "title" } else { "pagetitle" };
            std::fs::write(&meta, serde_json::json!({ key: stem }).to_string()).map_err(|_| self.failed())?;
            cmd.arg("--metadata-file").arg(meta);
        }
        if matches!(ext, "html" | "md") {
            cmd.arg("-s");
        }
        // A document's or a book's pictures live inside it: the page carries them too.
        if ext == "html" && matches!(from, "docx" | "odt" | "epub" | "fb2") {
            cmd.arg("--embed-resources");
        }
        cmd.arg("-o").arg(out).arg(if aside { &read } else { src });
        self.run(cmd, None)
    }

    /// Makes `ext` of `src` somewhere in `stage`, and says where.
    fn make(&self, src: &Path, content_type: &str, ext: &str, stage: &Path) -> Result<PathBuf, String> {
        let family = family(content_type, &self.name);
        let out = stage.join(format!("out.{ext}"));
        match family {
            Family::Image => {
                let with = painter(ext).ok_or_else(|| self.failed())?;
                self.run(paint(with, src, &out, ext), None)?;
            }
            Family::Vector => {
                let mut cmd = Command::new("magick");
                cmd.args(["-background", if ext == "jpg" { "white" } else { "none" }, "-density", &density(src).to_string()]).arg(src);
                match ext {
                    "jpg" => cmd.args(["-flatten", "-quality", "90"]),
                    "webp" => cmd.args(["-quality", "85"]),
                    _ => &mut cmd,
                };
                cmd.arg(&out);
                self.run(cmd, None)?;
            }
            Family::Video | Family::Audio => {
                let probe = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(src).stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
                let length = probe.and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<f64>().ok()).filter(|l| *l > 0.0);
                let mut cmd = Command::new("ffmpeg");
                cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
                if length.is_some() {
                    cmd.args(["-progress", "pipe:1"]);
                }
                cmd.arg("-i").arg(src);
                cmd.args(match ext {
                    // Both sides even, as 4:2:0 needs.
                    "mp4" => &["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"] as &[&str],
                    "webm" => &["-c:v", "libvpx-vp9", "-crf", "32", "-b:v", "0", "-row-mt", "1", "-c:a", "libopus", "-b:a", "128k"],
                    "mkv" => &["-c:v", "libsvtav1", "-crf", "34", "-preset", "8", "-c:a", "libopus", "-b:a", "128k"],
                    "gif" => &["-vf", "fps=15,scale='min(720,iw)':-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer", "-loop", "0"],
                    "mp3" => &["-vn", "-c:a", "libmp3lame", "-q:a", "2"],
                    "opus" => &["-vn", "-c:a", "libopus", "-b:a", "128k"],
                    "flac" => &["-vn", "-c:a", "flac"],
                    "wav" => &["-vn", "-c:a", "pcm_s16le"],
                    "m4a" => &["-vn", "-c:a", "aac", "-b:a", "192k"],
                    _ => &[],
                });
                if ext == "mp4" {
                    cmd.args(mp4_args(false));
                }
                cmd.arg(&out);
                self.run(cmd, length)?;
            }
            Family::Pdf if matches!(ext, "png" | "jpg") => {
                let pages = stage.join("pages");
                std::fs::create_dir(&pages).map_err(|_| self.failed())?;
                let mut cmd = Command::new("pdftoppm");
                cmd.args([if ext == "jpg" { "-jpeg" } else { "-png" }, "-r", "150"]).arg(src).arg(pages.join("page"));
                self.run(cmd, None)?;
                return Ok(pages);
            }
            Family::Pdf if ext == "txt" => {
                let mut cmd = Command::new("pdftotext");
                cmd.arg("-layout").arg(src).arg(&out);
                self.run(cmd, None)?;
            }
            Family::Pdf => return self.office(src, Some("writer_pdf_import"), "docx:MS Word 2007 XML", stage),
            Family::Word if matches!(ext, "epub" | "html" | "md") => {
                let from = reader(content_type, &self.name).ok_or_else(|| self.failed())?;
                self.pandoc(src, from, ext, &out, stage)?;
            }
            Family::Word | Family::Sheet | Family::Slides => {
                // Comma or tab, quotes, UTF-8, from the first line.
                let infilter = match extension(&self.name).as_str() {
                    "csv" => Some("Text - txt - csv (StarCalc):44,34,76,1"),
                    "tsv" => Some("Text - txt - csv (StarCalc):9,34,76,1"),
                    _ => None,
                };
                let to = match ext {
                    "docx" => "docx:MS Word 2007 XML",
                    "txt" => "txt:Text (encoded):UTF8",
                    "csv" => "csv:Text - txt - csv (StarCalc):44,34,76",
                    e => e,
                };
                return self.office(src, infilter, to, stage);
            }
            Family::Text => match reader(content_type, &self.name) {
                None => {
                    let to = if ext == "docx" { "docx:MS Word 2007 XML" } else { ext };
                    return self.office(src, Some("Text (encoded):UTF8"), to, stage);
                }
                Some(from) if ext == "pdf" => {
                    let page = stage.join("page.docx");
                    self.pandoc(src, from, "docx", &page, stage)?;
                    return self.office(&page, None, "pdf", stage);
                }
                Some(from) => self.pandoc(src, from, ext, &out, stage)?,
            },
            Family::Other => return Err(self.failed()),
        }
        Ok(out)
    }
}

/// Converts `src` to `ext` beside it, under a name that is free. Blocks. `progress` gets
/// 0.0..=1.0. Returns the new file, or the new folder for PDF pages. An error is one plain
/// sentence ("Cancelled" when `cancel` stopped it).
pub fn convert(src: &Path, ext: &str, cancel: &gio::Cancellable, progress: &dyn Fn(f64)) -> Result<PathBuf, String> {
    // Absolute, so that no name is ever read as an option.
    let src = std::path::absolute(src).map_err(|e| e.to_string())?;
    let job = Job { name: file_name(&src), cancel, progress, started: Instant::now() };
    let gone = || format!("“{}” is no longer there", job.name);
    let content_type = content_type(&src).filter(|_| src.is_file()).ok_or_else(gone)?;
    if !offers(&content_type, &job.name).iter().any(|f| f.ext == ext) {
        return Err(format!("Can't convert “{}” to {}", job.name, ext.to_uppercase()));
    }
    let (Some(dir), Some(stem)) = (src.parent(), src.file_stem()) else { return Err(job.failed()) };
    // Everything is made aside, and goes with this folder when it comes to nothing.
    let stage = tempfile::Builder::new().prefix(".alkyon-convert-").tempdir_in(dir).map_err(|_| format!("Couldn't write beside “{}”", job.name))?;
    progress(0.0);
    let made = job.make(&src, &content_type, ext, stage.path())?;
    if cancel.is_cancelled() {
        return Err("Cancelled".into());
    }
    let pages = made.is_dir();
    let filled = |p: &Path| p.metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    let whole = if pages { std::fs::read_dir(&made).is_ok_and(|d| d.map_while(Result::ok).map(|e| filled(&e.path())).reduce(|a, b| a && b) == Some(true)) } else { filled(&made) };
    if !whole {
        return Err(job.failed());
    }
    let mut wanted = stem.to_os_string();
    let out = if pages {
        wanted.push(" pages");
        claim_as(dir, &wanted, |p| std::fs::create_dir(p))
    } else {
        wanted.push(format!(".{ext}"));
        claim(dir, &wanted)
    };
    let out = out.map_err(|_| job.failed())?;
    if std::fs::rename(&made, &out).is_err() {
        let _ = if pages { std::fs::remove_dir(&out) } else { std::fs::remove_file(&out) };
        return Err(job.failed());
    }
    progress(1.0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        path
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        all.sort();
        all
    }

    fn tool(argv: &[&str]) {
        let out = Command::new(argv[0]).args(&argv[1..]).output().unwrap();
        assert!(out.status.success(), "{argv:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn missing(tools: &[&str]) -> bool {
        let gone = tools.iter().any(|t| !has(t));
        if gone {
            eprintln!("skipped, not all here: {tools:?}");
        }
        gone
    }

    /// Converts, checks the progress and that only the new file was added, and says what was made.
    fn made(src: &Path, ext: &str) -> PathBuf {
        let folder = src.parent().unwrap();
        let before = names(folder);
        let seen = std::cell::RefCell::new(Vec::new());
        let out = convert(src, ext, &gio::Cancellable::new(), &|p| seen.borrow_mut().push(p)).unwrap_or_else(|e| panic!("{} to {ext}: {e}", src.display()));
        let seen = seen.into_inner();
        assert!(seen.iter().all(|p| (0.0..=1.0).contains(p)) && seen.last() == Some(&1.0), "{seen:?}");
        let mut after = before;
        after.push(file_name(&out));
        after.sort();
        assert_eq!(names(folder), after, "{} to {ext}", src.display());
        if out.is_file() {
            assert!(out.metadata().unwrap().len() > 0);
        }
        eprintln!("{} -> {}", file_name(src), file_name(&out));
        out
    }

    fn starts(path: &Path, magic: &str) {
        let body = std::fs::read(path).unwrap();
        assert!(body.starts_with(magic.as_bytes()), "{}: {:?}", path.display(), &body[..body.len().min(16)]);
    }

    fn pairs(files: &[&str]) -> Vec<(String, String)> {
        files.iter().map(|n| (gio::content_type_guess(Some(n), None::<&[u8]>).0.to_string(), n.to_string())).collect()
    }

    fn exts(files: &[&str]) -> Vec<&'static str> {
        targets(&pairs(files)).iter().map(|f| f.ext).collect()
    }

    #[test]
    fn a_file_is_not_offered_its_own_format() {
        assert!(same_format("photo.JPEG", "jpg"));
        assert!(same_format("clip.mkv", "mkv"));
        assert!(same_format("page.htm", "html"));
        assert!(!same_format("photo.png", "jpg"));
        assert!(!same_format("README", "png"));
    }

    #[test]
    fn families_come_from_the_type_or_the_name() {
        for (c, n, f) in [("image/png", "a.png", Family::Image), ("image/svg+xml", "a.svg", Family::Vector), ("text/plain", "a.txt", Family::Text), ("text/plain", "a.md", Family::Text), ("text/plain", "a.rs", Family::Other), ("text/csv", "a.csv", Family::Sheet), ("application/zip", "a.docx", Family::Word), ("application/zip", "a.zip", Family::Other), ("application/pdf", "a", Family::Pdf), ("inode/directory", "notes.md", Family::Other), ("application/vnd.ms-powerpoint", "a", Family::Slides)] {
            assert_eq!(family(c, n), f, "{c} {n}");
        }
    }

    #[test]
    fn several_files_share_what_each_can_become() {
        if missing(&["magick", "soffice", "ffmpeg", "pandoc", "pdftoppm"]) {
            return;
        }
        assert_eq!(exts(&["a.png", "b.docx"]), ["pdf"]);
        assert!(exts(&["a.png"]).starts_with(&["jpg"]) && exts(&["a.png", "b.jpg"]).starts_with(&["png", "jpg"]), "{:?}", exts(&["a.png", "b.jpg"]));
        assert_eq!(exts(&["a.mp4", "b.mp3"]), ["mp3"]);
        assert_eq!(exts(&["a.docx", "b.pdf"]), ["docx", "txt"]);
        assert!(exts(&["a.pdf", "b.png"]).is_empty(), "pages are not a picture");
        assert!(exts(&["a.mp3", "b.png"]).is_empty() && exts(&["a.zip"]).is_empty() && exts(&[]).is_empty());
        assert!(exts(&["a.md"]).contains(&"pptx") && !exts(&["a.html"]).contains(&"pptx"));
        assert_eq!(exts(&["a.txt"]), ["pdf", "docx", "odt"]);
        assert_eq!(exts(&["a.doc"]), ["pdf", "docx", "odt", "txt"]);
        let t = dir();
        std::fs::create_dir(t.path().join("folder.png")).unwrap();
        let png = write(t.path(), "a.png", "x");
        assert!(targets_of(&[png.clone(), t.path().join("folder.png")]).is_empty() && targets_of(&[png.clone(), t.path().join("gone.png")]).is_empty());
        assert!(!targets_of(&[png]).is_empty());
    }

    #[test]
    fn only_formats_a_tool_writes_are_offered() {
        let magick = "   Format  Module    Mode  Description\n----\n     AVIF  HEIC      r--   AV1 Image File Format\n      ICO* ICON      rw+   Microsoft icon\n      JPG* JPEG      rw-   Joint Photographic\n      PDF  PDF       rw+   Portable Document Format\n      PNG* PNG       rw-   Portable Network Graphics\n";
        assert_eq!(Painter::Magick.listed(magick), ["png", "jpg", "ico", "pdf"]);
        let ffmpeg = "Encoders:\n V..... = Video\n ------\n VFS..D mjpeg                MJPEG (Motion JPEG)\n VF...D png                  PNG (Portable Network Graphics) image\n V....D libwebp              libwebp WebP image (codec webp)\n V....D av1_nvenc            NVIDIA NVENC av1 encoder (codec av1)\n";
        assert_eq!(Painter::Ffmpeg.listed(ffmpeg), ["png", "jpg", "webp", "ico"]);
        // Before they've been asked, and once they have.
        assert!(Painter::Magick.writes("pdf", None) && Painter::Ffmpeg.writes("jxl", None) && !Painter::Ffmpeg.writes("pdf", None));
        assert!(!Painter::Magick.writes("jxl", Some(&["png"])));
    }

    /// With the tools that are here: each alone turns pictures into all it says it can.
    #[test]
    fn each_tool_alone_turns_pictures_into_what_is_offered() {
        let t = dir();
        let dir = t.path();
        let ran = |mut c: Command| c.output().unwrap();
        for with in Painter::ALL.into_iter().filter(|p| has(p.bin())) {
            // ffmpeg draws what they start from, or magick without it.
            for (name, draw) in [("moving.gif", "testsrc=d=1:r=4:s=64x64"), ("tall.png", "testsrc=d=1:r=1:s=300x901")] {
                let src = dir.join(name);
                let mut c = Command::new(if has("ffmpeg") { "ffmpeg" } else { "magick" });
                if has("ffmpeg") {
                    c.args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", draw]).arg(&src);
                } else {
                    c.args(["-size", "300x901", "xc:red", "xc:blue"]).arg(&src);
                }
                if !ran(c).status.success() {
                    continue;
                }
                for ext in with.ask().unwrap_or_default() {
                    let into = dir.join("out");
                    std::fs::create_dir(&into).unwrap();
                    let out = into.join(format!("out.{ext}"));
                    std::fs::write(&out, "").unwrap();
                    let r = ran(paint(with, &src, &out, ext));
                    assert!(r.status.success(), "{with:?} {name} {ext}: {}", String::from_utf8_lossy(&r.stderr));
                    assert_eq!(std::fs::read_dir(&into).unwrap().count(), 1, "{with:?} {name} {ext}: a file per frame");
                    assert!(out.metadata().unwrap().len() > 0, "{with:?} {name} {ext}");
                    if with == Painter::Ffmpeg && ext == "ico" {
                        let b = std::fs::read(&out).unwrap();
                        assert_eq!((b[6], b[7]), if name == "tall.png" { (85, 0) } else { (64, 64) }, "0 is 256");
                    }
                    std::fs::remove_dir_all(&into).unwrap();
                }
            }
        }
    }

    #[test]
    fn pictures_and_drawings() {
        if missing(&["magick"]) {
            return;
        }
        let t = dir();
        let png = t.path().join("-μια φωτό #1 100%.png");
        tool(&["magick", "-size", "33x21", "xc:red", png.to_str().unwrap()]);
        assert!(std::fs::read(made(&png, "jpg")).unwrap().starts_with(&[0xff, 0xd8]));
        starts(&made(&png, "pdf"), "%PDF");
        write(t.path(), "-μια φωτό #1 100%.webp", "mine");
        assert_eq!(file_name(&made(&png, "webp")), "-μια φωτό #1 100% (2).webp");
        assert_eq!(std::fs::read_to_string(t.path().join("-μια φωτό #1 100%.webp")).unwrap(), "mine");
        let svg = write(t.path(), "icon.svg", r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="6" fill="blue"/></svg>"#);
        for ext in ["png", "jpg", "webp", "pdf"] {
            let out = made(&svg, ext);
            if ext == "png" {
                let size = said("magick", &["identify", "-format", "%w %h %[opaque]", out.to_str().unwrap()]).unwrap();
                assert_eq!(size, "1600 1600 False");
            }
        }
    }

    #[test]
    fn video_and_sound() {
        if missing(&["ffmpeg", "ffprobe"]) {
            return;
        }
        let t = dir();
        let clip = t.path().join("-κλιπ one.mov");
        tool(&["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc=d=1:r=10:s=65x49", "-f", "lavfi", "-i", "sine=d=1", "-c:v", "mpeg4", "-c:a", "aac", clip.to_str().unwrap()]);
        for ext in ["mp4", "webm", "mkv", "gif", "mp3"] {
            made(&clip, ext);
        }
        let sound = made(&clip, "mp3");
        for ext in ["opus", "flac", "wav", "m4a"] {
            made(&sound, ext);
        }
        // What a ffmpeg without libx264 is told.
        for smaller in [false, true] {
            let mut a = vec!["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", clip.to_str().unwrap(), "-vf", "scale=64:48"];
            a.extend(mp4_with(false, smaller));
            let out = t.path().join(format!("av1-{smaller}.mp4"));
            a.push(out.to_str().unwrap());
            tool(&a);
        }
    }

    #[test]
    fn documents_sheets_and_slides() {
        if missing(&["soffice", "pandoc", "pdftoppm", "pdftotext"]) {
            return;
        }
        let t = dir();
        let md = write(t.path(), "-Σημειώσεις for me.md", "# Καλημέρα\n\nA note[^1].\n\n## Δύο\n\n- one\n- two\n\n[^1]: Foot.\n");
        let docx = made(&md, "docx");
        for ext in ["pdf", "epub", "html", "odt", "pptx", "txt"] {
            let out = made(&md, ext);
            if ext == "html" {
                let page = std::fs::read_to_string(&out).unwrap();
                assert!(page.contains("<title>-Σημειώσεις for me</title>") && !page.contains("class=\"title\""));
            }
        }
        for ext in ["pdf", "odt", "epub", "html", "md", "txt"] {
            let out = made(&docx, ext);
            if matches!(ext, "txt" | "md" | "html") {
                assert!(std::fs::read_to_string(&out).unwrap().contains("Καλημέρα"), "{ext}");
            }
        }
        let odt = made(&docx, "odt");
        made(&odt, "docx");
        let html = made(&docx, "html");
        for ext in ["pdf", "docx", "md"] {
            made(&html, ext);
        }
        made(&made(&docx, "epub"), "md");

        let plain = write(t.path(), "plain.txt", "# not a heading, Ωραία\n");
        for ext in ["pdf", "docx", "odt"] {
            let out = made(&plain, ext);
            if ext == "pdf" {
                assert!(said("pdftotext", &[out.to_str().unwrap(), "-"]).unwrap().contains("# not a heading, Ωραία"));
            }
        }

        let pdf = made(&docx, "pdf");
        for ext in ["png", "jpg"] {
            let pages = made(&pdf, ext);
            assert!(pages.is_dir() && !names(&pages).is_empty());
        }
        assert!(file_name(&made(&pdf, "png")).ends_with(" pages (3)"), "a taken folder name");
        made(&pdf, "docx");
        assert!(std::fs::read_to_string(made(&pdf, "txt")).unwrap().contains("Καλημέρα"));

        let csv = write(t.path(), "-τιμές.csv", "όνομα,τιμή\n\"a, b\",2\n");
        let xlsx = made(&csv, "xlsx");
        made(&csv, "pdf");
        let ods = made(&csv, "ods");
        let tsv = write(t.path(), "tabs.tsv", "x\ty, z\n1\t2\n");
        for (src, line) in [(&xlsx, "\"a, b\",2"), (&ods, "όνομα,τιμή")] {
            let back = std::fs::read_to_string(made(src, "csv")).unwrap();
            assert!(back.contains(line), "{back}");
        }
        assert!(std::fs::read_to_string(made(&tsv, "csv")).unwrap().contains("x,\"y, z\""));

        let pptx = made(&md, "pptx");
        made(&pptx, "pdf");
        let odp = made(&pptx, "odp");
        made(&odp, "pptx");
    }

    /// A page or a book someone sent takes nothing from this computer into what is made of it.
    #[test]
    fn what_a_page_points_at_stays_out() {
        if missing(&["pandoc", "magick", "soffice"]) {
            return;
        }
        let t = dir();
        let pic = t.path().join("secret.png");
        tool(&["magick", "-size", "20x20", "xc:red", pic.to_str().unwrap()]);
        let inside = t.path().join("inside.png");
        tool(&["magick", "-size", "20x20", "xc:blue", inside.to_str().unwrap()]);
        let p = pic.to_str().unwrap();
        let body = format!(r#"<meta name="cover-image" content="{p}"><meta name="css" content="{p}"><h1 background-image="{p}">Hi</h1><img src="{p}" alt="out"><img src="secret.png"><img src="file://{p}"><iframe src="{p}"></iframe>"#);
        let page = write(t.path(), "page.html", &body);
        let pictures = |path: &Path| said("unzip", &["-l", path.to_str().unwrap()]).unwrap().lines().filter(|l| (l.contains("media/") || l.contains("Pictures/")) && l.ends_with(".png")).count();
        for ext in ["docx", "odt", "epub"] {
            let out = made(&page, ext);
            if has("unzip") {
                assert_eq!(pictures(&out), 0, "{ext}");
            }
        }
        // A document's own pictures come along.
        let md = write(t.path(), "own.md", "![p](inside.png)\n");
        let docx = made(&md, "docx");
        let book = made(&docx, "epub");
        if has("unzip") {
            let odt = made(&md, "odt");
            assert_eq!((pictures(&docx), pictures(&book), pictures(&odt)), (1, 1, 1));
        }
        let html = made(&docx, "html");
        assert!(std::fs::read_to_string(html).unwrap().contains("data:image/png"));
    }

    #[test]
    fn two_office_conversions_at_once() {
        if missing(&["soffice"]) {
            return;
        }
        let t = dir();
        let files = ["a.csv", "b.csv"].map(|n| write(t.path(), n, "1,2\n"));
        std::thread::scope(|s| {
            for f in &files {
                s.spawn(move || convert(f, "pdf", &gio::Cancellable::new(), &|_| {}).unwrap());
            }
        });
        assert_eq!(names(t.path()), ["a.csv", "a.pdf", "b.csv", "b.pdf"]);
    }

    #[test]
    fn a_broken_file_leaves_nothing() {
        let t = dir();
        for (name, ext, tool) in [("a.png", "jpg", "magick"), ("a.mp4", "webm", "ffmpeg"), ("a.mp3", "wav", "ffmpeg"), ("a.pdf", "png", "pdftoppm"), ("a.pdf", "txt", "pdftotext"), ("a.pdf", "docx", "soffice"), ("a.epub", "md", "pandoc"), ("a.epub", "pdf", "pandoc"), ("a.docx", "epub", "pandoc"), ("a.svg", "png", "magick")] {
            if missing(&[tool]) {
                continue;
            }
            let src = write(t.path(), name, "this is not what its name says");
            let got = convert(&src, ext, &gio::Cancellable::new(), &|_| {});
            eprintln!("broken {name} to {ext}: {got:?}");
            assert!(got.is_err_and(|e| !e.is_empty() && !e.contains('\n')), "{name} {ext}");
            assert_eq!(names(t.path()), [name]);
            std::fs::remove_file(src).unwrap();
        }
        assert!(convert(&t.path().join("gone.png"), "jpg", &gio::Cancellable::new(), &|_| {}).is_err());
        let zip = write(t.path(), "a.zip", "x");
        assert!(convert(&zip, "pdf", &gio::Cancellable::new(), &|_| {}).is_err());
    }

    #[test]
    fn cancelling_stops_the_tool_and_leaves_nothing() {
        if missing(&["ffmpeg", "soffice"]) {
            return;
        }
        let t = dir();
        let clip = t.path().join("long.mp4");
        tool(&["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=d=120:r=30:s=1280x720", "-c:v", "libx264", "-preset", "ultrafast", clip.to_str().unwrap()]);
        let table: String = (0..60_000).map(|n| format!("{n},word,{n}\n")).collect();
        let sheet = write(t.path(), "big.csv", &table);
        for (src, ext) in [(&clip, "webm"), (&sheet, "pdf")] {
            let cancel = gio::Cancellable::new();
            let later = cancel.clone();
            let stop = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                later.cancel();
            });
            let began = Instant::now();
            assert_eq!(convert(src, ext, &cancel, &|_| {}), Err("Cancelled".into()));
            stop.join().unwrap();
            assert!(began.elapsed() < Duration::from_secs(6));
            assert_eq!(names(t.path()), ["big.csv", "long.mp4"]);
            // Nothing it started is still running.
            let running = said("sh", &["-c", "cat /proc/[0-9]*/cmdline 2>/dev/null | tr '\\0' ' '"]).unwrap();
            assert!(!running.contains(t.path().to_str().unwrap()), "{running}");
        }
    }
}
