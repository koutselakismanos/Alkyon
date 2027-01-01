use gtk::gio;
use std::ffi::OsStr;

pub fn spawn(argv: &[&OsStr], flags: gio::SubprocessFlags) -> Result<gio::Subprocess, gtk::glib::Error> {
    launcher(flags).spawn(argv)
}

/// As [`spawn`], started in the directory `dir`.
pub fn spawn_in(dir: &std::path::Path, argv: &[&OsStr], flags: gio::SubprocessFlags) -> Result<gio::Subprocess, gtk::glib::Error> {
    let launcher = launcher(flags);
    launcher.set_cwd(dir);
    launcher.spawn(argv)
}

/// Children are told to stop when the shell dies.
fn launcher(flags: gio::SubprocessFlags) -> gio::SubprocessLauncher {
    let launcher = gio::SubprocessLauncher::new(flags);
    // SAFETY: runs between fork and exec and only calls prctl, which is async-signal-safe.
    launcher.set_child_setup(|| unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    });
    launcher
}
