//! Downloads, whatever saves them: everything new in the Downloads folder flies into Recent Files
//! on the dock, which shows how far it is, and is listed there once it's whole.

use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The name downloads report under; the dock marks Recent Files with it.
pub const NAME: &str = "Downloads";
/// Browsers rename a file they just began: its name is right after this long.
const NAMED: Duration = Duration::from_millis(300);
/// A download that hasn't grown for this long is paused or left behind.
const STALLED: Duration = Duration::from_secs(30);
/// How often to look in Firefox's list for a size it hasn't written down yet.
const TRIES: u8 = 15;
const PARTIAL: [&str; 6] = [".part", ".crdownload", ".opdownload", ".partial", ".download", ".wkdownload"];

/// A name without the ending a browser gives a file it is still writing.
fn whole(name: &str) -> Option<&str> {
    PARTIAL.iter().find_map(|end| name.strip_suffix(end)).filter(|s| !s.is_empty())
}

/// What the finished file will be called, as far as the unfinished one tells.
fn title(name: &str) -> Option<String> {
    let Some(stem) = whole(name) else { return Some(name.to_string()) };
    if stem.strip_prefix("Unconfirmed ").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    // Firefox: "report.Vgd2qiSI.zip.part".
    if name.ends_with(".part") {
        let parts: Vec<&str> = stem.split('.').collect();
        if let Some(i) = (1..parts.len()).rev().find(|i| parts[*i].len() == 8 && parts[*i].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')) {
            return Some([&parts[..i], &parts[i + 1..]].concat().join("."));
        }
    }
    Some(stem.to_string())
}

/// Shortens a long name in the middle, so its ending and what follows it stay readable.
fn short(name: &str) -> String {
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= 22 {
        return name.to_string();
    }
    letters[..12].iter().chain(&['…']).chain(&letters[letters.len() - 9..]).collect()
}

struct Load {
    title: Option<String>,
    since: Instant,
    grew: Instant,
    bytes: u64,
    total: Option<u64>,
    /// Came in while we watched and hasn't flown yet.
    fresh: bool,
    /// Where the pointer was when it began (global), once known.
    from: Option<(f64, f64)>,
    tries: u8,
}

/// A download that is over: its name, whether it took a while, and whether it still has to fly.
#[derive(Debug, PartialEq)]
struct Ended {
    name: String,
    long: bool,
    fresh: bool,
    from: Option<(f64, f64)>,
}

/// What the dock shows while something is on its way.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub text: String,
    /// 0..1, or nothing when a download doesn't tell how big it will be.
    pub done: Option<f64>,
}

/// The files being written, by the name they have on disk.
#[derive(Default)]
struct Loads(HashMap<String, Load>);

impl Loads {
    fn began(&mut self, name: &str, fresh: bool, now: Instant) -> bool {
        if name.is_empty() || name.starts_with('.') || self.0.contains_key(name) {
            return false;
        }
        self.0.insert(name.to_string(), Load { title: title(name), since: now, grew: now, bytes: 0, total: None, fresh, from: None, tries: 0 });
        true
    }

    fn sized(&mut self, name: &str, bytes: u64, now: Instant) {
        if let Some(l) = self.0.get_mut(name)
            && l.bytes != bytes
        {
            (l.bytes, l.grew) = (bytes, now);
        }
    }

    fn end(name: &str, l: Load, now: Instant) -> Ended {
        Ended { name: name.to_string(), long: now.duration_since(l.since) >= kit::done::LONG, fresh: l.fresh, from: l.from }
    }

    fn renamed(&mut self, from: &str, to: &str, now: Instant) -> Option<Ended> {
        let mut l = self.0.remove(from)?;
        if whole(to).is_some() {
            l.title = title(to).or(l.title);
            self.0.insert(to.to_string(), l);
            return None;
        }
        // The empty file that held the name.
        self.0.remove(to);
        if to.starts_with('.') || whole(from).is_none() {
            return None;
        }
        Some(Self::end(to, l, now))
    }

    /// Whoever wrote `name` closed it. Only files written under their own name end like this.
    fn closed(&mut self, name: &str, now: Instant) -> Option<Ended> {
        if whole(name).is_some() || self.0.get(name)?.bytes == 0 {
            return None;
        }
        self.0.remove(name).map(|l| Self::end(name, l, now))
    }

    fn running(&self, now: Instant) -> impl Iterator<Item = (&String, &Load)> {
        self.0.iter().filter(move |(name, l)| (l.bytes > 0 || whole(name).is_some()) && now.duration_since(l.since) >= NAMED && now.duration_since(l.grew) < STALLED)
    }

