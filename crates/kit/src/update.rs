//! Updating and downgrading Alkyon. The engine, `alkyon-update`, does the work; this finds it,
//! reads the lines it prints with ALKYON_GUI=1 and follows it while it installs. Shared by the
//! shell's daily look and Settings > Updates.

use futures_util::future;
use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The key and value of the daily look for a new Alkyon.
pub fn daily(prefs: &toml::Table) -> (&'static str, bool) {
    ("update_check", crate::prefs::flag(prefs, "update_check", true))
}

/// A program installed beside this one, or the one in PATH. A binary replaced while it runs reads
/// as "alkyon (deleted)"; its folder is the same.
pub fn program(name: &str) -> Option<PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(name))).filter(|p| p.is_file());
    beside.or_else(|| glib::find_program_in_path(name))
}

/// `alkyon-update`, when this install has it.
pub fn engine() -> Option<PathBuf> {
    program("alkyon-update")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    New,
    Current,
    SignIn,
}

/// What `update --check` says. A version is its commit and when it was made.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub state: State,
    pub have: Option<(String, i64)>,
    pub newest: Option<(String, i64)>,
    pub changes: Vec<String>,
}

pub fn check(text: &str) -> Option<Check> {
    let (mut state, mut have, mut newest, mut changes) = (None, None, None, Vec::new());
    let version = |rest: &str| rest.split_once('\t').and_then(|(id, time)| Some((id.to_string(), time.parse::<i64>().ok()?)));
    for line in text.lines() {
        match line.split_once('\t') {
            Some(("state", "new")) => state = Some(State::New),
            Some(("state", "current")) => state = Some(State::Current),
            Some(("state", "sign-in")) => state = Some(State::SignIn),
            Some(("have", rest)) => have = version(rest),
            Some(("newest", rest)) => newest = version(rest),
            Some(("change", change)) => changes.push(change.to_string()),
            _ => {}
        }
    }
    Some(Check { state: state?, have, newest, changes })
}

/// A version kept on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub id: String,
    pub time: i64,
    pub in_use: bool,
}

/// What `downgrade --list` says, newest first.
pub fn versions(text: &str) -> Vec<Version> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            if parts.next() != Some("version") { return None; }
            let (id, time) = (parts.next()?.to_string(), parts.next()?.parse().ok()?);
            Some(Version { id, time, in_use: parts.next()? == "in-use" })
        })
        .collect()
}

/// The kept versions older than the one in use, the one before it first.
pub fn older(list: &[Version]) -> &[Version] {
    list.iter().position(|v| v.in_use).map_or(&[], |at| &list[at + 1..])
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Check,
    Tools,
    Source,
    Build,
    Install,
    Done,
}

pub fn stage(line: &str) -> Option<Stage> {
    Some(match line.strip_prefix("stage\t")? {
        "check" => Stage::Check,
        "tools" => Stage::Tools,
        "source" => Stage::Source,
        "build" => Stage::Build,
        "install" => Stage::Install,
        "done" => Stage::Done,
        _ => return None,
    })
}

/// How far Cargo's bar says the build is: "Building [===>    ] 123/456: …".
pub fn progress(line: &str) -> Option<f64> {
    let after = line.split_once("Building")?.1.split_once(']')?.1.trim_start();
    let (done, rest) = after.split_once('/')?;
    let all = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    let (done, all): (u32, u32) = (done.parse().ok()?, all.parse().ok()?);
    (all > 0).then(|| (done as f64 / all as f64).min(1.0))
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "1 January, 21:18" in local time, with the year when it isn't this one. The engine writes the
/// same, in English whatever the locale.
pub fn when(unix: i64) -> String {
    let (Ok(at), Ok(now)) = (glib::DateTime::from_unix_local(unix), glib::DateTime::now_local()) else { return String::new() };
    let year = if at.year() == now.year() { String::new() } else { format!(" {}", at.year()) };
    let month = MONTHS[(at.month() as usize - 1).min(11)];
    format!("{} {month}{year}, {:02}:{:02}", at.day_of_month(), at.hour(), at.minute())
}

/// The engine's sentence for a failure: the last thing it said, past make's own report.
fn sentence(stderr: &str) -> Option<String> {
    stderr.split(['\n', '\r']).map(str::trim).rfind(|l| !l.is_empty() && !l.starts_with("make:") && !l.starts_with("make[")).map(str::to_string)
}

const FAILED: &str = "The update didn't work. Run alkyon update in a terminal to see why.";

fn spawn(argv: &[&OsStr]) -> Result<gio::Subprocess, String> {
    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE);
    launcher.setenv("ALKYON_GUI", "1", true);
    launcher.spawn(argv).map_err(|e| e.to_string())
}

