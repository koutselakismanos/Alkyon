//! What "speak to type" needs on disk: the sherpa-onnx engine and the Parakeet speech model,
//! downloaded from sherpa-onnx's GitHub releases, checked against fixed SHA-256 sums and unpacked
//! under the user's data folder. A part counts only once its whole folder was renamed into place.

use gtk::{gio, glib, prelude::*};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The pref for showing words while you talk.
pub const LIVE: &str = "speech_live";

const ENGINE: &str = "sherpa-onnx-2.0.4";
const MODEL: &str = "parakeet-tdt-0.6b-v3-int8";
const CANCELLED: &str = "Cancelled";

/// One archive and what is taken out of it.
struct Source<'a> {
    url: &'a str,
    sha256: &'a str,
    /// Bytes of the archive, and of what is unpacked from it.
    size: u64,
    unpacked: u64,
    /// The archive's folder that becomes `into`.
    root: &'a str,
    into: &'a str,
    needed: &'a [&'a str],
    /// Taken along, but its absence doesn't make the part missing.
    extra: &'a [&'a str],
}

const LIBS: &[&str] = &["libsherpa-onnx-c-api.so", "libonnxruntime.so"];

#[cfg(not(target_arch = "aarch64"))]
const RUNTIME: Source = Source {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-linux-x64-shared.tar.bz2",
    sha256: "941e4d2617bd6cc7a57c0b5db13d1066cecaf1972c500e885bbfd754d441f4d0",
    size: 45_551_496,
    unpacked: 35_115_465,
    root: "sherpa-onnx-v2.0.4-linux-x64-shared/lib",
    into: ENGINE,
    needed: LIBS,
    extra: &[],
};
#[cfg(target_arch = "aarch64")]
const RUNTIME: Source = Source {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-linux-aarch64-shared-cpu.tar.bz2",
    sha256: "e17a7c8a8871863f7d6ea5521d33b1ac9700dbf5ee131772834fbe17a1eced4e",
    size: 43_867_763,
    unpacked: 42_038_680,
    root: "sherpa-onnx-v2.0.4-linux-aarch64-shared-cpu/lib",
    into: ENGINE,
    needed: LIBS,
    extra: &[],
};

