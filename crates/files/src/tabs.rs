//! The tabs over a side of the window. One that opens grows into its place and one that closes
//! gives its up, the others moving over meanwhile; the pill behind the open one glides from tab
//! to tab. With a single tab the strip folds away. Tabs drag along it to change their order.

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use kit::motion::{EMPHASIZED_DECEL, Tween};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const GAP: f64 = 4.0;
/// Between the strip and the folder under it.
const UNDER: f64 = 8.0;
const MIN: f64 = 84.0;
const MAX: f64 = 210.0;
pub const MOVE_MS: i64 = 260;
/// A press that moves further than this drags the tab.
const SLOP: f64 = 6.0;
/// How long files are held over a tab before it opens.
pub const HOLD: Duration = Duration::from_millis(500);

/// Where each tab is and how wide, with `shares` of a place each, from 0 to 1.
fn places(shares: &[f64], room: f64) -> Vec<(f64, f64)> {
    let each = ((room + GAP) / shares.iter().sum::<f64>().max(1.0) - GAP).clamp(MIN, MAX);
    let mut x = 0.0;
    shares
        .iter()
        .map(|share| {
            let at = x;
            x += share * (each + GAP);
            (at, share * each)
        })
        .collect()
}

/// How far the strip scrolls from `now` so the tab at `place` is in `room`, none of it wasted.
fn scrolled(now: f64, (x, w): (f64, f64), end: f64, room: f64) -> f64 {
    now.min(x).max(x + w - room).min(end - room).max(0.0)
}

struct Item {
    tab: gtk::Box,
    /// How much of a place it takes, and how far it still is from it.
    share: Tween,
    off: Tween,
    leaving: bool,
}

type Call<T> = RefCell<Option<Rc<dyn Fn(T)>>>;

mod imp {
    use super::*;

    pub struct Strip {
        pub(super) items: RefCell<Vec<Item>>,
        pub(super) here: RefCell<Option<gtk::Box>>,
        pill: OnceCell<gtk::Box>,
        /// Where the pill set off from, and how far it's come.
        from: Cell<(f64, f64)>,
        way: Cell<Tween>,
        fold: Cell<Tween>,
        scroll: Cell<Tween>,
        /// The tab being dragged: where it was taken, and where it's now.
        held: RefCell<Option<(gtk::Box, f64, f64)>>,
        ticking: Cell<bool>,
        /// The width it was last laid out for.
        room: Cell<i32>,
        pub(super) picked: Call<usize>,
        pub(super) closed: Call<usize>,
        pub(super) moved: Call<(usize, usize)>,
    }

    impl Default for Strip {
        fn default() -> Self {
            let still = |v| Cell::new(Tween::still(v));
            Self { items: RefCell::default(), here: RefCell::default(), pill: OnceCell::new(), from: Cell::default(), way: still(1.0), fold: still(0.0), scroll: still(0.0), held: RefCell::default(), ticking: Cell::default(), room: Cell::default(), picked: RefCell::default(), closed: RefCell::default(), moved: RefCell::default() }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Strip {
        const NAME: &'static str = "AlkyonFilesTabs";
        type Type = super::Strip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("tabstrip");
            klass.set_accessible_role(gtk::AccessibleRole::TabList);
        }
    }

