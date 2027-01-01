//! A row of the sidebar. Files dragged over it have the tray's dashed line around where they'd
//! land (`View::draw_target` in the shell), and held there for a moment they open its folder.

use gtk::{gdk, gio, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use kit::motion::{HOVER_IN_MS, HOVER_OUT_MS, STANDARD, Tween};
use std::cell::{Cell, RefCell};

/// The tray's line, and how far inside the row it runs.
const LINE: f32 = 1.5;
const DASH: [f32; 2] = [7.0, 6.0];
const INSET: f32 = 1.0;
/// `--r-ctl` at the Rounded size, the corner of a row.
const CORNER: f64 = 12.0;

mod imp {
    use super::*;

    pub struct Place {
        /// Opened by files held over the row.
        pub opens: RefCell<Option<gio::File>>,
        waiting: RefCell<Option<glib::SourceId>>,
        show: Cell<Tween>,
        /// The accent and the corner, as they are when files come over the row.
        look: Cell<(gdk::RGBA, f32)>,
        ticking: Cell<bool>,
    }

    impl Default for Place {
        fn default() -> Self {
            Self { opens: RefCell::default(), waiting: RefCell::default(), show: Cell::new(Tween::still(0.0)), look: Cell::new((gdk::RGBA::TRANSPARENT, 0.0)), ticking: Cell::default() }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Place {
        const NAME: &'static str = "AlkyonPlace";
        type Type = super::Place;
        type ParentType = gtk::ListBoxRow;
    }

    impl ObjectImpl for Place {
        fn dispose(&self) {
            self.wait(false);
        }
    }

    impl WidgetImpl for Place {
        /// The row is an active drop only while it would take what's over it.
        fn state_flags_changed(&self, was: &gtk::StateFlags) {
            self.parent_state_flags_changed(was);
            let over = self.obj().state_flags().contains(gtk::StateFlags::DROP_ACTIVE);
            if over == was.contains(gtk::StateFlags::DROP_ACTIVE) {
                return;
            }
            if over {
                let round = kit::style::roundness(kit::prefs::number(&kit::prefs::read(), "ui_round", 1.0));
                let accent = gdk::RGBA::parse(&kit::style::ink().accent).unwrap_or(gdk::RGBA::WHITE);
                self.look.set((accent, (CORNER * round) as f32));
            }
            self.wait(over);
            let mut show = self.show.get();
            show.go(f64::from(u8::from(over)), glib::monotonic_time(), if over { HOVER_IN_MS } else { HOVER_OUT_MS }, STANDARD);
            self.show.set(show);
            self.run();
        }

        fn snapshot(&self, s: &gtk::Snapshot) {
            self.parent_snapshot(s);
            let show = self.show.get().value(glib::monotonic_time()) as f32;
            let me = self.obj();
            if show < 0.01 {
                return;
            }
            // The whole row, its padding too.
            let Some(all) = me.compute_bounds(&*me) else { return };
            let (accent, corner) = self.look.get();
            let line = graphene::Rect::new(all.x() + INSET, all.y() + INSET, all.width() - 2.0 * INSET, all.height() - 2.0 * INSET);
            let path = gsk::PathBuilder::new();
            path.add_rounded_rect(&gsk::RoundedRect::from_rect(line, (corner - INSET).clamp(0.0, line.height() / 2.0)));
            let stroke = gsk::Stroke::new(LINE);
            stroke.set_dash(&DASH);
            s.append_stroke(&path.to_path(), &stroke, &accent.with_alpha(accent.alpha() * show));
        }
    }

    impl ListBoxRowImpl for Place {}

    impl Place {
        /// Starts the wait to open the folder over again, or ends it.
        fn wait(&self, over: bool) {
            if let Some(id) = self.waiting.take() {
                id.remove();
            }
            if !over || self.opens.borrow().is_none() {
                return;
            }
            let me = self.obj().downgrade();
            let id = glib::timeout_add_local_once(crate::tabs::HOLD, move || {
                let Some(me) = me.upgrade() else { return };
                me.imp().waiting.take();
                let folder = me.imp().opens.borrow().clone();
                if let Some(folder) = folder
                    && !crate::active().is_some_and(|p| p.location().equal(&folder))
                {
                    crate::go(&folder);
                }
            });
            *self.waiting.borrow_mut() = Some(id);
        }

        fn run(&self) {
            self.obj().queue_draw();
            if self.ticking.replace(true) {
                return;
            }
            self.obj().add_tick_callback(|me, _| {
                me.queue_draw();
                if me.imp().show.get().settled(glib::monotonic_time()) {
                    me.imp().ticking.set(false);
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        }
    }
}

glib::wrapper! {
    pub struct Place(ObjectSubclass<imp::Place>)
        @extends gtk::ListBoxRow, gtk::Widget,
        @implements gtk::Accessible, gtk::Actionable, gtk::Buildable, gtk::ConstraintTarget;
}

impl Place {
    pub(super) fn new() -> Place {
        glib::Object::new()
    }

    /// Files held over the row open `folder`.
    pub(super) fn opens(&self, folder: gio::File) {
        *self.imp().opens.borrow_mut() = Some(folder);
    }
}
