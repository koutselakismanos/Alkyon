//! The words inside PDF and office files. What they hold can be anybody's and broken, so zips
//! are unpacked with limits, and poppler runs shut in a sandbox.
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use zip::ZipArchive;

/// The most chars kept of one file.
const CHARS: usize = 1_000_000;
/// Files over this aren't opened.
const SOURCE: u64 = 100 << 20;
/// Unpacked bytes: one member of a zip, and all of them.
const ENTRY: u64 = 40 << 20;
const TOTAL: u64 = 80 << 20;
const WAIT: Duration = Duration::from_secs(20);

const KINDS: [&str; 8] = ["pdf", "docx", "pptx", "xlsx", "odt", "ods", "odp", "epub"];

#[derive(Debug, PartialEq, Eq)]
pub enum Extracted {
    Text(String),
    /// Nothing to read, or it couldn't be read.
    Nothing,
    /// What reads it isn't installed or can't run: worth another go later.
    Unavailable,
}

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Whether `text` knows this kind of file.
pub(crate) fn matches(path: &Path) -> bool {
    KINDS.contains(&ext(path).as_str())
}

pub fn text(path: &Path) -> Extracted {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= SOURCE) {
        return Extracted::Nothing;
    }
    let found = match ext(path).as_str() {
        "pdf" => match pdf(path) {
            Some(t) => t,
            None => return Extracted::Unavailable,
        },
        kind => office(path, kind).unwrap_or_default(),
    };
    let cut = found.char_indices().nth(CHARS).map_or(found.len(), |c| c.0);
    let found = found[..cut].trim();
    if found.is_empty() { Extracted::Nothing } else { Extracted::Text(found.into()) }
}

/// The number in `ppt/slides/slide12.xml`, if `name` is `prefix`, a number and `.xml`.
fn number(name: &str, prefix: &str) -> Option<u32> {
    let mid = name.strip_prefix(prefix)?.strip_suffix(".xml")?;
    if mid.is_empty() { Some(0) } else { mid.parse().ok() }
}

fn office(path: &Path, kind: &str) -> Option<String> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path).ok()?)).ok()?;
    let all: Vec<String> = zip.file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect();
    let numbered = |prefix: &str| {
        let mut found: Vec<(u32, String)> = all.iter().filter_map(|n| Some((number(n, prefix)?, n.clone()))).collect();
        found.sort();
        found.into_iter().map(|f| f.1).collect::<Vec<_>>()
    };
    // Which members hold words, and the one element their words are in, when it isn't all text.
    let (members, only): (Vec<String>, Option<&str>) = match kind {
        "docx" => (["word/document.xml".into()].into_iter().chain(["word/header", "word/footer", "word/footnotes", "word/endnotes"].iter().flat_map(|p| numbered(p))).collect(), Some("t")),
        "pptx" => (numbered("ppt/slides/slide"), Some("t")),
        "xlsx" => (["xl/workbook.xml".into(), "xl/sharedStrings.xml".into()].into_iter().chain(numbered("xl/worksheets/sheet")).collect(), Some("t")),
        "epub" => {
            let mut pages: Vec<String> = all.iter().filter(|n| [".xhtml", ".html", ".htm"].iter().any(|e| n.to_ascii_lowercase().ends_with(e))).cloned().collect();
            pages.sort();
            (pages, None)
        }
        _ => (vec!["content.xml".into()], None),
    };
    let (mut out, mut left) = (String::new(), TOTAL);
    for name in members {
        if left == 0 || out.len() >= CHARS * 4 {
            break;
        }
        let Ok(member) = zip.by_name(&name) else { continue };
        let mut data = Vec::new();
        // A member cut short or damaged still gives what came out of it.
        let _ = member.take(ENTRY.min(left)).read_to_end(&mut data);
        left -= data.len() as u64;
        if name == "xl/workbook.xml" {
            sheet_names(&data, &mut out);
        } else {
            strip(&data, only, &mut out);
        }
        out.push('\n');
    }
    Some(out)
}