    /// Takes the ones that should fly in now: what to call each and where it began.
    fn departing(&mut self, now: Instant) -> Vec<(String, Option<(f64, f64)>)> {
        let due: Vec<String> = self.running(now).filter(|(_, l)| l.fresh).map(|(n, _)| n.clone()).collect();
        due.iter().filter_map(|n| {
            let l = self.0.get_mut(n)?;
            l.fresh = false;
            Some((l.title.clone().unwrap_or_default(), l.from))
        }).collect()
    }

    fn progress(&self, now: Instant) -> Option<Progress> {
        let (mut count, mut bytes, mut total, mut name) = (0, 0, Some(0u64), None);
        for (_, l) in self.running(now) {
            count += 1;
            bytes += l.bytes;
            total = total.zip(l.total).map(|(a, b)| a + b.max(l.bytes));
            name = l.title.clone();
        }
        let done = total.filter(|t| *t > 0).map(|t| bytes as f64 / t as f64);
        let what = match count {
            0 => return None,
            1 => name.map_or_else(|| "Downloading".into(), |n| short(&n)),
            n => format!("{n} downloads"),
        };
        let how = done.map_or_else(|| glib::format_size(bytes).to_string(), |d| format!("{}%", (d * 100.0).floor()));
        Some(Progress { text: format!("{what} · {how}"), done })
    }
}

/// What Firefox, and the browsers made from it, wrote in a profile about unfinished downloads:
/// the partial file's name, the file's own, and its size.
fn firefox(text: &str) -> Vec<(String, String, Option<u64>)> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else { return Vec::new() };
    let file = |v: &serde_json::Value| Path::new(v.as_str()?).file_name().map(|n| n.to_string_lossy().into_owned());
    json["list"].as_array().into_iter().flatten().filter_map(|d| {
        Some((file(&d["target"]["partFilePath"])?, file(&d["target"]["path"])?, d["totalBytes"].as_u64()))
    }).collect()
}

fn firefox_lists() -> Vec<(String, String, Option<u64>)> {
    const HOMES: [&str; 8] = [
        ".mozilla/firefox", ".config/mozilla/firefox", ".var/app/org.mozilla.firefox/.mozilla/firefox", ".var/app/org.mozilla.firefox/config/mozilla/firefox",
        ".librewolf", ".var/app/io.gitlab.librewolf-community/.librewolf", ".zen", ".var/app/app.zen_browser.zen/.zen",
    ];
    let home = glib::home_dir();
    HOMES.iter().filter_map(|h| std::fs::read_dir(home.join(h)).ok()).flatten().flatten()
        .filter_map(|profile| std::fs::read_to_string(profile.path().join("downloads.json")).ok())
        .flat_map(|text| firefox(&text)).collect()
}

struct Watch {
    dir: PathBuf,
    loads: RefCell<Loads>,
    ticking: std::cell::Cell<bool>,
    _monitor: gio::FileMonitor,
}

thread_local! {
    static WATCH: RefCell<Option<Rc<Watch>>> = const { RefCell::new(None) };
}

/// Lists a file under recent files everywhere, unless the desktop keeps none.
pub fn remember(path: &Path) {
    if gtk::Settings::default().is_some_and(|s| s.is_gtk_recent_files_enabled()) {
        let kind = gio::content_type_guess(Some(path), None).0;
        let kind = gio::content_type_get_mime_type(&kind).unwrap_or(kind);
        let about = gtk::RecentData::new(None, None, &kind, "Alkyon", "alkyon-files %u", &[], false);
        gtk::RecentManager::default().add_full(&gio::File::for_path(path).uri(), &about);
    }
}

fn icon(name: &str) -> gio::Icon {
    gio::content_type_get_icon(&gio::content_type_guess(Some(Path::new(name)), None).0)
}

impl Watch {
    /// Notes where the pointer is, as what was clicked is still under it. Files copying into the
    /// folder is not a download.
    fn locate(self: &Rc<Self>, name: String) {
        let me = self.clone();
        glib::spawn_future_local(async move {
            let (at, files) = gio::spawn_blocking(|| {
                let front = kit::wm::windows().into_iter().find(|w| w.focused);
                (kit::wm::pointer(), front.is_some_and(|w| w.app_id == "dev.alkyon.Files"))
            }).await.unwrap_or_default();
            if let Some(l) = me.loads.borrow_mut().0.get_mut(&name) {
                l.from = at;
                l.fresh &= !files || whole(&name).is_some();
            }
            glib::timeout_future(NAMED).await;
            me.tick();
        });
    }

