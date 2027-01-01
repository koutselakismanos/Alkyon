//! The order each folder is listed in. A folder you haven't chosen one for takes the default:
//! newest first in Downloads and Recent, else `files_sort`.

use crate::popup::{self, Item};
use gtk::{gio, glib, prelude::*};
use std::path::Path;

/// `files_orders` maps a folder's URI to the key of its order.
const TABLE: &str = "files_orders";
const MOST: usize = 300;

/// Each order's key, name, glyph, list column and whether it runs backwards. The menus offer the
/// first `OFFERED`; a click on a list column's header reaches the rest too.
const ORDERS: [(&str, &str, &str, usize, bool); 8] = [
    ("name", "Name", "sort_by_alpha", 0, false),
    ("name-desc", "Name, Z to A", "sort_by_alpha", 0, true),
    ("modified", "Newest first", "schedule", 2, true),
    ("size", "Largest first", "straighten", 1, true),
    ("kind", "Kind", "category", 3, false),
    ("modified-asc", "Oldest first", "schedule", 2, false),
    ("size-asc", "Smallest first", "straighten", 1, false),
    ("kind-desc", "Kind, Z to A", "category", 3, true),
];
const OFFERED: usize = 5;

fn find(key: &str) -> (&'static str, &'static str, &'static str, usize, bool) {
    ORDERS.into_iter().find(|o| o.0 == key).unwrap_or(ORDERS[0])
}

pub fn label(key: &str) -> &'static str {
    find(key).1
}

/// The list column `key` sorts by, and whether backwards.
pub fn column(key: &str) -> (usize, bool) {
    let o = find(key);
    (o.3, o.4)
}

pub fn key(column: usize, descending: bool) -> &'static str {
    ORDERS.into_iter().find(|o| o.3 == column && o.4 == descending).unwrap_or(ORDERS[0]).0
}

/// The menu items that choose an order, for `win.sort`.
pub fn items() -> Vec<Item> {
    ORDERS[..OFFERED].iter().map(|o| popup::act_with(o.2, o.1, "win.sort", o.0.to_variant())).collect()
}

fn default_for(folder: &gio::File, downloads: Option<&Path>, global: &str) -> String {
    let newest = folder.uri_scheme().is_some_and(|s| s == "recent") || downloads.is_some_and(|d| folder.path().is_some_and(|p| p == d));
    if newest { "modified".into() } else { global.into() }
}

fn default_of(prefs: &toml::Table, folder: &gio::File) -> String {
    let downloads = glib::user_special_dir(glib::UserDirectory::Downloads);
    default_for(folder, downloads.as_deref(), &kit::prefs::text(prefs, "files_sort", "name"))
}

/// The key of the order `folder` is listed in.
pub fn of(prefs: &toml::Table, folder: &gio::File) -> String {
    let chosen = prefs.get(TABLE).and_then(|t| t.get(folder.uri().as_str())).and_then(|v| v.as_str());
    chosen.map(str::to_string).unwrap_or_else(|| default_of(prefs, folder))
}

/// Keeps `key` for `uri`: nothing when it's the default anyway, and `MOST` folders at most.
fn keep(table: &mut toml::Table, uri: &str, key: &str, default: &str) {
    if key == default {
        table.remove(uri);
        return;
    }
    if !table.contains_key(uri) {
        while table.len() >= MOST {
            let Some(gone) = table.keys().next().cloned() else { break };
            table.remove(&gone);
        }
    }
    table.insert(uri.to_string(), toml::Value::String(key.to_string()));
}

pub fn save(folder: &gio::File, key: &str) {
    let default = default_of(&kit::prefs::read(), folder);
    let uri = folder.uri();
    if let Err(e) = kit::prefs::update_table(TABLE, |t| keep(t, &uri, key, &default)) {
        crate::toast(&e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_and_recent_start_newest_first_the_rest_by_the_old_setting() {
        let downloads = Path::new("/home/me/Downloads");
        let of = |f: gio::File| default_for(&f, Some(downloads), "name");
        assert_eq!(of(gio::File::for_path(downloads)), "modified");
        assert_eq!(of(gio::File::for_uri("recent:///")), "modified");
        assert_eq!(of(gio::File::for_path("/home/me/Downloads/old")), "name");
        assert_eq!(default_for(&gio::File::for_path("/tmp"), None, "size"), "size");
    }

    #[test]
    fn a_default_is_not_kept_and_the_table_has_a_limit() {
        let mut t = toml::Table::new();
        keep(&mut t, "file:///a", "size", "name");
        assert_eq!(t.len(), 1);
        keep(&mut t, "file:///a", "name", "name");
        assert!(t.is_empty());
        for i in 0..MOST + 5 {
            keep(&mut t, &format!("file:///{i}"), "kind", "name");
        }
        assert_eq!(t.len(), MOST);
        assert!(t.contains_key(&format!("file:///{}", MOST + 4)));
    }

    #[test]
    fn every_column_and_direction_has_its_own_order() {
        for column_ in 0..4 {
            for desc in [false, true] {
                assert_eq!(column(key(column_, desc)), (column_, desc));
            }
        }
        assert_eq!(label("modified"), "Newest first");
    }
}