/// Runs the engine for an answer, such as `update --check`.
pub async fn ask(engine: &Path, args: &[&str]) -> Result<String, String> {
    let argv: Vec<&OsStr> = std::iter::once(engine.as_os_str()).chain(args.iter().map(OsStr::new)).collect();
    let proc = spawn(&argv)?;
    let (out, err) = proc.communicate_utf8_future(None).await.map_err(|e| e.to_string())?;
    if proc.is_successful() {
        Ok(out.map(String::from).unwrap_or_default())
    } else {
        Err(err.as_deref().and_then(sentence).unwrap_or_else(|| FAILED.into()))
    }
}

pub enum Event {
    Stage(Stage),
    /// How far the build is.
    Built(f64),
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    SignIn,
    Cancelled,
    Error(String),
}

/// An update or downgrade under way.
pub struct Job {
    proc: gio::Subprocess,
    cancelled: Rc<Cell<bool>>,
}

#[derive(Clone)]
pub struct Canceller {
    proc: gio::Subprocess,
    cancelled: Rc<Cell<bool>>,
}

impl Canceller {
    /// Ends the engine and everything it started.
    pub fn cancel(&self) {
        // Nothing once it has exited, so a reused PID is never signalled.
        let Some(pid) = self.proc.identifier().and_then(|p| p.parse::<i32>().ok()).filter(|p| *p > 1) else { return };
        self.cancelled.set(true);
        // SAFETY: plain signals to our own child, which is not reaped while it has an identifier;
        // `setsid` made it the leader of the group.
        unsafe {
            if libc::kill(-pid, libc::SIGTERM) != 0 {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }
}

/// Starts the engine as the leader of its own process group, so cancelling reaches all of it.
pub fn start(engine: &Path, args: &[&str]) -> Result<Job, String> {
    let argv: Vec<&OsStr> = [OsStr::new("setsid"), engine.as_os_str()].into_iter().chain(args.iter().map(OsStr::new)).collect();
    Ok(Job { proc: spawn(&argv)?, cancelled: Rc::default() })
}

/// Hands on each line of `stream`; Cargo's bar ends its lines with \r.
async fn lines(stream: Option<gio::InputStream>, mut each: impl FnMut(&str)) {
    let Some(stream) = stream else { return };
    let mut held = Vec::new();
    while let Ok(chunk) = stream.read_bytes_future(4096, glib::Priority::DEFAULT).await {
        if chunk.is_empty() { break; }
        held.extend_from_slice(&chunk);
        while let Some(end) = held.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            let line: Vec<u8> = held.drain(..=end).collect();
            each(&String::from_utf8_lossy(&line[..end]));
        }
    }
    if !held.is_empty() { each(&String::from_utf8_lossy(&held)); }
}

impl Job {
    pub fn canceller(&self) -> Canceller {
        Canceller { proc: self.proc.clone(), cancelled: self.cancelled.clone() }
    }

