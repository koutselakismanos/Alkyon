//! Looks once a day for a new Alkyon and says so in a notification. Nothing is installed from
//! here: its button opens Settings > Updates.
use crate::{app::App, config};
use gtk::{gio, glib, prelude::*};
use kit::update::{self, Check, State};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const IFACE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const DAY: u64 = 24 * 60 * 60;

thread_local! {
    static LOOKING: Cell<bool> = const { Cell::new(false) };
    static WAITING: RefCell<Option<gio::SignalSubscription>> = const { RefCell::new(None) };
}

/// First a little after the start, then each hour whether a day has passed.
pub fn start(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    glib::timeout_add_seconds_local_once(120, move || {
        look(weak.clone());
        glib::timeout_add_seconds_local(60 * 60, move || {
            look(weak.clone());
            glib::ControlFlow::Continue
        });
    });
}

/// When the last look that reached GitHub was, so that restarts don't look again.
fn stamp() -> PathBuf {
    glib::user_cache_dir().join("alkyon/update-looked")
}

/// The newest version already said. `alkyon downgrade` writes it too.
fn seen() -> PathBuf {
    glib::user_cache_dir().join("alkyon-update.seen")
}

fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| last > now || now - last >= DAY)
}

/// The sha and text of what to say about `check`, if it is news.
fn news<'a>(check: &'a Check, seen: &str) -> Option<(&'a str, String)> {
    let (newest, _) = check.newest.as_ref()?;
    if check.state != State::New || newest == seen.trim() { return None; }
    Some((newest, check.changes.iter().take(3).map(String::as_str).collect::<Vec<_>>().join("\n")))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn look(app: std::rc::Weak<App>) {
    if !update::daily(&kit::prefs::read()).1 { return; }
    let Some(engine) = update::engine() else { return };
    let last = std::fs::read_to_string(stamp()).ok().and_then(|s| s.trim().parse().ok());
    if !due(last, now()) || LOOKING.replace(true) { return; }
    glib::spawn_future_local(async move {
        let answer = update::ask(&engine, &["update", "--check"]).await;
        LOOKING.set(false);
        // Offline and signed out say nothing, and are tried again in an hour.
        let Some(check) = answer.ok().and_then(|text| update::check(&text)) else { return };
        if check.state == State::SignIn { return; }
        let _ = std::fs::create_dir_all(glib::user_cache_dir().join("alkyon"));
        let _ = kit::atomic::write(&stamp(), now().to_string());
        let before = std::fs::read_to_string(seen()).unwrap_or_default();
        let Some((sha, body)) = news(&check, &before) else { return };
        match notify(app, &body).await {
            Ok(()) => { let _ = kit::atomic::write(&seen(), sha); }
            Err(e) => eprintln!("alkyon: could not say that an update is ready: {e}"),
        }
    });
}

async fn notify(app: std::rc::Weak<App>, body: &str) -> Result<(), glib::Error> {
    let conn = gio::bus_get_future(gio::BusType::Session).await?;
    let capabilities = conn.call_future(Some(IFACE), PATH, IFACE, "GetCapabilities", None, None, gio::DBusCallFlags::NONE, 2000).await?;
    let markup = capabilities.get::<(Vec<String>,)>().is_some_and(|(c,)| c.iter().any(|c| c == "body-markup"));
    let body = if markup { glib::markup_escape_text(body).to_string() } else { body.to_string() };
    let actions = vec!["default", "Update", "update", "Update"];
    let hints = glib::VariantDict::new(None);
    let args = ("Alkyon", 0u32, "dev.alkyon.Settings", "A new Alkyon is ready", body.as_str(), actions, hints, -1i32).to_variant();
    let reply = conn.call_future(Some(IFACE), PATH, IFACE, "Notify", Some(&args), None, gio::DBusCallFlags::NONE, 2000).await?;
    let Some((id,)) = reply.get::<(u32,)>() else { return Ok(()) };
    let waiting = conn.subscribe_to_signal(Some(IFACE), Some(IFACE), Some("ActionInvoked"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |signal| {
        let Some((invoked, action)) = signal.parameters.get::<(u32, String)>() else { return };
        if invoked != id || !matches!(action.as_str(), "default" | "update") { return; }
        if let Some(app) = app.upgrade() { config::settings("updates", &app.cfg); }
    });
    WAITING.with(|w| *w.borrow_mut() = Some(waiting));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_looks_once_a_day() {
        assert!(due(None, 5));
        assert!(!due(Some(100), 100 + DAY - 1));
        assert!(due(Some(100), 100 + DAY));
        // The clock was set back.
        assert!(due(Some(100), 50));
    }

    #[test]
    fn a_new_version_is_said_once_with_three_changes() {
        let check = update::check("state\tnew\nnewest\tabc\t1\nchange\ta\nchange\tb\nchange\tc\nchange\td\n").unwrap();
        assert_eq!(news(&check, ""), Some(("abc", "a\nb\nc".into())));
        assert_eq!(news(&check, "abc\n"), None);
        assert_eq!(news(&update::check("state\tcurrent\nnewest\tabc\t1\n").unwrap(), ""), None);
    }
}