    impl ObjectImpl for Strip {
        fn constructed(&self) {
            self.parent_constructed();
            let me = self.obj();
            me.set_overflow(gtk::Overflow::Hidden);
            let pill = gtk::Box::builder().css_name("pill").can_target(false).build();
            pill.set_parent(&*me);
            let _ = self.pill.set(pill);

            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            let weak = me.downgrade();
            drag.connect_drag_begin(move |_, x, y| {
                if let Some(s) = weak.upgrade() { s.imp().press(x, y); }
            });
            let weak = me.downgrade();
            drag.connect_drag_update(move |g, x, _| {
                let Some(s) = weak.upgrade() else { return };
                if s.imp().drag(x) { g.set_state(gtk::EventSequenceState::Claimed); }
            });
            let weak = me.downgrade();
            drag.connect_drag_end(move |_, _, _| {
                if let Some(s) = weak.upgrade() { s.imp().let_go(); }
            });
            let weak = me.downgrade();
            drag.connect_cancel(move |_, _| {
                if let Some(s) = weak.upgrade() { s.imp().let_go(); }
            });
            me.add_controller(drag);

            let middle = gtk::GestureClick::new();
            middle.set_button(gdk::BUTTON_MIDDLE);
            let weak = me.downgrade();
            middle.connect_released(move |g, _, x, _| {
                let Some(s) = weak.upgrade() else { return };
                g.set_state(gtk::EventSequenceState::Claimed);
                if let Some(i) = s.imp().at(x) { s.imp().tell(&s.imp().closed, i); }
            });
            me.add_controller(middle);

            // Files held over a tab open it, to be dropped in its folder.
            let over = gtk::DropControllerMotion::new();
            let waiting: Rc<RefCell<Option<(usize, glib::SourceId)>>> = Rc::default();
            let stop = {
                let waiting = waiting.clone();
                move || if let Some((_, id)) = waiting.take() { id.remove() }
            };
            let (weak, clear) = (me.downgrade(), stop.clone());
            over.connect_motion(move |_, x, _| {
                let Some(s) = weak.upgrade() else { return };
                let at = s.imp().at(x);
                if waiting.borrow().as_ref().map(|w| w.0) == at { return; }
                clear();
                let Some(i) = at else { return };
                let (weak, done) = (weak.clone(), waiting.clone());
                let id = glib::timeout_add_local_once(HOLD, move || {
                    done.take();
                    if let Some(s) = weak.upgrade() { s.imp().tell(&s.imp().picked, i); }
                });
                *waiting.borrow_mut() = Some((i, id));
            });
            over.connect_leave(move |_| stop());
            me.add_controller(over);
        }

        fn dispose(&self) {
            while let Some(c) = self.obj().first_child() { c.unparent(); }
        }
    }

    impl WidgetImpl for Strip {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal { return (MIN as i32, MIN as i32, -1, -1); }
            let tall = self.items.borrow().iter().map(|i| i.tab.measure(orientation, -1).1).max().unwrap_or(0);
            let high = ((f64::from(tall) + UNDER) * self.fold.get().value(glib::monotonic_time())).round() as i32;
            (high, high, -1, -1)
        }

        fn size_allocate(&self, width: i32, _: i32, _: i32) {
            let now = glib::monotonic_time();
            if self.room.replace(width) != width {
                if let Some(to) = self.aim(f64::from(width)) { self.scroll.set(Tween::still(to)); }
            }
            let shift = self.scroll.get().value(now);
            // It folds away upwards, its tabs keeping their height.
            let tall = self.items.borrow().iter().map(|i| i.tab.measure(gtk::Orientation::Vertical, -1).1).max().unwrap_or(0);
            let y = (f64::from(tall) + UNDER) * (self.fold.get().value(now) - 1.0);
            let put = |w: &gtk::Widget, x: f64, wide: f64| {
                let wide = (wide.round() as i32).max(w.measure(gtk::Orientation::Horizontal, -1).0);
                let at = graphene::Point::new((x - shift) as f32, y as f32);
                w.allocate(wide, tall, -1, Some(gsk::Transform::new().translate(&at)));
            };
            let rects = self.rects(f64::from(width), now);
            for (item, (x, w)) in self.items.borrow().iter().zip(&rects) { put(item.tab.upcast_ref(), *x, *w); }
            if let Some((x, w)) = self.pill_at(f64::from(width), now)
                && let Some(pill) = self.pill.get() { put(pill.upcast_ref(), x, w); }
        }

        fn snapshot(&self, s: &gtk::Snapshot) {
            let me = self.obj();
            let now = glib::monotonic_time();
            if self.fold.get().value(now) <= 0.0 { return; }
            let shift = self.scroll.get().value(now);
            let rects = self.rects(f64::from(me.width()), now);
            if self.here.borrow().is_some() && let Some(pill) = self.pill.get() { me.snapshot_child(pill, s); }
            for (item, (x, w)) in self.items.borrow().iter().zip(&rects) {
                let share = item.share.value(now).clamp(0.0, 1.0);
                if share <= 0.0 { continue; }
                s.push_clip(&graphene::Rect::new((x - shift) as f32, 0.0, *w as f32, me.height() as f32));
                s.push_opacity(share);
                me.snapshot_child(&item.tab, s);
                s.pop();
                s.pop();
            }
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.held.take();
        }
    }