enum Piece<'a> {
    Text(&'a [u8]),
    /// What stands between `<` and `>`.
    Tag(&'a [u8]),
    /// CDATA: text as it is, with no entities in it.
    Raw(&'a [u8]),
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|w| w == what)
}

/// The next piece of XML, and what follows it.
fn next(data: &[u8]) -> Option<(Piece<'_>, &[u8])> {
    if data.is_empty() {
        return None;
    }
    if data[0] != b'<' {
        let end = data.iter().position(|&b| b == b'<').unwrap_or(data.len());
        return Some((Piece::Text(&data[..end]), &data[end..]));
    }
    for (open, close, raw) in [(&b"<!--"[..], &b"-->"[..], false), (b"<![CDATA[", b"]]>", true)] {
        if let Some(rest) = data.strip_prefix(open) {
            let end = find(rest, close).unwrap_or(rest.len());
            let after = &rest[(end + close.len()).min(rest.len())..];
            return Some((if raw { Piece::Raw(&rest[..end]) } else { Piece::Tag(b"!") }, after));
        }
    }
    // A `>` inside quotes doesn't close the tag.
    let mut quote = 0;
    let end = data.iter().position(|&b| {
        match (quote, b) {
            (0, b'"' | b'\'') => quote = b,
            (0, b'>') => return true,
            _ if b == quote => quote = 0,
            _ => {}
        }
        false
    });
    let end = end.unwrap_or(data.len());
    Some((Piece::Tag(&data[1..end]), &data[(end + 1).min(data.len())..]))
}

/// A tag's name without its namespace, and whether it closes.
fn tag_name(tag: &[u8]) -> (&[u8], bool) {
    let (closing, tag) = tag.strip_prefix(b"/").map_or((false, tag), |t| (true, t));
    let name = tag.split(|&b| b.is_ascii_whitespace() || b == b'/').next().unwrap_or_default();
    (name.rsplit(|&b| b == b':').next().unwrap_or_default(), closing)
}

/// Tags that part one word from the next. Others, like the runs Word cuts words into, don't.
const BREAKS: &[&str] = &[
    "p", "tab", "br", "cr", "tr", "tc", "td", "th", "row", "c", "si", "is", "table-cell", "table-row", "h", "line-break", "s", "div", "li", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "section",
    "title", "dt", "dd", "pre", "hr", "ul", "ol", "table", "body", "caption",
];
const DROPPED: [&[u8]; 4] = [b"script", b"style", b"instrText", b"delText"];

/// Appends the text of `xml` to `out`, only that inside `only` elements when given.
fn strip(mut xml: &[u8], only: Option<&str>, out: &mut String) {
    let (mut inside, mut dropped) = (0u32, None::<&[u8]>);
    while let Some((piece, rest)) = next(xml) {
        xml = rest;
        match piece {
            Piece::Tag(tag) => {
                let (name, closing) = tag_name(tag);
                let empty = tag.ends_with(b"/");
                if let Some(d) = dropped {
                    if closing && name == d {
                        dropped = None;
                    }
                    continue;
                }
                if !closing && !empty && DROPPED.contains(&name) {
                    dropped = Some(name);
                }
                if only.is_some_and(|o| o.as_bytes() == name) && !empty {
                    inside = if closing { inside.saturating_sub(1) } else { inside + 1 };
                }
                if BREAKS.iter().any(|b| b.as_bytes() == name) && !out.ends_with([' ', '\n']) {
                    out.push(' ');
                }
            }
            Piece::Text(t) if dropped.is_none() && (only.is_none() || inside > 0) => decode(&String::from_utf8_lossy(t), out),
            Piece::Raw(t) if dropped.is_none() && (only.is_none() || inside > 0) => out.push_str(&String::from_utf8_lossy(t)),
            _ => {}
        }
    }
}

/// Appends `s` with its entities turned into what they stand for.
fn decode(mut s: &str, out: &mut String) {
    while let Some(at) = s.find('&') {
        out.push_str(&s[..at]);
        s = &s[at..];
        let named = s.bytes().take(12).position(|b| b == b';').and_then(|end| {
            let c = match &s[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                e => {
                    let n = e.strip_prefix('#')?;
                    let n = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => n.parse(),
                    };
                    char::from_u32(n.ok()?).filter(|&c| c != '\0')?
                }
            };
            Some((c, end + 1))
        });
        let (c, used) = named.unwrap_or(('&', 1));
        out.push(c);
        s = &s[used..];
    }
    out.push_str(s);
}

/// The names of a workbook's sheets, which are attributes.
fn sheet_names(mut xml: &[u8], out: &mut String) {
    while let Some((piece, rest)) = next(xml) {
        xml = rest;
        let Piece::Tag(tag) = piece else { continue };
        if tag_name(tag) != (b"sheet", false) {
            continue;
        }
        let tag = String::from_utf8_lossy(tag);
        if let Some(value) = tag.split_once(" name=\"").and_then(|t| t.1.split_once('"')) {
            decode(value.0, out);
            out.push(' ');
        }
    }
}

