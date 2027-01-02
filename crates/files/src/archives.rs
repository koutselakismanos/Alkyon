//! Archives in Files: extracting with a double click, making them, the progress on their icons,
//! and the two cards. The desktop starts Files just for a card, with `--sheet`.

use crate::ops::{self, Plan};
use gtk::{gio, glib, prelude::*};
use kit::archive::{self, Kind, Order, Secret};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

thread_local! {
    /// How far each archive being extracted or made is, 0 to 1.
    static AT: RefCell<HashMap<PathBuf, f64>> = RefCell::default();
    static BARS: RefCell<Vec<glib::WeakRef<gtk::DrawingArea>>> = const { RefCell::new(Vec::new()) };
    /// A card asked for by `--sheet`: the layer it sits in, and what ends the process once it's gone.
    static CARD: RefCell<Option<(gtk::Overlay, glib::MainLoop)>> = const { RefCell::new(None) };
}

/// The bar over an item's icon, the image beside it. It takes no room and shows only while the
/// item's archive is being extracted or made.
pub fn bar() -> gtk::DrawingArea {
    let bar = gtk::DrawingArea::new();
    bar.set_can_target(false);
    bar.set_visible(false);
    bar.set_draw_func(|bar, cr, w, h| {
        let Some(part) = kit::tag::get::<PathBuf>(bar, "alkyon-path").and_then(|p| AT.with(|at| at.borrow().get(&p).copied())) else { return };
        let Some(image) = bar.parent().and_then(|p| p.first_child()).and_downcast::<gtk::Image>() else { return };
        let px = image.pixel_size() as f64;
        let (bw, bh) = ((px * 0.8).round().max(18.0), (px * 0.09).round().clamp(5.0, 8.0));
        let (x, y) = (((w as f64 - bw) / 2.0).round(), ((h as f64 + px) / 2.0 - bh).min(h as f64 - bh).round());
        let pill = |x: f64, y: f64, w: f64, h: f64| {
            use std::f64::consts::FRAC_PI_2;
            cr.new_sub_path();
            cr.arc(x + w - h / 2.0, y + h / 2.0, h / 2.0, -FRAC_PI_2, FRAC_PI_2);
            cr.arc(x + h / 2.0, y + h / 2.0, h / 2.0, FRAC_PI_2, 3.0 * FRAC_PI_2);
            cr.close_path();
            let _ = cr.fill();
        };
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.8);
        pill(x, y, bw, bh);
        let (x, y, bw, bh) = (x + 1.5, y + 1.5, bw - 3.0, bh - 3.0);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        pill(x, y, bh + (bw - bh) * part, bh);
    });
    BARS.with(|b| {
        let mut b = b.borrow_mut();
        b.retain(|w| w.upgrade().is_some());
        b.push(bar.downgrade());
    });
    bar
}

/// Says whose icon `bar` is over.
pub fn mark(bar: &gtk::DrawingArea, path: Option<PathBuf>) {
    bar.set_visible(path.as_ref().is_some_and(|p| AT.with(|at| at.borrow().contains_key(p))));
    kit::tag::set(bar, "alkyon-path", path.unwrap_or_default());
    bar.queue_draw();
}

pub fn show(path: &Path, part: f64) {
    AT.with(|at| at.borrow_mut().insert(path.to_path_buf(), part));
    redraw(path, true);
}

pub fn hide(path: &Path) {
    AT.with(|at| at.borrow_mut().remove(path));
    redraw(path, false);
}

fn redraw(path: &Path, on: bool) {
    let bars: Vec<gtk::DrawingArea> = BARS.with(|b| b.borrow().iter().filter_map(glib::WeakRef::upgrade).collect());
    for bar in bars.iter().filter(|b| kit::tag::get::<PathBuf>(*b, "alkyon-path").is_some_and(|p| p == path)) {
        bar.set_visible(on);
        bar.queue_draw();
    }
}

/// Whether a double click on an item extracts it. `local` is a file on this computer, not in
/// the trash.
pub fn extracts(name: &str, folder: bool, local: bool) -> bool {
    !folder && local && archive::opens(name)
}