    impl Strip {
        fn rects(&self, room: f64, now: i64) -> Vec<(f64, f64)> {
            let items = self.items.borrow();
            let held = self.held.borrow();
            let shares: Vec<f64> = items.iter().map(|i| i.share.value(now)).collect();
            places(&shares, room)
                .into_iter()
                .zip(items.iter())
                .map(|((x, w), i)| match held.as_ref().filter(|h| h.0 == i.tab) {
                    Some((_, _, at)) => (*at, w),
                    None => (x + i.off.value(now), w),
                })
                .collect()
        }

        fn pill_at(&self, room: f64, now: i64) -> Option<(f64, f64)> {
            let here = self.here.borrow().clone()?;
            let i = self.items.borrow().iter().position(|i| i.tab == here)?;
            let (x, w) = self.rects(room, now)[i];
            let ((fx, fw), t) = (self.from.get(), self.way.get().value(now));
            Some((fx + (x - fx) * t, fw + (w - fw) * t))
        }

        /// How far to scroll for the open tab to be in sight, where there are more than fit.
        fn aim(&self, room: f64) -> Option<f64> {
            let items = self.items.borrow();
            let ends = places(&items.iter().map(|i| i.share.target()).collect::<Vec<_>>(), room);
            let end = ends.last().map_or(0.0, |(x, w)| x + w);
            let here = self.here.borrow();
            let i = items.iter().position(|i| Some(&i.tab) == here.as_ref())?;
            Some(scrolled(self.scroll.get().target(), ends[i], end, room))
        }

        /// The tab at `x`, counted among those that stay.
        fn at(&self, x: f64) -> Option<usize> {
            let now = glib::monotonic_time();
            let x = x + self.scroll.get().value(now);
            let i = self.rects(f64::from(self.obj().width()), now).iter().position(|(at, w)| (*at..at + w).contains(&x))?;
            let items = self.items.borrow();
            (!items[i].leaving).then(|| items[..i].iter().filter(|i| !i.leaving).count())
        }

        fn tell<T>(&self, call: &Call<T>, what: T) {
            let call = call.borrow().clone();
            if let Some(f) = call { f(what); }
        }

        pub(super) fn press(&self, x: f64, y: f64) {
            // Its cross only closes it.
            if self.obj().pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|w| w.is::<gtk::Button>() || w.ancestor(gtk::Button::static_type()).is_some()) { return; }
            let Some(i) = self.at(x) else { return };
            self.tell(&self.picked, i);
            let now = glib::monotonic_time();
            let rects = self.rects(f64::from(self.obj().width()), now);
            let held = self.items.borrow().iter().zip(rects).filter(|(i, _)| !i.leaving).nth(i).map(|(i, (x, _))| (i.tab.clone(), x, x));
            *self.held.borrow_mut() = held;
        }

        /// Whether the tab has left where it was taken.
        pub(super) fn drag(&self, dx: f64) -> bool {
            let now = glib::monotonic_time();
            let room = f64::from(self.obj().width());
            let Some((tab, from, at)) = self.held.borrow().clone() else { return false };
            if at == from && dx.abs() <= SLOP { return false; }
            let ends = {
                let items = self.items.borrow();
                places(&items.iter().map(|i| i.share.target()).collect::<Vec<_>>(), room)
            };
            let end = ends.last().map_or(0.0, |(x, _)| *x);
            let at = (from + dx).clamp(0.0, end.max(0.0));
            *self.held.borrow_mut() = Some((tab.clone(), from, at));
            // Over the half of a neighbour, the two change places.
            let to = ends.iter().enumerate().min_by(|a, b| (a.1.0 - at).abs().total_cmp(&(b.1.0 - at).abs())).map(|(i, _)| i);
            let i = self.items.borrow().iter().position(|i| i.tab == tab);
            if let (Some(i), Some(to)) = (i, to)
                && i != to
                && self.items.borrow().iter().all(|i| !i.leaving)
            {
                let before: Vec<(gtk::Box, f64)> = self.items.borrow().iter().map(|i| i.tab.clone()).zip(self.rects(room, now).into_iter().map(|r| r.0)).collect();
                {
                    let mut items = self.items.borrow_mut();
                    let item = items.remove(i);
                    items.insert(to, item);
                    for item in items.iter_mut() { item.off.set(0.0); }
                }
                let after = self.rects(room, now);
                for (item, (x, _)) in self.items.borrow_mut().iter_mut().zip(after) {
                    if let Some((_, was)) = before.iter().find(|b| b.0 == item.tab) {
                        item.off.set(was - x);
                        item.off.go(0.0, now, MOVE_MS, EMPHASIZED_DECEL);
                    }
                }
                self.tell(&self.moved, (i, to));
            }
            self.run();
            true
        }