fn program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The sandbox around poppler: no network, and of the person's files only this one, read-only.
fn jail(bwrap: &Path, path: Option<&Path>) -> Command {
    let mut cmd = Command::new(bwrap);
    cmd.args(["--ro-bind", "/usr", "/usr", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    for etc in ["/etc/ld.so.cache", "/etc/alternatives", "/etc/fonts"] {
        cmd.args(["--ro-bind-try", etc, etc]);
    }
    for top in ["/lib", "/lib64", "/bin", "/sbin"] {
        if let Ok(to) = std::fs::read_link(top) {
            cmd.arg("--symlink").arg(to).arg(top);
        } else if Path::new(top).is_dir() {
            cmd.args(["--ro-bind", top, top]);
        }
    }
    if let Some(path) = path {
        cmd.arg("--ro-bind").arg(path).arg("/file.pdf");
    }
    cmd.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8", "--"]);
    cmd.stdin(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// Runs `cmd` and gives what it wrote, up to `cap` bytes. On failure, the code it ended with,
/// if it ended by itself.
fn output(mut cmd: Command, cap: u64, wait: Duration) -> Result<Vec<u8>, Option<i32>> {
    let mut child = cmd.stdout(Stdio::piped()).spawn().map_err(|_| Some(127))?;
    let stdout = child.stdout.take().ok_or(None)?;
    let (send, got) = mpsc::channel();
    std::thread::spawn(move || {
        let mut data = Vec::new();
        let read = stdout.take(cap).read_to_end(&mut data);
        let _ = send.send(read.ok().map(|_| data));
    });
    let until = Instant::now() + wait;
    let data = got.recv_timeout(wait).ok().flatten();
    // With the cap reached it's still writing, and is stopped here.
    let full = data.as_ref().is_some_and(|d| d.len() as u64 == cap);
    while data.is_some() && !full && Instant::now() < until {
        match child.try_wait() {
            Ok(Some(status)) => return data.filter(|_| status.success()).ok_or(status.code()),
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    data.filter(|_| full).ok_or(None)
}

/// The two programs a PDF needs, if the sandbox also starts: some systems forbid it.
fn poppler() -> Option<(PathBuf, PathBuf)> {
    let (bwrap, tool) = (program("bwrap")?, program("pdftotext")?);
    let mut probe = jail(&bwrap, None);
    probe.arg(&tool).arg("-v");
    output(probe, 4096, WAIT).ok()?;
    Some((bwrap, tool))
}

/// None when what reads PDFs can't run.
fn pdf(path: &Path) -> Option<String> {
    static TOOLS: std::sync::OnceLock<Option<(PathBuf, PathBuf)>> = std::sync::OnceLock::new();
    // Only success is remembered, so installing poppler is noticed.
    let (bwrap, tool) = match TOOLS.get() {
        Some(Some(t)) => t.clone(),
        _ => {
            let found = poppler()?;
            let _ = TOOLS.set(Some(found.clone()));
            found
        }
    };
    let mut cmd = jail(&bwrap, Some(path));
    cmd.arg(tool).args(["-enc", "UTF-8", "-q", "-nopgbrk", "/file.pdf", "-"]);
    let data = match output(cmd, CHARS as u64 * 4, WAIT) {
        Ok(data) => data,
        // These mean it never got to run, which says nothing about the file.
        Err(Some(125..=127)) => return None,
        Err(_) => Vec::new(),
    };
    Some(String::from_utf8_lossy(&data).into_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) fn zipped(path: &Path, members: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in members {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    fn words(path: &Path) -> String {
        match text(path) {
            Extracted::Text(t) => t.split_whitespace().collect::<Vec<_>>().join(" "),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn office_files() {
        let t = tempfile::tempdir().unwrap();
        let docx = t.path().join("a.docx");
        zipped(&docx, &[
            ("word/document.xml", "<?xml version=\"1.0\"?><w:document><w:body><w:p><w:r><w:t>Hel</w:t></w:r><w:r><w:rPr a=\">\"/><w:t xml:space=\"preserve\">lo &amp; </w:t></w:r><w:r><w:instrText>PAGE</w:instrText><w:t>good&#x62;ye</w:t></w:r></w:p><w:p><w:r><w:t>next</w:t><w:tab/><w:t>col</w:t></w:r></w:p></w:body></w:document>"),
            ("word/header1.xml", "<w:hdr><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:hdr>"),
        ]);
        assert_eq!(words(&docx), "Hello & goodbye next col Header");
        let pptx = t.path().join("a.pptx");
        zipped(&pptx, &[("ppt/slides/slide10.xml", "<a:p><a:t>ten</a:t></a:p>"), ("ppt/slides/slide2.xml", "<a:p><a:t>two</a:t></a:p>")]);
        assert_eq!(words(&pptx), "two ten");
        let xlsx = t.path().join("a.xlsx");
        zipped(&xlsx, &[
            ("xl/workbook.xml", "<workbook><sheets><sheet name=\"Costs &amp; more\" sheetId=\"1\"/></sheets></workbook>"),
            ("xl/sharedStrings.xml", "<sst><si><t>rent</t></si><si><r><t>wa</t></r><r><t>ter</t></r></si></sst>"),
            ("xl/worksheets/sheet1.xml", "<sheetData><row><c t=\"s\"><v>1</v></c><c t=\"inlineStr\"><is><t>inline</t></is></c></row></sheetData>"),
        ]);
        assert_eq!(words(&xlsx), "Costs & more rent water inline");
        let odt = t.path().join("a.odt");
        zipped(&odt, &[("content.xml", "<office:body><text:p>Open<text:span>Doc</text:span><text:s/>text</text:p><text:p><![CDATA[a<b]]></text:p></office:body>")]);
        assert_eq!(words(&odt), "OpenDoc text a<b");
        let epub = t.path().join("a.epub");
        zipped(&epub, &[("OEBPS/c1.xhtml", "<html><head><style>p{}</style></head><body><p>Chapter <i>one</i></p><script>x()</script></body></html>")]);
        assert_eq!(words(&epub), "Chapter one");
    }

    #[test]
    fn broken_files() {
        let t = tempfile::tempdir().unwrap();
        let bad = t.path().join("bad.docx");
        std::fs::write(&bad, b"PK\x03\x04 not really a zip").unwrap();
        assert_eq!(text(&bad), Extracted::Nothing);
        zipped(&bad, &[("word/document.xml", "<w:t>cut <w:t a=\"")]);
        assert_eq!(words(&bad), "cut");
        for junk in ["<", "<!--", "<![CDATA[x", "&#xffffffff;", "&", "</t></t>"] {
            strip(junk.as_bytes(), Some("t"), &mut String::new());
            strip(junk.as_bytes(), None, &mut String::new());
        }
        let mut whole = std::fs::read(&bad).unwrap();
        whole.truncate(whole.len() / 2);
        std::fs::write(&bad, whole).unwrap();
        assert_eq!(text(&bad), Extracted::Nothing);
    }

    #[test]
    fn a_slow_or_endless_program_is_stopped() {
        let mut slow = Command::new("sleep");
        slow.arg("5");
        let t = Instant::now();
        assert_eq!(output(slow, 10, Duration::from_millis(100)), Err(None));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(output(Command::new("yes"), 10, WAIT).map(|d| d.len()), Ok(10));
    }

    /// Runs only where bubblewrap does.
    #[test]
    fn the_sandbox_shows_only_the_file() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("a.pdf"), "the file").unwrap();
        std::fs::write(t.path().join("secret"), "x").unwrap();
        let Some(bwrap) = program("bwrap") else { return eprintln!("skipped: no bwrap") };
        let run = |script: &str| {
            let mut cmd = jail(&bwrap, Some(&t.path().join("a.pdf")));
            cmd.args(["/bin/sh", "-c", script]).arg("sh").arg(t.path());
            output(cmd, 4096, WAIT).map(|d| String::from_utf8_lossy(&d).trim().to_string())
        };
        if run("true").is_err() {
            return eprintln!("skipped: bwrap can't start here");
        }
        assert_eq!(run("cat /file.pdf"), Ok("the file".into()));
        assert!(run("cat \"$1/secret\"").is_err() && run("echo x > /file.pdf").is_err());
        assert_eq!(run("tail -n +3 /proc/net/dev | grep -vc 'lo:' || true"), Ok("0".into()));
    }

    /// Runs only where bubblewrap and poppler do.
    #[test]
    fn pdf_in_the_sandbox() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("a.pdf");
        std::fs::write(&path, crate::index::tests::PDF).unwrap();
        match text(&path) {
            Extracted::Unavailable => eprintln!("skipped: bwrap or pdftotext can't run here"),
            other => assert_eq!(other, Extracted::Text("Hello sandbox".into())),
        }
    }
}
