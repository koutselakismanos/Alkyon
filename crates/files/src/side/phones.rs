//! A phone plugged in over USB while GVfs can't read phones yet, which installs that.

use std::path::{Path, PathBuf};

/// What a phone plugged in over USB needs before GVfs can read it, when it does: its name in
/// Devices and the packages that teach GVfs, by the names distributions give them.
pub(super) fn waiting() -> Option<(&'static str, &'static [&'static str])> {
    let monitors = Path::new("/usr/share/gvfs/remote-volume-monitors");
    let (mut phone, mut apple) = (false, false);
    for dev in std::fs::read_dir("/sys/bus/usb/devices").ok()?.flatten() {
        let p = dev.path();
        let read = |name: &str| std::fs::read_to_string(p.join(name)).unwrap_or_default().trim().to_string();
        // An interface: still images (MTP and PTP), or one that calls itself MTP.
        if p.join("bInterfaceClass").exists() {
            phone |= read("bInterfaceClass") == "06" || read("interface").eq_ignore_ascii_case("MTP");
        } else if read("idVendor") == "05ac" && read("idProduct").starts_with("12") {
            apple = true;
        }
    }
    if apple && !monitors.join("afc.monitor").exists() {
        return Some(("iPhone", &["gvfs-afc", "gvfs-backends"]));
    }
    if phone && !monitors.join("mtp.monitor").exists() {
        return Some(("Phone", &["gvfs-mtp", "gvfs-backends"]));
    }
    None
}

/// The folders USB devices show up in, to notice a phone being plugged in.
pub(super) fn usb_buses() -> Vec<PathBuf> {
    std::fs::read_dir("/dev/bus/usb").map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

/// Installs `names` that the distribution has and aren't installed, through PackageKit.
pub(super) async fn install(names: &[&str]) -> Result<(), String> {
    let found = kit::pk::resolve(names, kit::pk::FILTER_NONE).await?;
    let ids: Vec<String> = found.iter().filter(|p| !p.installed()).map(|p| p.id.clone()).collect();
    if ids.is_empty() {
        return if found.is_empty() { Err("This system has no package for it".into()) } else { Ok(()) };
    }
    kit::pk::install(&ids, kit::pk::ONLY_TRUSTED, |_| {}).await.map(|_| ())
}