    fn ended(&self, end: Ended) {
        let path = self.dir.join(&end.name);
        if path.is_dir() {
            return;
        }
        remember(&path);
        if end.fresh {
            crate::dock::arrive(end.from, 64.0, Some(icon(&end.name)));
        } else {
            crate::dock::swallow();
        }
        if end.long {
            kit::done::notify(NAME, "", "Download finished", &end.name);
        }
    }

    fn show(&self) {
        crate::dock::loading(self.loads.borrow().progress(Instant::now()));
    }

    /// Follows what is running once a second, and stops when nothing is.
    fn tick(self: &Rc<Self>) {
        for (name, from) in self.loads.borrow_mut().departing(Instant::now()) {
            crate::dock::arrive(from, 64.0, Some(icon(&name)));
        }
        self.show();
        if self.ticking.get() || self.loads.borrow().progress(Instant::now()).is_none() {
            return;
        }
        self.ticking.set(true);
        let me = self.clone();
        glib::spawn_future_local(async move {
            loop {
                me.measure().await;
                let more = me.loads.borrow().progress(Instant::now()).is_some();
                me.show();
                if !more {
                    break;
                }
                glib::timeout_future(Duration::from_secs(1)).await;
            }
            me.ticking.set(false);
        });
    }

    async fn measure(&self) {
        let (names, ask): (Vec<String>, bool) = {
            let mut loads = self.loads.borrow_mut();
            let mut ask = false;
            for (_, l) in loads.0.iter_mut().filter(|(n, l)| n.ends_with(".part") && l.total.is_none() && l.tries < TRIES) {
                l.tries += 1;
                ask = true;
            }
            (loads.0.keys().cloned().collect(), ask)
        };
        let dir = self.dir.clone();
        let (sizes, lists) = gio::spawn_blocking(move || {
            let sizes: Vec<_> = names.into_iter().filter_map(|n| std::fs::metadata(dir.join(&n)).ok().map(|m| (n, m.len()))).collect();
            (sizes, if ask { firefox_lists() } else { Vec::new() })
        }).await.unwrap_or_default();
        let (mut loads, now) = (self.loads.borrow_mut(), Instant::now());
        for (name, size) in sizes {
            loads.sized(&name, size, now);
        }
        for (part, name, total) in lists {
            if let Some(l) = loads.0.get_mut(&part) {
                (l.title, l.total) = (Some(name), total);
            }
        }
    }
}

