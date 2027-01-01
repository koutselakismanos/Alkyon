//! Settings' rows, in the look of Control Center: each stands alone as a tile, across the whole
//! width whatever that is, with its controls at the end. A click anywhere on one works its switch
//! or its dropdown.

use gtk::{gio, glib, pango, prelude::*, subclass::prelude::*};

pub const GAP: i32 = 8;
/// Between a row's icon, words and controls.
const SPACE: i32 = 14;
/// The narrowest a row's words get beside its controls.
const WORDS: i32 = 150;
/// Between a row and the choices that open under it.
const UNDER: f32 = 6.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Tiles;

    #[glib::object_subclass]
    impl ObjectSubclass for Tiles {
        const NAME: &'static str = "AlkyonTiles";
        type Type = super::Tiles;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Tiles {}

    impl LayoutManagerImpl for Tiles {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (min, natural) = shown(widget).fold((0, 0), |(min, natural), c| {
                let (m, n, ..) = c.measure(gtk::Orientation::Horizontal, -1);
                (min.max(m), natural.max(n))
            });
            if orientation == gtk::Orientation::Horizontal {
                return (min, natural, -1, -1);
            }
            let width = if for_size < 0 { natural } else { for_size.max(min) };
            let height = stacked(widget, width).last().map_or(0, |(_, y, h)| y + h);
            (height, height, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, _: i32, _: i32) {
            for (child, y, height) in stacked(widget, width) {
                child.size_allocate(&gtk::Allocation::new(0, y, width, height), -1);
            }
        }
    }

    #[derive(Default)]
    pub struct Across;

    #[glib::object_subclass]
    impl ObjectSubclass for Across {
        const NAME: &'static str = "AlkyonAcross";
        type Type = super::Across;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Across {}

    impl LayoutManagerImpl for Across {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let parts: Vec<_> = shown(widget).map(|c| (c.measure(gtk::Orientation::Horizontal, -1), is_words(&c))).collect();
            let gaps = SPACE * (parts.len() as i32 - 1).max(0);
            let min = gaps + parts.iter().map(|((min, ..), words)| if *words { WORDS } else { *min }).sum::<i32>();
            let natural = gaps + parts.iter().map(|((_, natural, ..), words)| if *words { WORDS.max(*natural) } else { *natural }).sum::<i32>();
            if orientation == gtk::Orientation::Horizontal {
                return (min, natural, -1, -1);
            }
            let width = if for_size < 0 { natural } else { for_size.max(min) };
            let height = across(widget, width).iter().map(|(c, w)| c.measure(gtk::Orientation::Vertical, *w).1).max().unwrap_or(0);
            (height, height, -1, -1)
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            let mirrored = widget.direction() == gtk::TextDirection::Rtl;
            let mut x = 0;
            for (child, w) in across(widget, width) {
                child.size_allocate(&gtk::Allocation::new(if mirrored { width - x - w } else { x }, 0, w, height), -1);
                x += w + SPACE;
            }
        }
    }

    #[derive(Default)]
    pub struct Slim(pub std::cell::Cell<i32>);

    #[glib::object_subclass]
    impl ObjectSubclass for Slim {
        const NAME: &'static str = "AlkyonSlim";
        type Type = super::Slim;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Slim {}

    impl LayoutManagerImpl for Slim {
        fn measure(&self, widget: &gtk::Widget, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = widget.first_child() else { return (0, 0, -1, -1) };
            let (min, natural, ..) = child.measure(orientation, for_size);
            if orientation == gtk::Orientation::Horizontal { (min, min.max(self.0.get()), -1, -1) } else { (min, natural, -1, -1) }
        }

        fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _: i32) {
            if let Some(child) = widget.first_child() { child.size_allocate(&gtk::Allocation::new(0, 0, width, height), -1); }
        }
    }
}

glib::wrapper! {
    /// Puts a row's icon, words and controls beside each other. The controls get their full size
    /// first and the words what's left, so controls line up from row to row whatever is said
    /// beside them. They give up length only once the words are at their narrowest.
    pub struct Across(ObjectSubclass<imp::Across>) @extends gtk::LayoutManager;
}

/// The child of a row that holds its name and what it does.
fn is_words(child: &gtk::Widget) -> bool {
    child.hexpands() && child.is::<gtk::Box>()
}

