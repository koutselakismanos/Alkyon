//! Watch only our direct child. The independent session locker is never signalled.
use std::io::{self, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, ExitStatus};
use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "../../kit/src/shell_exit.rs"]
mod shell_exit;
const WINDOW: Duration = Duration::from_secs(60);
const LIMIT: usize = 3;

#[derive(Default)]
struct Crashes(VecDeque<Instant>);

impl Crashes {
    fn record(&mut self, now: Instant) -> usize {
        self.0.retain(|at| now.duration_since(*at) < WINDOW);
        self.0.push_back(now);
        self.0.len()
    }
}

struct Display(PathBuf, u64);

impl Display {
    fn current() -> Result<Self, String> {
        let name = std::env::var_os("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
        let path = super::socket().parent().unwrap().join(name);
        let meta = fs::metadata(&path).map_err(|e| format!("Wayland display unavailable: {e}"))?;
        if !meta.file_type().is_socket() { return Err("Invalid Wayland display".into()); }
        Ok(Self(path, meta.ino()))
    }

    fn alive(&self) -> bool {
        fs::metadata(&self.0).is_ok_and(|meta| meta.ino() == self.1)
    }
}

// Block these signals in the single-threaded supervisor and wait in the kernel.
// No polling, GTK main loop, or signal handler touching a potentially reused PID.
struct Signals {
    set: libc::sigset_t,
    original: libc::sigset_t,
}

impl Signals {
    fn block() -> io::Result<Self> {
        // SAFETY: both sets are initialized before use and all signals are valid.
        unsafe {
            // An inherited SIG_IGN would auto-reap the shell and lose its exit status.
            if libc::signal(libc::SIGCHLD, libc::SIG_DFL) == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
            let mut set = std::mem::zeroed();
            let mut original = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for sig in [libc::SIGCHLD, libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::sigaddset(&mut set, sig);
            }
            let err = libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut original);
            if err != 0 { return Err(io::Error::from_raw_os_error(err)); }
            Ok(Self { set, original })
        }
    }

    // True on a stop request. A child notification or timeout wakes the caller.
    fn stop(&self, timeout: Option<Duration>) -> io::Result<bool> {
        let ts = timeout.map(|t| libc::timespec { tv_sec: t.as_secs() as _, tv_nsec: t.subsec_nanos() as _ });
        loop {
            // SAFETY: the set and optional timeout remain live, no siginfo is requested.
            let sig = unsafe { libc::sigtimedwait(&self.set, std::ptr::null_mut(), ts.as_ref().map_or(std::ptr::null(), std::ptr::from_ref)) };
            if sig >= 0 { return Ok(sig != libc::SIGCHLD); }
            let e = io::Error::last_os_error();
            match e.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => return Ok(false),
                _ => return Err(e),
            }
        }
    }

    fn spawn(&self, program: &Path) -> io::Result<Child> {
        let mask = self.original;
        let mut cmd = Command::new(program);
        cmd.arg("--supervised");
        // SAFETY: only the async-signal-safe mask reset runs between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::sigprocmask(libc::SIG_SETMASK, &mask, std::ptr::null_mut()) == 0 { Ok(()) }
                else { Err(io::Error::last_os_error()) }
            });
        }
        cmd.spawn()
    }
}

fn record_crash(exit: ExitStatus, attempts: usize) -> io::Result<()> {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .ok_or_else(|| io::Error::other("No cache directory"))?.join("alkyon");
    fs::create_dir_all(&cache)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let limited = attempts >= LIMIT;
    let action = if limited { "restart limit reached" } else { "restarting" };
    if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(cache.join("shell.log")) {
        let _ = writeln!(log, "{now} shell exited ({exit}), {attempts}/{LIMIT} in 60s, {action}");
    }
    // Only integers, booleans and null go into the Doctor report.
    let number = |v: Option<i32>| v.map_or_else(|| "null".into(), |n| n.to_string());
    let (signal, code) = (number(exit.signal()), number(exit.code()));
    let tmp = cache.join(format!(".shell-crash-{}-{now}", std::process::id()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&tmp)?;
    let result = writeln!(file, r#"{{"unix_time":{now},"signal":{signal},"exit_code":{code},"attempts":{attempts},"limit_reached":{limited}}}"#)
        .and_then(|_| file.sync_all()).and_then(|_| fs::rename(&tmp, cache.join("last-shell-crash.json")));
    if result.is_err() { let _ = fs::remove_file(tmp); }
    result
}

fn watch(program: &Path, display: &Display, signals: &Signals) -> io::Result<()> {
    let mut crashes = Crashes::default();
    while display.alive() && UnixStream::connect(super::socket()).is_err() {
        let mut child = signals.spawn(program)?;
        let exit = loop {
            if signals.stop(None)? {
                // SAFETY: we own this unreaped child, so its PID cannot be reused.
                unsafe { libc::kill(child.id() as _, libc::SIGTERM); }
                child.wait()?;
                return Ok(());
            }
            if let Some(status) = child.try_wait()? { break status; }
        };
        if exit.success() || matches!(exit.signal(), Some(libc::SIGTERM | libc::SIGINT | libc::SIGHUP)) || !display.alive() { break; }
        if exit.code() == Some(shell_exit::RESTART) { continue; }
        let count = crashes.record(Instant::now());
        if let Err(e) = record_crash(exit, count) { eprintln!("alkyonctl: cannot save crash report: {e}"); }
        if count >= LIMIT { return Err(io::Error::other("Three crashes in 60 seconds. See alkyon doctor")); }
        if signals.stop(Some(Duration::from_secs(count as u64)))? { break; }
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    // SAFETY: the kernel copies this static string into the current thread's name.
    unsafe { libc::prctl(libc::PR_SET_NAME, c"alkyon-watch".as_ptr()); }
    let display = Display::current()?;
    let program = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("alkyon");
    let guard = fs::OpenOptions::new().create(true).truncate(false).write(true)
        .mode(0o600).custom_flags(libc::O_NOFOLLOW).open(super::socket().with_file_name("alkyon-watch.guard"))
        .map_err(|e| e.to_string())?;
    guard.try_lock().map_err(|e| format!("Cannot supervise another shell: {e}"))?;
    if UnixStream::connect(super::socket()).is_ok() { return Err("Alkyon is already running".into()); }
    let signals = Signals::block().map_err(|e| e.to_string())?;
    watch(&program, &display, &signals).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crash_limit_slides_instead_of_resetting_the_whole_window() {
        let mut crashes = Crashes::default();
        let start = Instant::now();
        for (seconds, count) in [(0, 1), (55, 2), (60, 2), (61, LIMIT), (122, 1)] {
            assert_eq!(crashes.record(start + Duration::from_secs(seconds)), count);
        }
    }
}