/// Extracts each archive beside itself, one after another.
pub fn extract(files: Vec<gio::File>) {
    next(files.into_iter().filter_map(|f| f.path()).collect());
}

fn next(mut queue: VecDeque<PathBuf>) {
    // One already being extracted is left to it.
    while let Some(path) = queue.pop_front() {
        if !AT.with(|at| at.borrow().contains_key(&path)) {
            return unpack(path, None, queue);
        }
    }
}

/// Extracts `path`, asking for its password if it has one; the rest go on once that's over.
fn unpack(path: PathBuf, password: Option<Secret>, rest: VecDeque<PathBuf>) {
    let from = path.clone();
    let plan = Plan::Archive(Box::new(move |cancel, progress| archive::extract(&from, password, cancel, progress)));
    ops::run_on("Extracting", path.clone(), plan, move |locked| match locked {
        Some(again) => {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            password_card(&name, again, move |typed| match typed {
                Some(typed) => unpack(path, Some(Secret::new(typed)), rest),
                None => next(rest),
            });
        }
        None => next(rest),
    });
}

/// The folder the files are all in, and their paths, if they're on this computer.
fn local(files: &[gio::File]) -> Option<(PathBuf, Vec<PathBuf>)> {
    let dir = files.first()?.parent()?;
    let paths: Vec<PathBuf> = files.iter().filter(|f| f.is_native() && f.parent().is_some_and(|p| p.equal(&dir))).filter_map(|f| f.path()).collect();
    (paths.len() == files.len()).then_some((dir.path()?, paths))
}

const ONE_FOLDER: &str = "Compressing works on local files in one folder";
const NO_TOOL: &str = "Compressing needs 7-Zip (install 7zip)";

/// "Compress": a zip at once, named in place.
pub fn compress(files: Vec<gio::File>) {
    let Some((dir, paths)) = local(&files) else { return crate::toast(ONE_FOLDER) };
    match Order::plain(&paths) {
        Ok(order) => make(&dir, &paths, order, true),
        Err(why) => crate::toast(&why),
    }
}

/// "Compress As…": the card first.
pub fn compress_as(files: Vec<gio::File>) {
    let Some((dir, paths)) = local(&files) else { return crate::toast(ONE_FOLDER) };
    let files = paths.clone();
    compress_card(&files, move |order| {
        if let Some(order) = order {
            make(&dir, &paths, order, false);
        }
    });
}

fn make(dir: &Path, files: &[PathBuf], mut order: Order, rename: bool) {
    for (members, stem) in order.groups(files) {
        let out = match archive::reserve(dir, &stem, order.kind) {
            Ok(out) => out,
            Err(why) => return crate::toast(&why),
        };
        let password = (!order.password.is_empty()).then(|| Secret::new(&order.password));
        let to = out.clone();
        let plan = Plan::Archive(Box::new(move |cancel, progress| archive::compress(&members, &to, password, cancel, progress).map(|()| to)));
        ops::run_on("Compressing", out.clone(), plan, move |_| {
            if rename && out.exists() {
                crate::rename_later(&gio::File::for_path(&out));
            }
        });
    }
    kit::secret::wipe(&mut std::mem::take(&mut order.password).into_bytes());
}

/// Runs `done` with what was answered, once: nothing when the card closes without an answer.
fn answering<T: 'static>(sheet: &ops::Sheet, done: impl FnOnce(Option<T>) + 'static) -> Rc<dyn Fn(T)> {
    let done = Rc::new(Cell::new(Some(done)));
    let closed = done.clone();
    sheet.connect_close_request(move |_| {
        if let Some(done) = closed.take() {
            done(None);
        }
        glib::Propagation::Proceed
    });
    let sheet = sheet.clone();
    Rc::new(move |answer| {
        if let Some(done) = done.take() {
            done(Some(answer));
            sheet.close();
        }
    })
}

