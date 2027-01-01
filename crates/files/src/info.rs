use crate::pane::{file_of, is_dir, kind, size_text, target_of, when};
use gtk::{gio, glib, pango, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const ART_WIDTH: f64 = 260.0;
const ART_HEIGHT: f64 = 200.0;

thread_local! {
    static DETAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub struct Info {
    pub root: gtk::Box,
    body: gtk::Box,
    busy: RefCell<Option<Arc<AtomicBool>>>,
}

fn tile(body: &gtk::Box, class: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.add_css_class("info-tile");
    if !class.is_empty() {
        b.add_css_class(class);
    }
    body.append(&b);
    b
}

/// The tile at the top: a picture, the name under it, and what it is. Returns that last line.
fn head(body: &gtk::Box, picture: &impl IsA<gtk::Widget>, name: &str, kind: &str) -> gtk::Label {
    let b = tile(body, "head");
    b.set_spacing(4);
    picture.add_css_class("info-art");
    b.append(picture);
    let t = kit::ui::text(name, "name big");
    t.set_wrap(true);
    t.set_wrap_mode(pango::WrapMode::WordChar);
    t.set_max_width_chars(20);
    t.set_selectable(true);
    t.set_xalign(0.5);
    t.set_justify(gtk::Justification::Center);
    b.append(&t);
    let k = kit::ui::text(kind, "sub");
    k.set_xalign(0.5);
    k.set_wrap(true);
    k.set_max_width_chars(26);
    k.set_justify(gtk::Justification::Center);
    k.set_visible(!kind.is_empty());
    b.append(&k);
    k
}

/// The room a wide picture of `w` by `h` takes in the head tile.
fn fitted(w: i32, h: i32) -> (i32, i32) {
    let scale = (ART_WIDTH / f64::from(w.max(1))).min(ART_HEIGHT / f64::from(h.max(1)));
    ((f64::from(w) * scale).round().max(1.0) as i32, (f64::from(h) * scale).round().max(1.0) as i32)
}

/// A picture shown as wide as the tile, `icon` standing in until it's read.
fn wide(icon: &gtk::Image, size: (i32, i32)) -> (gtk::Overlay, gtk::Picture) {
    let holder = gtk::Overlay::new();
    let (w, h) = fitted(size.0, size.1);
    holder.set_size_request(w, h);
    holder.set_halign(gtk::Align::Center);
    holder.set_overflow(gtk::Overflow::Hidden);
    holder.add_css_class("info-picture");
    icon.set_pixel_size(w.min(h).min(96));
    holder.set_child(Some(icon));
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Cover);
    holder.add_overlay(&picture);
    (holder, picture)
}

/// Open, Look and (for files) Send, side by side.
fn actions(body: &gtk::Box, send: bool) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_homogeneous(true);
    for (glyph, label, action) in [("open_in_new", "Open", "win.open"), ("visibility", "Look", "win.look"), ("share", "Send", "win.send")] {
        if action == "win.send" && !send {
            continue;
        }
        let b = gtk::Button::new();
        b.add_css_class("info-act");
        let face = gtk::Box::new(gtk::Orientation::Vertical, 2);
        face.append(&kit::ui::sym(glyph));
        face.append(&gtk::Label::new(Some(label)));
        b.set_child(Some(&face));
        b.set_action_name(Some(action));
        row.append(&b);
    }
    body.append(&row);
}

