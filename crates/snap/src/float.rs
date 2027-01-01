//! The new screenshot waits in the corner for a few seconds: drag it into an app, click it to
//! mark it up, or let it go.
use gtk::{gdk, gio, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const STAYS: std::time::Duration = std::time::Duration::from_secs(6);
const EDGE: i32 = 16;
const MAX: (f64, f64) = (240.0, 160.0);
const MIN: (i32, i32) = (132, 84);

struct Card {
    window: gtk::Window,
    /// The saved file, which the card takes along to Recent Files when its time is up.
    saved: Option<PathBuf>,
    timer: RefCell<Option<glib::SourceId>>,
    over: Cell<bool>,
    dragging: Cell<bool>,
    _hold: gio::ApplicationHoldGuard,
}

thread_local! {
    static CARD: RefCell<Option<Rc<Card>>> = const { RefCell::new(None) };
}

/// Takes the card away, saying whether there was one.
pub fn close() -> bool {
    let Some(card) = CARD.with(|c| c.borrow_mut().take()) else { return false };
    if let Some(id) = card.timer.take() {
        id.remove();
    }
    card.window.close();
    true
}

fn close_if(card: &std::rc::Weak<Card>) {
    let same = card.upgrade().is_some_and(|card| CARD.with(|c| c.borrow().as_ref().is_some_and(|now| Rc::ptr_eq(now, &card))));
    if same {
        close();
    }
}

/// Its time is up: it flies into Recent Files on the dock, or just goes.
fn leave(card: &std::rc::Weak<Card>) {
    let Some(found) = card.upgrade() else { return };
    let at = found.window.surface().and_then(|s| s.display().monitor_at_surface(&s)).map(|m| m.geometry());
    let (Some(path), Some(screen)) = (&found.saved, at) else { return close_if(card) };
    let (w, h) = (found.window.width(), found.window.height());
    let (x, y) = (screen.x() + screen.width() - EDGE - w / 2, screen.y() + screen.height() - EDGE - h / 2);
    let words = ["recent-fly".to_string(), x.to_string(), y.to_string(), (w.max(h) - 32).to_string(), path.to_string_lossy().into_owned()];
    let card = card.clone();
    glib::spawn_future_local(async move {
        // Answered once it is on its way, so the card hands over without a gap.
        let _ = gio::spawn_blocking(move || kit::tell::shell(&words)).await;
        close_if(&card);
    });
}

/// Counts down again from the start, unless the pointer holds the card.
fn wait(card: &Rc<Card>) {
    if let Some(id) = card.timer.take() {
        id.remove();
    }
    if card.over.get() || card.dragging.get() {
        return;
    }
    let weak = Rc::downgrade(card);
    let id = glib::timeout_add_local_once(STAYS, move || {
        if let Some(card) = weak.upgrade() {
            card.timer.take();
        }
        leave(&weak);
    });
    card.timer.replace(Some(id));
}

/// The size on screen of a picture of `w` by `h`.
fn fit(w: i32, h: i32) -> (i32, i32) {
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let k = (MAX.0 / w).min(MAX.1 / h).min(1.0);
    (((w * k).round() as i32).max(MIN.0), ((h * k).round() as i32).max(MIN.1))
}

/// A file for dragging when the screenshot was only copied.
pub fn keep(tex: &gdk::Texture) -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = glib::user_runtime_dir().join("alkyon-snap");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).ok()?;
    let mut p = crate::out::prefs();
    p.dir = dir;
    let path = crate::out::filename(&p, "png");
    tex.save_to_png(&path).ok()?;
    Some(path)
}