// The model's licence (CC BY 4.0) is in its README.md.
const PARAKEET: Source = Source {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
    sha256: "45894326b0394a80b928be7f80dad937e94275acd0ebbd8de356c95f4d539f9d",
    size: 488_140_948,
    unpacked: 671_655_837,
    root: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
    into: MODEL,
    needed: &["encoder.int8.onnx", "encoder.int8.weights", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt", "ort.config"],
    extra: &["README.md"],
};

const SOURCES: [Source; 2] = [RUNTIME, PARAKEET];

pub fn dir() -> PathBuf {
    glib::user_data_dir().join("alkyon/speech")
}

/// Holds libsherpa-onnx-c-api.so and libonnxruntime.so.
pub fn engine() -> PathBuf {
    dir().join(ENGINE)
}

pub fn model() -> PathBuf {
    dir().join(MODEL)
}

pub fn supported() -> bool {
    cfg!(any(target_arch = "x86_64", target_arch = "aarch64"))
}

/// Bytes to download when nothing is there yet.
pub fn size() -> u64 {
    SOURCES.iter().map(|s| s.size).sum()
}

fn present(base: &Path, s: &Source) -> bool {
    s.needed.iter().all(|f| base.join(s.into).join(f).is_file())
}

pub fn ready() -> bool {
    let base = dir();
    SOURCES.iter().all(|s| present(&base, s))
}

pub fn live(t: &toml::Table) -> bool {
    t.get(LIVE).and_then(|v| v.as_bool()).unwrap_or(true)
}

/// Downloads and unpacks what is missing, telling `at` how much of the downloading is done; it
/// says 1.0 before the last unpacking. Blocks until done, failed or `stop` is set.
pub fn download(at: impl FnMut(f64), stop: &AtomicBool) -> Result<(), String> {
    if !supported() {
        return Err("Speak to type doesn't work on this processor".into());
    }
    for tool in ["curl", "tar", "bzip2"] {
        if glib::find_program_in_path(tool).is_none() {
            return Err(format!("Speak to type needs {tool}. Install it, then try again"));
        }
    }
    install(&dir(), &SOURCES, curl, at, stop)
}

pub fn remove() -> Result<(), String> {
    match std::fs::remove_dir_all(dir()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Couldn't remove it: {e}")),
        _ => Ok(()),
    }
}

/// The folder everything is put together in, gone again however the install ends.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `fetch` puts a URL into a file, saying how many bytes have arrived.
fn install(
    base: &Path,
    sources: &[Source],
    mut fetch: impl FnMut(&str, &Path, &mut dyn FnMut(u64), &AtomicBool) -> Result<(), String>,
    mut at: impl FnMut(f64),
    stop: &AtomicBool,
) -> Result<(), String> {
    let staging = Staging(base.join(".staging"));
    let failed = |e: std::io::Error| format!("Couldn't save the download: {e}");
    // Left behind when an earlier run was interrupted.
    if staging.0.exists() {
        std::fs::remove_dir_all(&staging.0).map_err(failed)?;
    }
    let missing: Vec<&Source> = sources.iter().filter(|s| !present(base, s)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(&staging.0).map_err(failed)?;
    room(base, missing.iter().map(|s| s.size + s.unpacked).sum())?;
    let total = missing.iter().map(|s| s.size).sum::<u64>().max(1) as f64;
    let mut before = 0;
    for s in missing {
        let archive = staging.0.join("archive.tar.bz2");
        fetch(s.url, &archive, &mut |got| at(((before + got.min(s.size)) as f64 / total).min(1.0)), stop)?;
        before += s.size;
        at((before as f64 / total).min(1.0));
        if checksum(&archive, stop)? != s.sha256 {
            return Err("The download isn't the file Alkyon expects, so it wasn't installed".into());
        }
        unpack(&archive, &staging.0, s, stop)?;
        std::fs::remove_file(&archive).map_err(failed)?;
        let into = base.join(s.into);
        if into.exists() {
            std::fs::remove_dir_all(&into).map_err(failed)?;
        }
        std::fs::rename(staging.0.join(s.root), into).map_err(failed)?;
    }
    Ok(())
}

fn room(base: &Path, need: u64) -> Result<(), String> {
    let free = gio::File::for_path(base).query_filesystem_info("filesystem::free", gio::Cancellable::NONE);
    // A filesystem that can't say is let through; a full one still fails while writing.
    match free {
        Ok(info) if info.has_attribute("filesystem::free") && info.attribute_uint64("filesystem::free") < need => {
            Err(format!("Not enough free space. Speak to type needs {:.1} GB to install", need as f64 / 1e9 + 0.05))
        }
        _ => Ok(()),
    }
}

fn check(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) { Err(CANCELLED.into()) } else { Ok(()) }
}

fn checksum(file: &Path, stop: &AtomicBool) -> Result<String, String> {
    let failed = |e: std::io::Error| format!("Couldn't read the download: {e}");
    let mut file = std::fs::File::open(file).map_err(failed)?;
    let mut sum = glib::Checksum::new(glib::ChecksumType::Sha256).ok_or("Couldn't check the download")?;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        check(stop)?;
        match file.read(&mut buf).map_err(failed)? {
            0 => return Ok(sum.digest().iter().map(|b| format!("{b:02x}")).collect()),
            n => sum.update(&buf[..n]),
        }
    }
}

/// A command that doesn't outlive Settings.
fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: the closure only calls prctl, which is async-signal-safe, between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    c
}

/// Waits for `child`, calling `tick` now and then; kills it when `stop` is set.
fn wait(mut child: Child, stop: &AtomicBool, mut tick: impl FnMut()) -> Result<ExitStatus, String> {
    loop {
        if let Err(cancelled) = check(stop) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cancelled);
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(status);
        }
        tick();
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn curl(url: &str, file: &Path, got: &mut dyn FnMut(u64), stop: &AtomicBool) -> Result<(), String> {
    let child = command("curl")
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20", "--speed-limit", "1", "--speed-time", "60", "-o"])
        .arg(file)
        .arg(url)
        .spawn()
        .map_err(|e| format!("Couldn't start curl: {e}"))?;
    let status = wait(child, stop, || got(std::fs::metadata(file).map_or(0, |m| m.len())))?;
    if status.success() { Ok(()) } else { Err("Couldn't download. Check the connection and try again".into()) }
}

