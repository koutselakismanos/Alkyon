//! Says that long work ended: a notification the shell answers with a chime and a mark on the
//! app's dock icon. Any app can ask for the same with the `sound-name` hint `complete`.

use gtk::{gio, glib, prelude::*};
use std::collections::HashMap;

/// Work shorter than this ends in front of you: saying so would be noise.
pub const LONG: std::time::Duration = std::time::Duration::from_secs(10);

/// Sends it. `entry` is the app's desktop file id without `.desktop`, or empty.
pub fn notify(app: &str, entry: &str, summary: &str, body: &str) {
    let (app, entry, summary, body) = (app.to_string(), entry.to_string(), summary.to_string(), body.to_string());
    glib::spawn_future_local(async move {
        let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
        let mut hints: HashMap<&str, glib::Variant> = HashMap::from([("sound-name", "complete".to_variant())]);
        if !entry.is_empty() {
            hints.insert("desktop-entry", entry.to_variant());
        }
        let actions: Vec<String> = Vec::new();
        let args = (app.as_str(), 0u32, "", summary.as_str(), body.as_str(), actions, hints, -1i32).to_variant();
        let name = "org.freedesktop.Notifications";
        if let Err(e) = conn.call_future(Some(name), "/org/freedesktop/Notifications", name, "Notify", Some(&args), None, gio::DBusCallFlags::NONE, 3000).await {
            eprintln!("alkyon: could not say that it finished: {e}");
        }
    });
}