/// Asks for the password of the archive `name`; `again` when the last one was wrong.
fn password_card(name: &str, again: bool, done: impl FnOnce(Option<&str>) + 'static) {
    let detail = if again { "That password didn't work. Type it again." } else { "It's protected. Type its password to extract it." };
    let (w, body, buttons) = ops::dialog(&format!("Extract “{name}”"), detail);
    let entry = gtk::PasswordEntry::new();
    entry.add_css_class("search");
    entry.set_show_peek_icon(true);
    body.append(&entry);
    let cancel = kit::ui::button("Cancel", "");
    let ok = kit::ui::button("Extract", "accent");
    ok.set_sensitive(false);
    buttons.append(&cancel);
    buttons.append(&ok);
    let ww = w.clone();
    cancel.connect_clicked(move |_| ww.close());
    let button = ok.clone();
    entry.connect_changed(move |e| button.set_sensitive(!e.text().is_empty()));
    let answer = answering::<glib::GString>(&w, move |typed| done(typed.as_deref()));
    let typed = entry.clone();
    let commit = move || {
        if !typed.text().is_empty() {
            answer(typed.text());
            typed.set_text("");
        }
    };
    let c = commit.clone();
    ok.connect_clicked(move |_| c());
    entry.connect_activate(move |_| commit());
    w.present();
    // After the sheet has put the focus on its first control.
    glib::idle_add_local_once(move || {
        entry.grab_focus();
    });
}

/// The note under the formats, and whether what's typed can be made.
fn check(kind: Kind, name: &str, password: &str, each: bool) -> (&'static str, bool) {
    if let Some(why) = archive::refuses(kind, password) {
        return (why, false);
    }
    let note = match kind {
        Kind::Zip if !password.is_empty() => "Some computers need 7-Zip to open a locked zip.",
        Kind::Zip => "Opens anywhere.",
        Kind::Seven => "Smallest. Windows and Mac may need an app to open it.",
        Kind::Tar => "For Linux and servers.",
    };
    (note, each || !(name.trim().is_empty() || name.contains('/')))
}

/// "Compress As…" for `files`, all of one folder.
fn compress_card(files: &[PathBuf], done: impl FnOnce(Option<Order>) + 'static) {
    let kinds: Vec<Kind> = Kind::ALL.into_iter().filter(|k| k.available()).collect();
    let Some(&first) = kinds.first() else {
        crate::toast(NO_TOOL);
        return done(None);
    };
    let named = |p: Option<&Path>| p.and_then(Path::file_name).map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned());
    let title = match files {
        [one] => format!("Compress “{}”", named(Some(one))),
        _ => format!("Compress {} items", files.len()),
    };
    let (w, body, buttons) = ops::dialog(&title, &format!("Saved in {}", named(files.first().and_then(|f| f.parent()))));
    let name = gtk::Entry::new();
    name.add_css_class("search");
    name.add_css_class("ending");
    name.set_text(&archive::stem(files).replace('\n', " "));
    let ending = kit::ui::text(first.ext(), "dim");
    ending.set_halign(gtk::Align::End);
    ending.set_margin_end(14);
    ending.set_can_target(false);
    let field = gtk::Overlay::new();
    field.set_child(Some(&name));
    field.add_overlay(&ending);
    body.append(&field);
    let kind = Rc::new(Cell::new(first));
    let note = kit::ui::text("", "sub");
    note.set_wrap(true);
    note.set_max_width_chars(52);
    let password = gtk::PasswordEntry::new();
    password.add_css_class("search");
    password.set_show_peek_icon(true);
    password.set_property("placeholder-text", "Password (optional)");
    let each = kit::switch::Switch::new();
    let ok = kit::ui::button("Compress", "accent");
    let update: Rc<dyn Fn()> = {
        let (kind, name, note, password, each, ok) = (kind.clone(), name.clone(), note.clone(), password.clone(), each.clone(), ok.clone());
        Rc::new(move || {
            let kind = kind.get();
            password.set_sensitive(kind.locks());
            name.set_sensitive(!each.is_active());
            ending.set_text(kind.ext());
            let typed = if kind.locks() { password.text() } else { "".into() };
            let (says, fine) = check(kind, &name.text(), &typed, each.is_active());
            note.set_text(says);
            ok.set_sensitive(fine);
        })
    };
    let (u, k, all) = (update.clone(), kind.clone(), kinds.clone());
    let formats = kit::ui::segmented(&kinds.iter().map(|k| k.label()).collect::<Vec<_>>(), 0, move |i| {
        k.set(all[i]);
        u();
    });
    formats.set_homogeneous(true);
    body.append(&formats);
    body.append(&note);
    body.append(&password);
    if files.len() > 1 {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let label = kit::ui::text("One archive for each", "name");
        label.set_hexpand(true);
        row.append(&label);
        row.append(&each);
        body.append(&row);
    }
    let cancel = kit::ui::button("Cancel", "");
    buttons.append(&cancel);
    buttons.append(&ok);
    let ww = w.clone();
    cancel.connect_clicked(move |_| ww.close());
    let u = update.clone();
    name.connect_changed(move |_| u());
    let u = update.clone();
    password.connect_changed(move |_| u());
    let u = update.clone();
    each.connect_active_notify(move |_| u());
    update();
    let answer = answering(&w, done);
    let commit: Rc<dyn Fn()> = {
        let (name, password, each, ok) = (name.clone(), password.clone(), each.clone(), ok.clone());
        Rc::new(move || {
            if !ok.is_sensitive() {
                return;
            }
            let kind = kind.get();
            let typed = if kind.locks() { password.text().to_string() } else { String::new() };
            password.set_text("");
            answer(Order { stem: name.text().trim().to_string(), kind, each: each.is_active(), password: typed });
        })
    };
    let c = commit.clone();
    ok.connect_clicked(move |_| c());
    let c = commit.clone();
    name.connect_activate(move |_| c());
    password.connect_activate(move |_| commit());
    w.present();
    glib::idle_add_local_once(move || {
        name.grab_focus();
    });
}