fn unpack(archive: &Path, into: &Path, s: &Source, stop: &AtomicBool) -> Result<(), String> {
    let child = command("tar")
        .arg("-xjf")
        .arg(archive)
        .args(["--no-same-owner", "-C"])
        .arg(into)
        .args(s.needed.iter().chain(s.extra).map(|f| format!("{}/{f}", s.root)))
        .spawn()
        .map_err(|e| format!("Couldn't start tar: {e}"))?;
    if wait(child, stop, || {})?.success() { Ok(()) } else { Err("Couldn't unpack the download".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small archive `top/lib/a.so` + `top/lib/other`, and its checksum.
    fn archive(dir: &Path) -> (PathBuf, String) {
        std::fs::create_dir_all(dir.join("top/lib")).unwrap();
        std::fs::write(dir.join("top/lib/a.so"), "library").unwrap();
        std::fs::write(dir.join("top/lib/other"), "not wanted").unwrap();
        let file = dir.join("a.tar.bz2");
        assert!(Command::new("tar").arg("-cjf").arg(&file).arg("-C").arg(dir).arg("top").status().unwrap().success());
        let sum = checksum(&file, &AtomicBool::new(false)).unwrap();
        (file, sum)
    }

    fn source(sha256: &str) -> Source<'_> {
        Source { url: "unused", sha256, size: 10, unpacked: 10, root: "top/lib", into: "engine", needed: &["a.so"], extra: &[] }
    }

    fn copy(from: &Path) -> impl FnMut(&str, &Path, &mut dyn FnMut(u64), &AtomicBool) -> Result<(), String> + '_ {
        move |_, to, got, _| {
            got(5);
            std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string())
        }
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn installs_the_named_files_and_is_then_ready() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, sum) = archive(&tmp.path().join("from"));
        let base = tmp.path().join("speech");
        let mut seen = Vec::new();
        let stop = AtomicBool::new(false);
        assert!(!present(&base, &source(&sum)));
        install(&base, &[source(&sum)], copy(&file), |p| seen.push(p), &stop).unwrap();
        assert!(present(&base, &source(&sum)));
        assert_eq!(entries(&base), ["engine"]);
        assert_eq!(entries(&base.join("engine")), ["a.so"]);
        assert_eq!(seen, [0.5, 1.0]);
        // What is in place isn't fetched again.
        install(&base, &[source(&sum)], |_, _, _, _| panic!("fetched again"), |_| {}, &stop).unwrap();
    }

    #[test]
    fn a_wrong_checksum_installs_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, _) = archive(&tmp.path().join("from"));
        let base = tmp.path().join("speech");
        let wrong = "0".repeat(64);
        let said = install(&base, &[source(&wrong)], copy(&file), |_| {}, &AtomicBool::new(false)).unwrap_err();
        assert_eq!(said, "The download isn't the file Alkyon expects, so it wasn't installed");
        assert!(entries(&base).is_empty());
    }

    #[test]
    fn cancelling_leaves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, sum) = archive(&tmp.path().join("from"));
        let base = tmp.path().join("speech");
        let fetch = |_: &str, to: &Path, _: &mut dyn FnMut(u64), stop: &AtomicBool| {
            std::fs::write(to, "half").unwrap();
            stop.store(true, Ordering::Relaxed);
            // As curl's own wait does: the child is killed and reaped.
            wait(command("sleep").arg("30").spawn().unwrap(), stop, || {}).map(|_| ())
        };
        assert_eq!(install(&base, &[source(&sum)], fetch, |_| {}, &AtomicBool::new(false)), Err(CANCELLED.into()));
        assert!(entries(&base).is_empty());
    }

    #[test]
    fn clears_what_an_interrupted_run_left() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, sum) = archive(&tmp.path().join("from"));
        let base = tmp.path().join("speech");
        std::fs::create_dir_all(base.join(".staging/top/lib")).unwrap();
        std::fs::write(base.join(".staging/top/lib/a.so"), "half").unwrap();
        assert!(!present(&base, &source(&sum)));
        install(&base, &[source(&sum)], copy(&file), |_| {}, &AtomicBool::new(false)).unwrap();
        assert_eq!(entries(&base), ["engine"]);
        assert_eq!(std::fs::read_to_string(base.join("engine/a.so")).unwrap(), "library");
        // Also when there is nothing left to install.
        std::fs::create_dir_all(base.join(".staging")).unwrap();
        install(&base, &[source(&sum)], copy(&file), |_| {}, &AtomicBool::new(false)).unwrap();
        assert_eq!(entries(&base), ["engine"]);
    }

    #[test]
    fn shows_words_while_talking_unless_turned_off() {
        assert!(live(&toml::Table::new()));
        assert!(!live(&"speech_live = false".parse().unwrap()));
    }
}