/// Each child of a row with its width.
fn across(row: &gtk::Widget, width: i32) -> Vec<(gtk::Widget, i32)> {
    let mut parts: Vec<_> = shown(row)
        .map(|c| {
            let (min, natural, ..) = c.measure(gtk::Orientation::Horizontal, -1);
            (c, min, natural)
        })
        .collect();
    let Some(words) = parts.iter().position(|(c, ..)| is_words(c)) else { return parts.into_iter().map(|(c, _, natural)| (c, natural)).collect() };
    let mut left = width - SPACE * (parts.len() as i32 - 1) - parts.iter().enumerate().filter(|(i, _)| *i != words).map(|(_, (_, _, natural))| natural).sum::<i32>();
    for (_, min, natural) in parts.iter_mut().skip(words + 1) {
        let less = (WORDS - left).clamp(0, *natural - *min);
        *natural -= less;
        left += less;
    }
    // A control with a use for more room (a folder's path) takes what the words don't need.
    let said = parts[words].2.max(WORDS);
    if let Some((_, _, wide)) = parts.iter_mut().skip(words + 1).find(|(c, ..)| c.compute_expand(gtk::Orientation::Horizontal)) {
        let spare = (left - said).max(0);
        *wide += spare;
        left -= spare;
    }
    parts[words].2 = left;
    parts.into_iter().map(|(c, _, w)| (c, w)).collect()
}

glib::wrapper! {
    /// Asks for more room than its child has to have.
    pub struct Slim(ObjectSubclass<imp::Slim>) @extends gtk::LayoutManager;
}

/// A slider `width` across, which gives up as much as half of it in a narrow window.
pub fn slim(scale: &gtk::Scale, width: i32) -> gtk::Box {
    let layout: Slim = glib::Object::new();
    layout.imp().0.set(width);
    let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    holder.set_layout_manager(Some(layout));
    scale.set_size_request(width / 2, -1);
    holder.append(scale);
    holder
}

glib::wrapper! {
    /// Puts a box's children under each other with a gap between, where what's folded away takes
    /// none.
    pub struct Tiles(ObjectSubclass<imp::Tiles>) @extends gtk::LayoutManager;
}

fn shown(widget: &gtk::Widget) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(widget.first_child(), |c| c.next_sibling()).filter(|c| c.should_layout())
}

/// Each child with its place from the top and its height.
fn stacked(widget: &gtk::Widget, width: i32) -> Vec<(gtk::Widget, i32, i32)> {
    let mut end = 0;
    shown(widget)
        .map(|child| {
            let height = child.measure(gtk::Orientation::Vertical, width).1;
            let y = end + if end > 0 && height > 0 { GAP } else { 0 };
            if height > 0 { end = y + height; }
            (child, y, height)
        })
        .collect()
}

/// A box of tiles inside a card, for rows that show, hide or grey out together.
pub fn group() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.set_layout_manager(Some(glib::Object::new::<Tiles>()));
    b.add_css_class("deck");
    b
}

/// The rows under a heading, each a tile.
pub fn card() -> gtk::Box {
    group()
}

/// Rows that belong together in one tile: a long list, or a row with what unfolds from it.
pub fn list() -> gtk::Box {
    kit::ui::card()
}

/// Everything in one tile of a card: a row over the pictures or sliders that belong to it.
pub fn block() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.add_css_class("block");
    b
}

/// What a row says under its name.
pub fn detail(sub: &str) -> gtk::Label {
    let s = kit::ui::text(sub, "sub");
    s.set_wrap(true);
    s.set_wrap_mode(pango::WrapMode::WordChar);
    s
}

/// A row: its icon, its name over what it does, and its controls at the end.
pub fn row(icon: Option<&str>, name: &str, sub: &str) -> (gtk::Box, gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.set_layout_manager(Some(glib::Object::new::<Across>()));
    row.add_css_class("row");
    if let Some(i) = icon {
        let l = kit::ui::sym(i);
        l.add_css_class("glyph");
        l.set_valign(gtk::Align::Center);
        row.append(&l);
    }
    let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
    col.set_hexpand(true);
    col.set_valign(gtk::Align::Center);
    let n = kit::ui::text(name, "name");
    n.set_ellipsize(pango::EllipsizeMode::End);
    n.set_wrap(true);
    n.set_lines(2);
    col.append(&n);
    if !sub.is_empty() {
        col.append(&detail(sub));
    }
    row.append(&col);
    let end = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    end.set_valign(gtk::Align::Center);
    row.append(&end);
    // What a row is follows from the control it's given.
    let controls = end.observe_children();
    let weak = row.downgrade();
    controls.connect_items_changed(move |list, at, _, added| {
        let Some(row) = weak.upgrade() else { return };
        for control in (at..at + added).filter_map(|i| list.item(i)) {
            if let Some(pick) = control.downcast_ref::<gtk::DropDown>() { picked(&row, pick); }
        }
        settle(&row, list);
    });
    // The control may come before the row has its place, or after.
    let list = controls.clone();
    row.connect_parent_notify(move |row| settle(row, &list));
    kit::tag::set(&row, "alkyon-controls", controls);
    (row, end)
}