pub fn show(app: &gtk::Application, tex: &gdk::Texture, path: PathBuf, saved: bool, output: &str) {
    close();
    let window = gtk::Window::new();
    window.set_application(Some(app));
    window.add_css_class("snap");
    window.init_layer_shell();
    window.set_namespace(Some("alkyon-snap-float"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Right, true);
    window.set_margin(Edge::Bottom, EDGE);
    window.set_margin(Edge::Right, EDGE);
    let monitor = gdk::Display::default().and_then(|d| d.monitors().iter::<gdk::Monitor>().flatten().find(|m| m.connector().as_deref() == Some(output)));
    if monitor.is_some() {
        window.set_monitor(monitor.as_ref());
    }

    let (w, h) = fit(tex.width(), tex.height());
    let picture = gtk::Picture::for_paintable(tex);
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_can_shrink(true);
    // A picture asks for its own full size; the fixed-size clip around it keeps the card small.
    let frame = gtk::ScrolledWindow::new();
    frame.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
    frame.set_child(Some(&picture));
    frame.set_size_request(w, h);
    frame.set_overflow(gtk::Overflow::Hidden);
    frame.add_css_class("floatshot");
    frame.set_can_target(false);

    let body = gtk::Overlay::new();
    let button = gtk::Box::new(gtk::Orientation::Vertical, 0);
    button.append(&frame);
    button.set_cursor_from_name(Some("grab"));
    button.set_tooltip_text(Some("Drag into an app, or click to mark up"));
    body.set_child(Some(&button));
    let shut = gtk::Button::new();
    shut.set_child(Some(&kit::ui::sym("close")));
    shut.add_css_class("floatclose");
    shut.set_halign(gtk::Align::End);
    shut.set_valign(gtk::Align::Start);
    shut.set_tooltip_text(Some("Close"));
    shut.set_visible(false);
    shut.connect_clicked(|_| {
        close();
    });
    body.add_overlay(&shut);
    body.add_css_class("floatcard");
    body.add_css_class("moves");
    window.set_child(Some(&body));

    let card = Rc::new(Card { window: window.clone(), saved: saved.then(|| path.clone()), timer: RefCell::new(None), over: Cell::new(false), dragging: Cell::new(false), _hold: app.hold() });
    CARD.with(|c| c.replace(Some(card.clone())));

    let motion = gtk::EventControllerMotion::new();
    let (weak, x) = (Rc::downgrade(&card), shut.clone());
    motion.connect_enter(move |_, _, _| {
        x.set_visible(true);
        if let Some(card) = weak.upgrade() {
            card.over.set(true);
            wait(&card);
        }
    });
    let (weak, x) = (Rc::downgrade(&card), shut.clone());
    motion.connect_leave(move |_| {
        x.set_visible(false);
        if let Some(card) = weak.upgrade() {
            card.over.set(false);
            wait(&card);
        }
    });
    body.add_controller(motion);

    let click = gtk::GestureClick::new();
    let (a, file) = (app.clone(), path.clone());
    click.connect_released(move |_, _, _, _| {
        // The editor holds the app before the card lets go of it.
        if crate::editor::open_file(&a, &file) {
            close();
        } else {
            crate::out::notify("Can't open the screenshot", if saved { "It may have been moved." } else { "" }, None);
        }
    });
    button.add_controller(click);

    let drag = gtk::DragSource::new();
    drag.set_actions(gdk::DragAction::COPY);
    let (file, image) = (path, tex.clone());
    drag.connect_prepare(move |_, _, _| {
        let files = gdk::FileList::from_array(&[gio::File::for_path(&file)]);
        Some(gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_value(&files.to_value()),
            gdk::ContentProvider::for_value(&image.to_value()),
            // Alkyon's own folders move what is dropped on them unless told to leave it.
            gdk::ContentProvider::for_bytes(kit::drag::KEEP, &glib::Bytes::from_static(b"1")),
        ]))
    });
    let (weak, icon) = (Rc::downgrade(&card), button.clone());
    drag.connect_drag_begin(move |_, drag| {
        // The card as it looked when picked up: the drag icon must not follow it closing.
        let shot = gtk::WidgetPaintable::new(Some(&icon)).current_image();
        kit::drag::set_icon(drag, &shot, (w / 2, h / 2));
        if let Some(card) = weak.upgrade() {
            card.dragging.set(true);
            wait(&card);
        }
    });
    let weak = Rc::downgrade(&card);
    drag.connect_drag_cancel(move |_, _, _| {
        if let Some(card) = weak.upgrade() {
            card.dragging.set(false);
            wait(&card);
        }
        false
    });
    let weak = Rc::downgrade(&card);
    drag.connect_drag_end(move |_, _, _| {
        if let Some(card) = weak.upgrade()
            && card.dragging.get()
        {
            close_if(&weak);
        }
    });
    button.add_controller(drag);

    window.present();
    let slide = body.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(30), move || slide.add_css_class("in"));
    wait(&card);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_keeps_the_picture_shape_within_its_corner() {
        assert_eq!(fit(1920, 1080), (240, 135));
        assert_eq!(fit(1080, 1920), (132, 160));
        assert_eq!(fit(40, 30), (132, 84));
        assert_eq!(fit(3000, 100), (240, 84));
    }
}