    /// Reports how it goes until it ends. True when something was installed.
    pub async fn follow(self, on: impl FnMut(Event)) -> Result<bool, Failure> {
        let on = RefCell::new(on);
        let (mut done, mut said) = (false, None);
        {
            let out = lines(self.proc.stdout_pipe(), |line| {
                if let Some(stage) = stage(line) {
                    done |= stage == Stage::Done;
                    (on.borrow_mut())(Event::Stage(stage));
                }
            });
            let err = lines(self.proc.stderr_pipe(), |line| {
                if let Some(fraction) = progress(line) {
                    (on.borrow_mut())(Event::Built(fraction));
                } else if let Some(line) = sentence(line) {
                    said = Some(line);
                }
            });
            // Something that outlives the engine, such as a cancelled dnf running as root, keeps
            // the pipes open: don't wait for it.
            let gone = async {
                let _ = self.proc.wait_future().await;
                glib::timeout_future(std::time::Duration::from_millis(500)).await;
            };
            future::select(Box::pin(future::join(out, err)), Box::pin(gone)).await;
        }
        self.proc.wait_future().await.map_err(|e| Failure::Error(e.to_string()))?;
        if self.proc.is_successful() {
            Ok(done)
        } else if self.cancelled.get() {
            Err(Failure::Cancelled)
        } else if self.proc.has_exited() && self.proc.exit_status() == 3 {
            Err(Failure::SignIn)
        } else {
            Err(Failure::Error(said.unwrap_or_else(|| FAILED.into())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_is_read_from_the_engines_lines() {
        let text = "state\tnew\nhave\tabc12345\t100\nnewest\t0123\t200\nchange\tSmall sounds\nchange\tFind files\n";
        assert_eq!(check(text), Some(Check { state: State::New, have: Some(("abc12345".into(), 100)), newest: Some(("0123".into(), 200)), changes: vec!["Small sounds".into(), "Find files".into()] }));
        assert_eq!(check("state\tsign-in\n").unwrap().state, State::SignIn);
        assert_eq!(check("stage\tcheck\nstate\tcurrent\nnewest\t0123\t200\n").unwrap().have, None);
        assert_eq!(check("Installing dnf things\n"), None);
    }

    #[test]
    fn the_previous_version_is_the_one_after_the_one_in_use() {
        let list = versions("version\t300-c\t300\tkept\nversion\t200-b\t200\tin-use\nversion\t100-a\t100\tkept\nnoise\n");
        assert_eq!(list.len(), 3);
        assert_eq!(older(&list), [Version { id: "100-a".into(), time: 100, in_use: false }]);
        assert!(older(&list[..2]).is_empty());
        assert!(older(&versions("version\t100-a\t100\tkept\n")).is_empty());
    }

    #[test]
    fn stages_and_cargos_bar_are_read() {
        assert_eq!(stage("stage\tbuild"), Some(Stage::Build));
        assert_eq!(stage("stage\tother"), None);
        assert_eq!(progress("    Building [=====>                   ] 114/456: serde, syn"), Some(0.25));
        assert_eq!(progress("\x1b[1m    Building\x1b[0m [=========================] 456/456"), Some(1.0));
        assert_eq!(progress("   Compiling serde v1.0.0"), None);
        assert_eq!(progress("Building [>  ] 0/0"), None);
    }

    #[test]
    fn dates_carry_the_year_only_when_it_is_not_this_one() {
        let year = glib::DateTime::now_local().unwrap().year();
        let at = |y| glib::DateTime::from_local(y, 1, 1, 21, 8, 0.0).unwrap().to_unix();
        assert_eq!(when(at(year)), "1 January, 21:08");
        assert_eq!(when(at(year - 1)), format!("1 January {}, 21:08", year - 1));
    }

    #[test]
    fn a_fake_engine_is_followed_asked_and_cancelled() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let engine = dir.path().join("alkyon-update");
        std::fs::write(&engine, r#"#!/bin/bash
case "$1" in
    ask) printf 'state\t%s\n' "$ALKYON_GUI" ;;
    ok) printf 'stage\tbuild\n'; printf 'Building [> ] 1/4\rBuilding [=> ] 2/4\r' >&2; printf 'stage\tdone\n' ;;
    sign-in) exit 3 ;;
    fail) echo "error: something" >&2; echo "It wasn't installed, so nothing changed." >&2; echo "make: *** [install] Error 1" >&2; exit 1 ;;
    wait) sleep 30 & printf 'stage\tbuild\n'; wait ;;
esac
"#).unwrap();
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
        let context = glib::MainContext::new();
        context.with_thread_default(|| context.block_on(async {
            assert_eq!(ask(&engine, &["ask"]).await, Ok("state\t1\n".into()));
            assert_eq!(ask(&engine, &["fail"]).await, Err("It wasn't installed, so nothing changed.".into()));
            let mut built = Vec::new();
            let done = start(&engine, &["ok"]).unwrap().follow(|e| if let Event::Built(f) = e { built.push(f) }).await;
            assert_eq!((done, built), (Ok(true), vec![0.25, 0.5]));
            assert_eq!(start(&engine, &["sign-in"]).unwrap().follow(|_| {}).await, Err(Failure::SignIn));
            assert_eq!(start(&engine, &["fail"]).unwrap().follow(|_| {}).await, Err(Failure::Error("It wasn't installed, so nothing changed.".into())));
            let job = start(&engine, &["wait"]).unwrap();
            let canceller = job.canceller();
            let started = std::time::Instant::now();
            assert_eq!(job.follow(|_| canceller.cancel()).await, Err(Failure::Cancelled));
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
        })).unwrap();
    }
}