/// A row standing alone turns its switch wherever it's clicked. In a list a click may do
/// something else.
fn settle(row: &gtk::Box, controls: &gio::ListModel) {
    if !row.parent().is_some_and(|p| p.has_css_class("deck")) { return; }
    if let Some(switch) = (0..controls.n_items()).find_map(|i| controls.item(i).and_downcast::<kit::switch::Switch>()) {
        toggled(row, &switch);
    }
}

/// Runs `press` when `row` is clicked beside its other buttons.
fn on_press(row: &gtk::Box, press: impl Fn() + 'static) {
    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.connect_released(move |g, _, x, y| {
        // Dragged off it, like any button.
        if g.widget().is_some_and(|w| x >= 0.0 && y >= 0.0 && x < w.width() as f64 && y < w.height() as f64) { press(); }
    });
    row.add_controller(click);
}

/// Makes a click anywhere on `row` turn its switch.
fn toggled(row: &gtk::Box, switch: &kit::switch::Switch) {
    if row.has_css_class("toggle") {
        return;
    }
    row.add_css_class("toggle");
    if let Some(name) = crate::desktop::name_label(row.upcast_ref()) {
        switch.update_relation(&[gtk::accessible::Relation::LabelledBy(&[name.upcast_ref()])]);
    }
    let weak = switch.downgrade();
    on_press(row, move || {
        if let Some(s) = weak.upgrade().filter(|s| s.is_sensitive()) { s.set_active(!s.is_active()); }
    });
}

/// Makes `row` open its dropdown wherever it's clicked.
fn picked(row: &gtk::Box, pick: &gtk::DropDown) {
    if row.has_css_class("pick") {
        return;
    }
    row.add_css_class("pick");
    // The choice sits against its arrow, as wide as it reads.
    pick.connect_map(snug);
    let Some(button) = pick.first_child().and_downcast::<gtk::ToggleButton>() else { return };
    let Some(list) = std::iter::successors(pick.first_child(), |c| c.next_sibling()).find_map(|c| c.downcast::<gtk::Popover>().ok()) else { return };
    list.set_halign(gtk::Align::End);
    // The button's state turns just before the list opens, by mouse or keyboard.
    let (tile, around) = (row.downgrade(), pick.downgrade());
    button.connect_state_flags_changed(move |b, _| {
        if b.state_flags().contains(gtk::StateFlags::CHECKED) && let (Some(row), Some(pick)) = (tile.upgrade(), around.upgrade()) { place(&row, &pick, &list); }
    });
    let (button, weak) = (button.downgrade(), pick.downgrade());
    on_press(row, move || {
        // "activate" would hold the button down for a quarter of a second first.
        if weak.upgrade().is_some_and(|p| p.is_sensitive()) && let Some(b) = button.upgrade() { b.set_active(true); }
    });
}

/// Has a dropdown's list open under its row and against the row's end, whatever the length of
/// the choice or what stands beside it.
fn place(row: &gtk::Box, pick: &gtk::DropDown, list: &gtk::Popover) {
    let Some(tile) = row.compute_bounds(pick) else { return };
    let x = if row.direction() == gtk::TextDirection::Rtl { tile.x() } else { tile.x() + tile.width() - pick.width() as f32 };
    list.set_offset(x.round() as i32, (tile.y() + tile.height() - pick.height() as f32 + UNDER).round() as i32);
}

fn arrow() -> gtk::Label {
    let l = kit::ui::sym("expand_more");
    l.add_css_class("arrow");
    l
}

fn snug(pick: &gtk::DropDown) {
    fn labels(w: &gtk::Widget, out: &mut Vec<gtk::Label>) {
        let mut child = w.first_child();
        while let Some(c) = child {
            if c.is::<gtk::Popover>() { return; }
            if let Some(l) = c.downcast_ref::<gtk::Label>() { out.push(l.clone()); }
            labels(&c, out);
            child = c.next_sibling();
        }
    }
    let mut found = Vec::new();
    labels(pick.upcast_ref(), &mut found);
    // One searched by name draws its choice without an arrow.
    if !found.iter().any(|l| l.has_css_class("sym")) && pick.next_sibling().is_none() && let Some(end) = pick.parent().and_downcast::<gtk::Box>() {
        end.append(&arrow());
    }
    for l in found.iter().filter(|l| !l.has_css_class("sym")) {
        l.set_width_chars(-1);
        l.set_max_width_chars(28);
    }
}