/// A "Details" row at the foot of `tile`, and what it opens. It stays open or shut while Files runs.
fn details(tile: &gtk::Box) -> gtk::Box {
    let button = gtk::Button::new();
    button.add_css_class("info-more");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let l = kit::ui::text("Details", "sub");
    l.set_hexpand(true);
    row.append(&l);
    row.append(&kit::ui::sym("expand_more"));
    button.set_child(Some(&row));
    let inside = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let rev = gtk::Revealer::new();
    rev.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    rev.set_transition_duration(240);
    rev.set_child(Some(&inside));
    rev.set_reveal_child(DETAILS.get());
    if DETAILS.get() {
        button.add_css_class("open");
    }
    let r = rev.clone();
    button.connect_clicked(move |b| {
        let open = !r.reveals_child();
        DETAILS.set(open);
        r.set_reveal_child(open);
        if open {
            b.add_css_class("open");
        } else {
            b.remove_css_class("open");
        }
    });
    tile.append(&button);
    tile.append(&rev);
    inside
}

fn line(tile: &gtk::Box, label: &str, value: &str) -> gtk::Label {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    b.add_css_class("fact");
    let l = kit::ui::text(label, "sub");
    l.set_valign(gtk::Align::Start);
    b.append(&l);
    let v = kit::ui::text(value, "value");
    v.set_hexpand(true);
    v.set_wrap(true);
    v.set_wrap_mode(pango::WrapMode::WordChar);
    // A long value takes more lines, never a wider panel.
    v.set_max_width_chars(16);
    v.set_selectable(true);
    v.set_xalign(1.0);
    v.set_justify(gtk::Justification::Right);
    b.append(&v);
    tile.append(&b);
    v
}

pub fn mode(m: u32) -> String {
    let bits = [(0o400, 'r'), (0o200, 'w'), (0o100, 'x'), (0o040, 'r'), (0o020, 'w'), (0o010, 'x'), (0o004, 'r'), (0o002, 'w'), (0o001, 'x')];
    let s: String = bits.iter().map(|(b, c)| if m & b != 0 { *c } else { '-' }).collect();
    format!("{s}  ({:o})", m & 0o7777)
}