/// Watches the downloads folder, never the home folder standing in for a missing one.
pub fn start() {
    let Some(dir) = glib::user_special_dir(glib::UserDirectory::Downloads).filter(|d| *d != glib::home_dir() && d.is_dir()) else { return };
    let Ok(monitor) = gio::File::for_path(&dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    monitor.set_rate_limit(800);
    monitor.connect_changed(move |_, file, other, event| {
        use gio::FileMonitorEvent as E;
        let Some(w) = WATCH.with(|w| w.borrow().clone()) else { return };
        let name = |f: &gio::File| f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default();
        let (this, now) = (name(file), Instant::now());
        let size = || file.path().and_then(|p| p.symlink_metadata().ok()).filter(|m| m.is_file()).map(|m| m.len());
        let ended = match event {
            E::Created => {
                if size().is_some() && w.loads.borrow_mut().began(&this, true, now) {
                    w.locate(this);
                }
                None
            }
            E::Changed => {
                // A partial file we didn't see begin: the shell started after it.
                let begun = whole(&this).is_some() && w.loads.borrow_mut().began(&this, false, now);
                if let Some(size) = size() {
                    w.loads.borrow_mut().sized(&this, size, now);
                }
                if begun {
                    glib::timeout_add_local_once(NAMED, { let w = w.clone(); move || w.tick() });
                } else {
                    w.tick();
                }
                None
            }
            E::ChangesDoneHint => {
                if let Some(size) = size() {
                    w.loads.borrow_mut().sized(&this, size, now);
                }
                w.loads.borrow_mut().closed(&this, now)
            }
            E::Renamed => other.and_then(|to| w.loads.borrow_mut().renamed(&this, &name(to), now)),
            E::Deleted | E::MovedOut => {
                w.loads.borrow_mut().0.remove(&this);
                None
            }
            _ => return,
        };
        if let Some(end) = ended {
            w.ended(end);
        }
        w.show();
    });
    WATCH.with(|w| *w.borrow_mut() = Some(Rc::new(Watch { dir, loads: RefCell::default(), ticking: Default::default(), _monitor: monitor })));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn an_unfinished_file_tells_its_name() {
        assert_eq!(title("harbour-50.Vgd2qiSI.zip.part").as_deref(), Some("harbour-50.zip"));
        assert_eq!(title("a.tar.Vgd2qiSI.gz.part").as_deref(), Some("a.tar.gz"));
        assert_eq!(title("notes.zip.part").as_deref(), Some("notes.zip"));
        assert_eq!(title("film.mkv.crdownload").as_deref(), Some("film.mkv"));
        assert_eq!(title("Unconfirmed 616504.crdownload"), None);
        assert_eq!(title("plain.iso").as_deref(), Some("plain.iso"));
        assert_eq!(short("Harbour at dawn.zip"), "Harbour at dawn.zip");
        assert_eq!(short("Fedora-Workstation-Live-44.x86_64.iso"), "Fedora-Works…86_64.iso");
    }

    #[test]
    fn a_firefox_download_flies_once_and_ends_with_its_own_name() {
        let (mut l, t) = (Loads::default(), Instant::now());
        // The empty file that holds the name, then the partial one.
        l.began("a.zip", true, t);
        l.began("a.Vgd2qiSI.zip.part", true, t);
        assert!(l.departing(at(t, 100)).is_empty(), "its name may still change");
        assert_eq!(l.departing(at(t, 400)), [("a.zip".to_string(), None)]);
        assert!(l.departing(at(t, 500)).is_empty());
        assert_eq!(l.closed("a.zip", at(t, 500)), None);
        l.sized("a.Vgd2qiSI.zip.part", 50, at(t, 900));
        assert_eq!(l.progress(at(t, 900)), Some(Progress { text: format!("a.zip · {}", glib::format_size(50)), done: None }));
        l.0.get_mut("a.Vgd2qiSI.zip.part").unwrap().total = Some(200);
        assert_eq!(l.progress(at(t, 900)), Some(Progress { text: "a.zip · 25%".into(), done: Some(0.25) }));
        assert_eq!(l.renamed("a.Vgd2qiSI.zip.part", "a.zip", at(t, 20_000)), Some(Ended { name: "a.zip".into(), long: true, fresh: false, from: None }));
        assert!(l.0.is_empty());
    }

    #[test]
    fn a_quick_download_still_flies_when_it_ends() {
        let (mut l, t) = (Loads::default(), Instant::now());
        l.began("Unconfirmed 12.crdownload", true, t);
        assert_eq!(l.renamed("Unconfirmed 12.crdownload", "b.pdf.crdownload", at(t, 50)), None);
        assert_eq!(l.renamed("b.pdf.crdownload", "b.pdf", at(t, 90)), Some(Ended { name: "b.pdf".into(), long: false, fresh: true, from: None }));
    }

    #[test]
    fn a_file_written_under_its_own_name_ends_when_closed() {
        let (mut l, t) = (Loads::default(), Instant::now());
        l.began("disk.iso", true, t);
        assert!(l.progress(at(t, 400)).is_none(), "nothing in it yet");
        l.sized("disk.iso", 9, at(t, 400));
        assert_eq!(l.departing(at(t, 400)).len(), 1);
        assert!(l.closed("disk.iso", at(t, 900)).is_some_and(|e| e.name == "disk.iso" && !e.long));
    }

    #[test]
    fn hidden_moved_and_stopped_files_are_no_downloads() {
        let (mut l, t) = (Loads::default(), Instant::now());
        assert!(!l.began(".goutputstream-X", true, t));
        assert_eq!(l.renamed("old.txt", "new.txt", t), None);
        l.began("c.part", true, t);
        assert!(l.progress(at(t, 1000)).is_some());
        assert!(l.progress(at(t, 31_000)).is_none(), "it stopped growing");
    }

    #[test]
    fn several_downloads_share_one_line() {
        let (mut l, t) = (Loads::default(), Instant::now());
        for (name, bytes, total) in [("a.part", 30, 100), ("b.part", 30, 20)] {
            l.began(name, true, t);
            l.sized(name, bytes, t);
            l.0.get_mut(name).unwrap().total = Some(total);
        }
        let p = l.progress(at(t, 400)).unwrap();
        assert!(p.text.starts_with("2 downloads · 46%") && p.done.unwrap() < 1.0);
    }

    #[test]
    fn firefox_writes_down_how_big_a_download_will_be() {
        let text = r#"{"list":[{"source":{"url":"http://x/a.zip"},"target":{"path":"/h/Downloads/a.zip","partFilePath":"/h/Downloads/a.Vgd2qiSI.zip.part"},"totalBytes":50000000},{"target":"/h/b.zip"}]}"#;
        assert_eq!(firefox(text), [("a.Vgd2qiSI.zip.part".to_string(), "a.zip".to_string(), Some(50_000_000))]);
        assert!(firefox("{").is_empty());
    }
}
