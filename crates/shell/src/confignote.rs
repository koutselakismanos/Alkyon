//! Says so when config.toml can't be used: the shell keeps its last valid settings.
use crate::config;
use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;

const IFACE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

thread_local! {
    static SHOWN: RefCell<Option<(String, Option<kit::prefs::Recovery>)>> = const { RefCell::new(None) };
    static WAITING: RefCell<Option<gio::SignalSubscription>> = const { RefCell::new(None) };
}

/// Notifies once per distinct problem, and again if it comes back after being fixed.
pub fn check() {
    let problem = kit::prefs::problem().map(|message| (message, kit::prefs::Recovery::available()));
    if SHOWN.with(|s| s.replace(problem.clone())) == problem {
        return;
    }
    WAITING.with(|w| w.borrow_mut().take());
    let Some((problem, recovery)) = problem else { return };
    glib::spawn_future_local(async move {
        let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
        let mut actions = vec!["default", "Open", "open", "Open Config"];
        let body = if recovery.is_some() {
            actions.extend(["restore", "Restore Backup"]);
            format!("{problem}. Using the last valid settings.")
        } else {
            format!("{problem}. Fix the file to save changes.")
        };
        let hints = glib::VariantDict::new(None);
        let args = ("Alkyon", 0u32, "dev.alkyon.Settings", "Settings file has an error", body.as_str(), actions, hints, 0i32).to_variant();
        let reply = conn.call_future(Some(IFACE), PATH, IFACE, "Notify", Some(&args), None, gio::DBusCallFlags::NONE, 2000).await;
        let reply = match reply {
            Ok(reply) => reply,
            Err(e) => {
                eprintln!("alkyon: could not send configuration notification: {e}");
                return;
            }
        };
        let Some((id,)) = reply.get::<(u32,)>() else { return };
        let waiting = conn.subscribe_to_signal(Some(IFACE), Some(IFACE), Some("ActionInvoked"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |signal| {
            let Some((invoked, action)) = signal.parameters.get::<(u32, String)>() else { return };
            if invoked != id { return; }
            match action.as_str() {
                "open" | "default" => config::edit(&config::Config::default()),
                "restore" => if let Some(backup) = &recovery {
                    if let Err(e) = backup.restore() {
                        eprintln!("alkyon: could not restore config.toml: {e}");
                        SHOWN.with(|s| s.borrow_mut().take());
                        glib::idle_add_local_once(check);
                    }
                },
                _ => {}
            }
        });
        WAITING.with(|w| *w.borrow_mut() = Some(waiting));
    });
}