        pub(super) fn let_go(&self) {
            let Some((tab, _, at)) = self.held.take() else { return };
            let now = glib::monotonic_time();
            let room = f64::from(self.obj().width());
            let Some(i) = self.items.borrow().iter().position(|i| i.tab == tab) else { return };
            self.items.borrow_mut()[i].off.set(0.0);
            let x = self.rects(room, now)[i].0;
            if let Some(item) = self.items.borrow_mut().get_mut(i) {
                item.off.set(at - x);
                item.off.go(0.0, now, MOVE_MS, EMPHASIZED_DECEL);
            }
            self.run();
        }

        /// Folds or unfolds for how many tabs there are.
        pub(super) fn fit(&self) {
            let many = self.items.borrow().iter().filter(|i| !i.leaving).count() > 1;
            self.send(&self.fold, f64::from(u8::from(many)));
        }

        pub(super) fn send(&self, tween: &Cell<Tween>, to: f64) {
            let mut t = tween.get();
            if self.obj().is_mapped() { t.go(to, glib::monotonic_time(), MOVE_MS, EMPHASIZED_DECEL) } else { t.set(to) }
            tween.set(t);
        }

        pub(super) fn show(&self, tab: &gtk::Box) {
            if self.here.borrow().as_ref() == Some(tab) { return; }
            let now = glib::monotonic_time();
            let from = self.pill_at(f64::from(self.obj().width()), now);
            *self.here.borrow_mut() = Some(tab.clone());
            for i in self.items.borrow().iter() {
                if i.tab == *tab { i.tab.add_css_class("here") } else { i.tab.remove_css_class("here") }
                i.tab.update_state(&[gtk::accessible::State::Selected(Some(i.tab == *tab))]);
            }
            self.way.set(Tween::still(1.0));
            if let Some(from) = from {
                self.from.set(from);
                self.way.set(Tween::still(0.0));
                self.send(&self.way, 1.0);
            }
            self.run();
        }