impl Info {
    pub fn new() -> Rc<Info> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("info");
        root.set_size_request(300, -1);
        // Its values fill their tiles, but the panel keeps its width.
        root.set_hexpand(false);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_vexpand(true);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        scroll.set_child(Some(&body));
        root.append(&scroll);
        Rc::new(Info { root, body, busy: RefCell::new(None) })
    }

    pub fn show(&self, infos: &[gio::FileInfo], here: &gio::File) {
        if let Some(b) = self.busy.borrow_mut().take() {
            b.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        kit::ui::clear(&self.body);
        let trash = crate::ops::is_trash(here);
        match infos {
            [] => {
                let f = here.clone();
                let picture = gtk::Image::new();
                crate::art::set(&picture, &f, 128);
                let name = f.query_info("standard::display-name", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>).map(|i| i.display_name().to_string()).unwrap_or_default();
                head(&self.body, &picture, &name, "");
                let mut kind = None;
                if let Ok(fs) = f.query_filesystem_info("filesystem::free,filesystem::size,filesystem::type", None::<&gio::Cancellable>) {
                    let free = fs.attribute_uint64("filesystem::free");
                    let size = fs.attribute_uint64("filesystem::size");
                    if size > 0 {
                        let space = tile(&self.body, "");
                        line(&space, "Free space", &format!("{} of {}", size_text(free), size_text(size)));
                        let bar = gtk::ProgressBar::new();
                        bar.set_fraction(1.0 - free as f64 / size as f64);
                        bar.set_margin_top(4);
                        bar.set_margin_bottom(6);
                        space.append(&bar);
                    }
                    kind = fs.attribute_string("filesystem::type");
                }
                let more = details(&tile(&self.body, ""));
                if let Some(t) = kind {
                    line(&more, "Filesystem", &t);
                }
                line(&more, "Location", &f.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string()));
            }
            [one] => self.single(one, trash),
            many => {
                let picture = gtk::Image::from_icon_name("edit-select-all");
                picture.set_pixel_size(96);
                head(&self.body, &picture, &format!("{} items", many.len()), "");
                let dirs = many.iter().filter(|i| is_dir(i)).count();
                if !trash {
                    actions(&self.body, dirs == 0);
                }
                let facts = tile(&self.body, "");
                let bytes: i64 = many.iter().filter(|i| !is_dir(i)).map(|i| i.size()).sum();
                line(&facts, "Files", &format!("{} · {}", many.len() - dirs, size_text(bytes.max(0) as u64)));
                if dirs > 0 {
                    line(&facts, "Folders", &dirs.to_string());
                }
            }
        }
    }

    fn single(&self, info: &gio::FileInfo, trash: bool) {
        let Some(file) = file_of(info) else { return };
        let img = gtk::Image::from_gicon(&info.icon().unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast()));
        img.set_pixel_size(160);
        let target = target_of(info).unwrap_or(file.clone());
        if is_dir(info) {
            crate::art::set(&img, &target, 160);
        }
        let ct = info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default();
        let dimensions = ct.starts_with("image/").then(|| target.path()).flatten().and_then(|p| gtk::gdk_pixbuf::Pixbuf::file_info(&p)).map(|(_, w, h)| (w, h));
        let what = if is_dir(info) { kind(info) } else { format!("{} · {}", kind(info), size_text(info.size().max(0) as u64)) };
        let (sub, picture) = match dimensions {
            Some(size) => {
                let (holder, picture) = wide(&img, size);
                (head(&self.body, &holder, &info.display_name(), &what), Some((holder, picture)))
            }
            None => (head(&self.body, &img, &info.display_name(), &what), None),
        };
        let im = img.clone();
        crate::thumbs::texture_for(&target, info, move |t| {
            let Some(t) = t else { return };
            match &picture {
                // The picture as it's turned when shown, which its file's size may not say.
                Some((holder, picture)) => {
                    let (w, h) = fitted(t.width(), t.height());
                    holder.set_size_request(w, h);
                    picture.set_paintable(Some(&t));
                    im.set_opacity(0.0);
                }
                None => im.set_paintable(Some(&t)),
            }
        });
        if !trash {
            actions(&self.body, !is_dir(info));
        }
        let facts = tile(&self.body, "");
        if let Some(d) = info.modification_date_time() {
            line(&facts, "Modified", &when(&d));
        }
        if let Some((w, h)) = dimensions {
            line(&facts, "Dimensions", &format!("{w} × {h}"));
        }
        if let Some(orig) = kit::trash::original_path(info) {
            line(&facts, "Was in", &orig.to_string_lossy());
        }
        let more = details(&facts);
        if let Ok(full) = target.query_info("time::created,owner::user,owner::group", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>) {
            if full.has_attribute("time::created") {
                if let Ok(d) = glib::DateTime::from_unix_local(full.attribute_uint64("time::created") as i64) {
                    line(&more, "Created", &when(&d));
                }
            }
            if let Some(u) = full.attribute_string("owner::user") {
                line(&more, "Owner", &format!("{u}{}", full.attribute_string("owner::group").map(|g| format!(" · {g}")).unwrap_or_default()));
            }
        }
        if info.has_attribute("unix::mode") {
            line(&more, "Permissions", &mode(info.attribute_uint32("unix::mode")));
        }
        if let Some(app) = (!is_dir(info)).then(|| gio::AppInfo::default_for_type(&ct, false)).flatten() {
            line(&more, "Opens with", &app.display_name());
        }
        line(&more, "Location", &target.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| target.uri().to_string()));
        if is_dir(info) {
            let v = line(&more, "Size", "Calculating…");
            let kind = kind(info);
            let stop = crate::ops::sizes(target.clone(), move |bytes, count| {
                sub.set_text(&format!("{kind} · {} · {count} item{}", size_text(bytes), if count == 1 { "" } else { "s" }));
                v.set_text(&format!("{bytes} bytes"));
            });
            *self.busy.borrow_mut() = Some(stop);
        } else {
            line(&more, "Size", &format!("{} bytes", info.size()));
        }
    }
}