/// What `--sheet` was asked.
#[derive(Debug, PartialEq)]
struct Question {
    /// Extracting, and whether the last password was wrong; else compressing.
    extract: Option<bool>,
    output: Option<String>,
    paths: Vec<PathBuf>,
}

/// `extract [--again] [--output NAME] -- PATH` or `compress [--output NAME] -- PATHS…`
fn question(args: &[OsString]) -> Option<Question> {
    let mut args = args.iter();
    let mut extract = match args.next()?.to_str()? {
        "extract" => Some(false),
        "compress" => None,
        _ => return None,
    };
    let mut output = None;
    loop {
        match args.next()?.to_str()? {
            "--again" if extract.is_some() => extract = Some(true),
            "--output" => output = Some(args.next()?.to_str()?.to_string()),
            "--" => break,
            _ => return None,
        }
    }
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
    let fits = if extract.is_some() { paths.len() == 1 } else { !paths.is_empty() };
    fits.then_some(Question { extract, output, paths })
}

/// The layer of a `--sheet` card, where there's no Files window.
pub fn layer() -> Option<gtk::Overlay> {
    CARD.with(|c| c.borrow().as_ref().map(|c| c.0.clone()))
}

/// The `--sheet` card has closed, so the process ends.
pub fn closed() {
    if let Some((_, main)) = CARD.with(|c| c.borrow().clone()) {
        main.quit();
    }
}

