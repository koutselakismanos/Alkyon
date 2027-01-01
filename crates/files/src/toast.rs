//! The short message at the foot of the window, with an Undo button when what it tells of can be
//! taken back. Only that button takes clicks: the rest of it lets them through to the files.

use gtk::{glib, prelude::*, subclass::prelude::*};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Pill;

    #[glib::object_subclass]
    impl ObjectSubclass for Pill {
        const NAME: &'static str = "AlkyonToast";
        type Type = super::Pill;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Pill {}
    impl BoxImpl for Pill {}
    impl WidgetImpl for Pill {
        /// Never picked itself, so only what's in it that takes clicks does.
        fn contains(&self, _: f64, _: f64) -> bool {
            false
        }
    }
}

glib::wrapper! {
    pub struct Pill(ObjectSubclass<imp::Pill>) @extends gtk::Box, gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

type Back = Rc<dyn Fn()>;

pub struct Toast {
    pub root: Pill,
    text: gtk::Label,
    button: gtk::Button,
    back: std::cell::RefCell<Option<Back>>,
    generation: Cell<u32>,
}

impl Toast {
    pub fn new() -> Rc<Toast> {
        let root: Pill = glib::Object::new();
        root.set_spacing(14);
        root.add_css_class("toast");
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::End);
        root.set_visible(false);
        let text = kit::ui::text("", "");
        text.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        text.set_max_width_chars(60);
        text.set_can_target(false);
        root.append(&text);
        let button = kit::ui::button("Undo", "accent");
        button.set_valign(gtk::Align::Center);
        root.append(&button);
        let t = Rc::new(Toast { root, text, button, back: Default::default(), generation: Cell::new(0) });
        let me = Rc::downgrade(&t);
        t.button.connect_clicked(move |_| {
            let Some(t) = me.upgrade() else { return };
            let back = t.back.take();
            t.hide();
            if let Some(back) = back {
                back();
            }
        });
        t
    }

    /// Says `message`; with `back`, offers to undo it and stays longer.
    pub fn show(self: &Rc<Self>, message: &str, back: Option<Back>) {
        let undo = back.is_some();
        *self.back.borrow_mut() = back;
        self.text.set_text(message);
        self.button.set_visible(undo);
        self.button.set_can_target(true);
        if undo {
            self.root.add_css_class("undo");
        } else {
            self.root.remove_css_class("undo");
        }
        self.root.set_visible(true);
        // Mapped first, so the fade has somewhere to start from.
        let root = self.root.clone();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let me = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if me.upgrade().is_some_and(|t| t.generation.get() == generation) {
                root.add_css_class("shown");
            }
        });
        let me = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(if undo { 6000 } else { 3200 }), move || {
            if let Some(t) = me.upgrade()
                && t.generation.get() == generation
            {
                t.hide();
            }
        });
    }

    fn hide(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.back.take();
        self.button.set_can_target(false);
        self.root.remove_css_class("shown");
        let me = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(220), move || {
            if let Some(t) = me.upgrade()
                && t.generation.get() == generation
            {
                t.root.set_visible(false);
            }
        });
    }

    /// Takes back an offer to undo that something newer has made stale.
    pub fn drop_offer(self: &Rc<Self>) {
        if self.back.borrow().is_some() {
            self.hide();
        }
    }
}