        /// Draws again until everything is where it belongs.
        pub(super) fn run(&self) {
            let me = self.obj();
            if let Some(to) = self.aim(f64::from(self.room.get())) { self.send(&self.scroll, to); }
            me.queue_resize();
            if !self.step() || self.ticking.replace(true) { return; }
            me.add_tick_callback(|s, _| {
                let here = s.imp();
                // Only the fold changes the strip's height, and lays the folder out again.
                let folding = !here.fold.get().settled(glib::monotonic_time());
                let on = here.step();
                if !on { here.ticking.set(false); }
                if folding || !on { s.queue_resize() } else { s.queue_allocate() }
                s.queue_draw();
                if on { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }

        /// Lets go of the tabs that are gone, and says whether anything still moves.
        fn step(&self) -> bool {
            let now = glib::monotonic_time();
            let gone: Vec<Item> = self.items.borrow_mut().extract_if(.., |i| i.leaving && i.share.settled(now)).collect();
            for i in gone { i.tab.unparent(); }
            [&self.way, &self.fold, &self.scroll].iter().any(|t| !t.get().settled(now)) || self.items.borrow().iter().any(|i| !i.share.settled(now) || !i.off.settled(now))
        }
    }
}

glib::wrapper! {
    pub struct Strip(ObjectSubclass<imp::Strip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Strip {
    /// `picked` and `closed` get the tab's place, `moved` where it was and where it went.
    pub fn new(picked: impl Fn(usize) + 'static, closed: impl Fn(usize) + 'static, moved: impl Fn((usize, usize)) + 'static) -> Self {
        let s: Self = glib::Object::new();
        *s.imp().picked.borrow_mut() = Some(Rc::new(picked));
        *s.imp().closed.borrow_mut() = Some(Rc::new(closed));
        *s.imp().moved.borrow_mut() = Some(Rc::new(moved));
        s
    }

    /// Adds `tab` after the others.
    pub fn add(&self, tab: &gtk::Box) {
        let here = self.imp();
        tab.set_parent(self);
        // The first is there from the start: nothing has to make room for it.
        let share = Cell::new(Tween::still(if here.items.borrow().is_empty() { 1.0 } else { 0.0 }));
        here.send(&share, 1.0);
        here.items.borrow_mut().push(Item { tab: tab.clone(), share: share.get(), off: Tween::still(0.0), leaving: false });
        here.fit();
        here.run();
    }

    pub fn remove(&self, tab: &gtk::Box) {
        let here = self.imp();
        tab.set_can_target(false);
        if let Some(i) = here.items.borrow_mut().iter_mut().find(|i| i.tab == *tab) {
            let share = Cell::new(i.share);
            here.send(&share, 0.0);
            (i.share, i.leaving) = (share.get(), true);
        }
        here.fit();
        here.run();
    }

    pub fn show_tab(&self, tab: &gtk::Box) {
        self.imp().show(tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_share_the_room_and_one_on_its_way_out_gives_it_back() {
        assert_eq!(places(&[1.0, 1.0], 1000.0), [(0.0, MAX), (MAX + GAP, MAX)], "no wider than they need to be");
        let tight = places(&[1.0; 4], 396.0);
        assert_eq!(tight[3].0 + tight[3].1, 396.0, "and no wider than there's room");
        let half = places(&[1.0, 0.5, 1.0], 1000.0);
        assert_eq!(half[2].0, 1.5 * (MAX + GAP));
        assert_eq!(places(&[1.0, 0.0, 1.0], 1000.0)[2], places(&[1.0, 1.0], 1000.0)[1]);
    }

    #[test]
    fn a_tab_dragged_over_the_next_takes_its_place() {
        if !crate::alone("tabs::tests::a_tab_dragged_over_the_next_takes_its_place") || gtk::init().is_err() {
            return;
        }
        // Everything is where it's going at once.
        kit::motion::apply(true);
        let said: Rc<RefCell<Vec<String>>> = Rc::default();
        let (a, b, c) = (said.clone(), said.clone(), said.clone());
        let strip = Strip::new(
            move |i| a.borrow_mut().push(format!("open {i}")),
            move |i| b.borrow_mut().push(format!("close {i}")),
            move |(from, to)| c.borrow_mut().push(format!("{from} to {to}")),
        );
        let tabs: Vec<_> = (0..3).map(|_| gtk::Box::new(gtk::Orientation::Horizontal, 0)).collect();
        for t in &tabs { strip.add(t); }
        strip.show_tab(&tabs[0]);
        strip.size_allocate(&gtk::Allocation::new(0, 0, 1000, 40), -1);
        let here = strip.imp();
        here.press(10.0, 10.0);
        assert!(!here.drag(4.0), "a click that shakes is still a click");
        assert!(here.drag(MAX * 0.4));
        assert_eq!(*said.borrow(), ["open 0"]);
        here.drag(MAX * 0.7);
        here.drag(MAX * 0.8);
        assert_eq!(*said.borrow(), ["open 0", "0 to 1"]);
        here.drag(5000.0);
        here.let_go();
        assert_eq!(*said.borrow(), ["open 0", "0 to 1", "1 to 2"]);
        // One that closes makes room and takes no more clicks.
        strip.remove(&tabs[0]);
        here.press(MAX * 2.0 + 30.0, 10.0);
        assert_eq!(said.borrow().len(), 3);
        while let Some(t) = strip.first_child() { t.unparent(); }
    }

    #[test]
    fn the_open_tab_stays_in_sight() {
        assert_eq!(scrolled(0.0, (0.0, 84.0), 400.0, 200.0), 0.0);
        assert_eq!(scrolled(0.0, (300.0, 84.0), 384.0, 200.0), 184.0);
        assert_eq!(scrolled(184.0, (88.0, 84.0), 384.0, 200.0), 88.0);
        assert_eq!(scrolled(184.0, (0.0, 84.0), 84.0, 200.0), 0.0, "nothing to scroll once they fit");
    }
}