/// Shows one card over the screen for another program, without a Files window, and prints the
/// answer: a password, or an [`Order`]. Nothing else goes to stdout.
pub fn sheet(args: &[OsString]) -> glib::ExitCode {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    use std::io::Write;
    crate::look::take_output();
    let (Some(q), Some(mut out)) = (question(args), crate::look::output()) else {
        eprintln!("alkyon-files: --sheet extract|compress [--again] [--output NAME] -- PATH…");
        return glib::ExitCode::FAILURE;
    };
    let paths: Vec<PathBuf> = q.paths.iter().filter_map(|p| std::path::absolute(p).ok()).collect();
    if paths.len() != q.paths.len() || !paths.iter().all(|p| p.parent() == paths[0].parent()) {
        eprintln!("alkyon-files: {ONE_FOLDER}");
        return glib::ExitCode::FAILURE;
    }
    if q.extract.is_none() && !Kind::ALL.into_iter().any(Kind::available) {
        eprintln!("alkyon-files: {NO_TOOL}");
        return glib::ExitCode::FAILURE;
    }
    if gtk::init().is_err() || !gtk4_layer_shell::is_supported() {
        return glib::ExitCode::FAILURE;
    }
    let Some(display) = gtk::gdk::Display::default() else { return glib::ExitCode::FAILURE };
    kit::style::live_with(&display, crate::css, crate::art::refresh_accent);
    let monitors: Vec<gtk::gdk::Monitor> = display.monitors().iter::<gtk::gdk::Monitor>().filter_map(Result::ok).collect();
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("alkyon-sheet"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    window.set_exclusive_zone(-1);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.set_monitor(monitors.iter().find(|m| q.output.as_deref().is_some_and(|o| m.connector().as_deref() == Some(o))).or(monitors.first()));
    window.add_css_class("alkyon-dialog");
    let layer = gtk::Overlay::new();
    let under = gtk::Box::new(gtk::Orientation::Vertical, 0);
    under.set_hexpand(true);
    under.set_vexpand(true);
    layer.set_child(Some(&under));
    window.set_child(Some(&layer));
    let main = glib::MainLoop::new(None, false);
    CARD.with(|c| *c.borrow_mut() = Some((layer, main.clone())));
    window.present();
    let answered = Rc::new(Cell::new(false));
    let done = answered.clone();
    let mut say = move |text: &str| done.set(out.write_all(text.as_bytes()).and_then(|()| out.flush()).is_ok());
    match q.extract {
        Some(again) => {
            let name = paths[0].file_name().unwrap_or_default().to_string_lossy().into_owned();
            password_card(&name, again, move |typed| {
                if let Some(typed) = typed {
                    say(&format!("{typed}\n"));
                }
            });
        }
        None => compress_card(&paths, move |order| {
            if let Some(order) = order {
                say(&order.write());
            }
        }),
    }
    main.run();
    if answered.get() { glib::ExitCode::SUCCESS } else { glib::ExitCode::FAILURE }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_extracts_only_archives_on_this_computer() {
        assert!(extracts("a.zip", false, true) && extracts("a.tar.gz", false, true));
        assert!(!extracts("a.zip", true, true), "a folder named like one");
        assert!(!extracts("a.zip", false, false), "in the trash, or far away");
        assert!(!extracts("a.deb", false, true) && !extracts("a.txt", false, true));
    }

    #[test]
    fn a_sheet_is_asked_for_by_name_and_paths() {
        let ask = |words: &[&str]| question(&words.iter().map(OsString::from).collect::<Vec<_>>());
        assert_eq!(ask(&["extract", "--again", "--output", "DP-1", "--", "/d/--a.zip"]), Some(Question { extract: Some(true), output: Some("DP-1".into()), paths: vec!["/d/--a.zip".into()] }));
        assert_eq!(ask(&["compress", "--", "/d/a", "/d/b"]), Some(Question { extract: None, output: None, paths: vec!["/d/a".into(), "/d/b".into()] }));
        for bad in [&["extract", "--", "a", "b"][..], &["compress", "--"], &["compress", "/d/a"], &["compress", "--again", "--", "a"], &["open", "--", "a"], &[]] {
            assert_eq!(ask(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_card_says_what_can_be_made() {
        assert_eq!(check(Kind::Zip, "Trip", "", false), ("Opens anywhere.", true));
        assert!(!check(Kind::Zip, " ", "", false).1 && !check(Kind::Seven, "a/b", "", false).1);
        assert!(check(Kind::Seven, "", "", true).1, "each is named after its file");
        assert!(!check(Kind::Zip, "Trip", "λέξη", false).1);
    }
}
