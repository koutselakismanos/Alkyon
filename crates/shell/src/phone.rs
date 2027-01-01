//! The iPhone, as Tether's daemon sees it: battery, carrier, the notifications it mirrors and
//! the calls going on. The notch's Phone tab draws it; one subscribed connection keeps it current.

use crate::app::{App, Ending, Peek};
use gtk::{gdk, glib, prelude::*};
use kit::tether;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How many notifications the tab lists, and how many are kept so dismissed ones make room.
const SHOWN: usize = 12;
const KEPT: usize = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub uid: u32,
    pub app: String,
    pub title: String,
    pub text: String,
    pub dismissable: bool,
    at: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub path: String,
    pub who: String,
    /// Waiting to be answered.
    pub ringing: bool,
    state: String,
}

impl Call {
    pub fn label(&self) -> String {
        let who = &self.who;
        match self.state.as_str() {
            "incoming" | "waiting" => format!("Incoming call from {who}"),
            "dialing" | "alerting" => format!("Calling {who}"),
            "held" | "response_and_hold" => format!("On hold: {who}"),
            _ => format!("On a call with {who}"),
        }
    }
}

#[derive(Clone)]
pub struct Phone {
    /// Its Bluetooth address, or its certificate's fingerprint when paired over Wi-Fi only.
    pub id: String,
    pub name: String,
    pub reachable: bool,
    /// Why it isn't reachable, in the daemon's words when it has them.
    pub why: String,
    pub battery: Option<i32>,
    /// The carrier with its strength, 0 to 5.
    pub signal: Option<String>,
    /// Why notifications can't arrive yet, when they can't.
    pub notes_why: String,
    pub notes: Vec<Note>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Clipboard,
    Open,
}

const ACTIONS: [(Action, &str, &str); 2] = [(Action::Clipboard, "content_paste_go", "Send clipboard"), (Action::Open, "open_in_new", "Open Tether")];

/// A device paired or connected over Wi-Fi.
#[derive(Default)]
struct Wifi {
    id: String,
    name: String,
    connected: bool,
    computer: bool,
}

/// What the daemon has said.
#[derive(Default)]
struct Model {
    address: String,
    /// The phone can be woken over Bluetooth to fetch what is waiting for it.
    doorbell: bool,
    /// Bluetooth devices, by address and name.
    devices: Vec<(String, String)>,
    wifi: Vec<Wifi>,
    connection: Value,
    notes: Vec<Note>,
    calls: Vec<Call>,
}

/// What a message leaves to do.
#[derive(Default, Debug, PartialEq)]
struct Then {
    ask: Vec<&'static str>,
    /// Who just started ringing.
    ringing: Vec<String>,
    /// A status line to show.
    said: Option<String>,
    /// A login code that just arrived, with who sent it.
    code: Option<(String, String)>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn note_from(v: &Value) -> Option<Note> {
    let uid = u32::try_from(v["uid"].as_u64()?).ok()?;
    let app = [text(&v["app_name"]), text(&v["app_id"])].into_iter().find(|a| !a.is_empty()).unwrap_or_default();
    let body = [text(&v["subtitle"]), text(&v["body"])].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
    // Of an incoming call (category 1), the action would decline it.
    let dismissable = v["negative_action"] == true && v["category"] != 1;
    Some(Note { uid, app, title: text(&v["title"]), text: body.replace('\n', " "), dismissable, at: v["timestamp"].as_i64().unwrap_or(0) })
}

fn code_in(n: &Note) -> Option<String> {
    kit::codes::login_code(&format!("{}\n{}", n.title, n.text))
}

fn call_from(v: &Value) -> Option<Call> {
    let state = text(&v["state"]);
    if state == "disconnected" {
        return None;
    }
    let who = [text(&v["name"]), text(&v["number"])].into_iter().find(|w| !w.is_empty()).unwrap_or_else(|| "Unknown caller".into());
    Some(Call { path: text(&v["path"]), who, ringing: v["ringing"] == true, state })
}

impl Model {
    /// Takes in a message; `None` for one that changes nothing here.
    fn take(&mut self, m: &Value) -> Option<Then> {
        let mut then = Then::default();
        match m["command"].as_str()? {
            "state_snapshot" => {
                self.wifi = array(&m["paired_devices"]).iter().map(|d| Wifi { id: text(&d["fingerprint"]), name: text(&d["device_name"]), ..Wifi::default() }).collect();
                for c in array(&m["connected_clients"]).iter().filter(|c| c["paired"] == true) {
                    self.connected(c);
                }
            }
            "client_connected" if m["paired"] == true => self.connected(m),
            "client_disconnected" | "pair_accepted" | "forget_device_result" => then.ask.push("state_snapshot"),
            "bt_status" => {
                let address = text(&m["device_address"]);
                self.doorbell = m["doorbell_subscribed"] == true;
                if address != self.address {
                    self.address = address;
                    then.ask.extend(["bt_list_devices", "bt_connection", "bt_list_notifications", "bt_list_calls"]);
                }
            }
            "bt_pair_result" | "bt_unpair_result" => then.ask.extend(["bt_status", "bt_list_devices"]),
            "bt_devices" => self.devices = array(&m["devices"]).iter().map(|d| (text(&d["address"]), text(&d["name"]))).collect(),
            "bt_connection_changed" => {
                if m["ancs_ready"] == true && self.connection["ancs_ready"] != true {
                    then.ask.push("bt_list_notifications");
                }
                if m["calls"]["available"] != true {
                    self.calls.clear();
                }
                self.connection = m.clone();
            }
            "bt_notifications" => {
                self.notes = array(&m["notifications"]).iter().filter_map(note_from).collect();
                self.sort();
            }
            "bt_notification" => {
                let note = note_from(m)?;
                // An update to one already here doesn't offer its code again.
                if let Some(code) = code_in(&note)
                    && !self.notes.iter().any(|n| n.uid == note.uid && code_in(n).as_deref() == Some(code.as_str()))
                    && m["category"] != 1
                {
                    let from = [&note.title, &note.app].into_iter().find(|w| !w.is_empty()).map_or_else(|| "iPhone".to_string(), |w| w.chars().take(32).collect());
                    then.code = Some((code, from));
                }
                self.notes.retain(|n| n.uid != note.uid);
                self.notes.insert(0, note);
                self.sort();
            }
            "bt_notification_removed" => self.forget(m)?,
            "bt_notification_action_result" if m["success"] == true => self.forget(m)?,
            "bt_notification_action_result" => then.said = Some("The iPhone couldn't dismiss it".into()),
            "bt_calls" => {
                let calls: Vec<Call> = array(&m["calls"]).iter().filter_map(call_from).collect();
                then.ringing = calls.iter().filter(|c| c.ringing && !self.calls.iter().any(|old| old.ringing && old.path == c.path)).map(|c| c.who.clone()).collect();
                self.calls = calls;
            }
            "bt_call_result" if m["success"] != true => then.said = Some([text(&m["message"]), "The call didn't go through".into()].into_iter().find(|t| !t.is_empty()).unwrap_or_default()),
            "clipboard_content" => {
                let empty = text(&m["content"]).is_empty() && m["image"] != true;
                then.said = Some(
                    if empty {
                        "The clipboard is empty"
                    } else if self.wifi.iter().any(|w| w.connected && !w.computer) {
                        "Clipboard sent"
                    } else if self.doorbell {
                        "Tap the notice on your iPhone to get it"
                    } else {
                        "Open Tether on your iPhone to get it"
                    }
                    .into(),
                );
            }
            _ => return None,
        }
        Some(then)
    }

    fn connected(&mut self, c: &Value) {
        let (id, name) = (text(&c["fingerprint"]), text(&c["device_name"]));
        let computer = c["device"] == "computer";
        self.wifi.retain(|w| w.id != id);
        self.wifi.push(Wifi { id, name, connected: true, computer });
    }

    fn sort(&mut self) {
        self.notes.sort_by(|a, b| (b.at, b.uid).cmp(&(a.at, a.uid)));
        self.notes.truncate(KEPT);
    }

    fn forget(&mut self, m: &Value) -> Option<()> {
        let uid = m["uid"].as_u64()?;
        self.notes.retain(|n| n.uid as u64 != uid);
        Some(())
    }

    /// The phone picked for Bluetooth, else one known over Wi-Fi.
    fn phone(&self) -> Option<Phone> {
        let wifi = self.wifi.iter().filter(|w| !w.computer).max_by_key(|w| w.connected);
        let (id, name) = if self.address.is_empty() {
            let w = wifi?;
            (w.id.clone(), w.name.clone())
        } else {
            let found = self.devices.iter().find(|(a, _)| a.eq_ignore_ascii_case(&self.address)).map(|(_, n)| n.clone());
            (self.address.clone(), found.filter(|n| !n.is_empty()).or_else(|| wifi.map(|w| w.name.clone())).unwrap_or_default())
        };
        let c = &self.connection;
        let bluetooth = !self.address.is_empty() && (c["classic_connected"] == true || c["le_connected"] == true);
        let reachable = bluetooth || wifi.is_some_and(|w| w.connected);
        let why = match c["link_reason"].as_str() {
            _ if reachable => String::new(),
            Some(r) if !self.address.is_empty() && !r.is_empty() => r.to_string(),
            _ => "Open Tether on your iPhone".into(),
        };
        let calls = &c["calls"];
        let signal = (bluetooth && calls["available"] == true && calls["indicators"] != false).then(|| {
            if calls["service"] == false {
                return "No service".to_string();
            }
            let carrier = [text(&calls["operator"]), "Signal".into()].into_iter().find(|t| !t.is_empty()).unwrap_or_default();
            format!("{carrier} {}/5", calls["signal"].as_u64().unwrap_or(0).min(5))
        });
        let notes_why = match (c["ancs_ready"] == true, c["ancs_reason"].as_str()) {
            (false, Some(r)) if reachable => r.to_string(),
            _ => String::new(),
        };
        Some(Phone {
            id,
            name: if name.is_empty() { "iPhone".into() } else { name },
            reachable,
            why,
            battery: c["battery"].as_i64().filter(|_| bluetooth).map(|b| b.clamp(0, 100) as i32),
            signal,
            notes_why,
            notes: self.notes.iter().take(SHOWN).cloned().collect(),
        })
    }
}

#[derive(Default)]
struct State {
    /// Where to write while the daemon is there.
    link: Option<UnixStream>,
    installed: bool,
    model: Model,
    /// A short status line from the last action, such as why a call didn't go through, and when it was set.
    note: Option<(String, i64)>,
    watching: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn phone() -> Option<Phone> {
    STATE.with(|s| s.borrow().model.phone())
}

pub fn calls() -> Vec<Call> {
    STATE.with(|s| s.borrow().model.calls.clone())
}

/// Whether the daemon is there; without it the tab says what is missing.
pub fn daemon() -> bool {
    STATE.with(|s| s.borrow().link.is_some())
}

pub fn installed() -> bool {
    STATE.with(|s| s.borrow().installed)
}

/// The last action's status line, for a few seconds after it was set.
pub fn note() -> Option<String> {
    let now = glib::monotonic_time();
    STATE.with(|s| s.borrow().note.clone()).filter(|(_, at)| now - at < 6_000_000).map(|(n, _)| n)
}

fn set_note(app: &Rc<App>, text: String) {
    STATE.with(|s| s.borrow_mut().note = Some((text, glib::monotonic_time())));
    app.redraw();
    // Clear it from the screen once it expires.
    let weak = Rc::downgrade(app);
    glib::timeout_add_local_once(Duration::from_millis(6100), move || {
        if let Some(app) = weak.upgrade() {
            app.redraw();
        }
    });
}

/// The buttons for the phone, as an action, its icon and its name.
pub fn actions() -> &'static [(Action, &'static str, &'static str)] {
    &ACTIONS
}

fn send(message: Value) {
    STATE.with(|s| {
        if let Some(link) = &s.borrow().link {
            let _ = tether::say(link, &message);
        }
    });
}

fn ask(commands: &[&str]) {
    for c in commands {
        send(json!({ "command": c }));
    }
}

enum Link {
    Up(UnixStream),
    Said(Value),
    Down { installed: bool },
}

/// Keeps a connection to the daemon, starting it once if it is installed and not running.
fn follow(tx: async_channel::Sender<Link>) {
    let mut started = false;
    loop {
        if let Some(stream) = tether::connect() {
            let Ok(writer) = stream.try_clone() else { return };
            if tx.send_blocking(Link::Up(writer)).is_err() {
                return;
            }
            for line in BufReader::new(stream).split(b'\n') {
                let Ok(line) = line else { break };
                if let Some(m) = tether::message(&String::from_utf8_lossy(&line))
                    && tx.send_blocking(Link::Said(m)).is_err()
                {
                    return;
                }
            }
        }
        let installed = tether::installed();
        if tx.send_blocking(Link::Down { installed }).is_err() {
            return;
        }
        if installed && !std::mem::replace(&mut started, true) {
            tether::start_daemon();
            std::thread::sleep(Duration::from_millis(500));
        } else {
            std::thread::sleep(Duration::from_secs(3));
        }
    }
}

/// Connects once for the life of the shell.
pub fn watch(app: &Rc<App>) {
    if STATE.with(|s| std::mem::replace(&mut s.borrow_mut().watching, true)) {
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    let _ = std::thread::Builder::new().name("alkyon-tether".into()).spawn(move || follow(tx));
    let weak: Weak<App> = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        while let Ok(link) = rx.recv().await {
            let Some(app) = weak.upgrade() else { break };
            let before = level();
            let then = match link {
                Link::Up(stream) => {
                    STATE.with(|s| {
                        let mut s = s.borrow_mut();
                        (s.link, s.installed) = (Some(stream), true);
                    });
                    ask(&["subscribe", "bt_status", "bt_list_devices", "bt_list_notifications", "bt_list_calls"]);
                    Then::default()
                }
                Link::Said(m) => {
                    let Some(then) = STATE.with(|s| s.borrow_mut().model.take(&m)) else { continue };
                    then
                }
                Link::Down { installed } => {
                    let same = STATE.with(|s| {
                        let mut s = s.borrow_mut();
                        let same = s.link.is_none() && s.installed == installed;
                        (s.link, s.installed, s.model) = (None, installed, Model::default());
                        same
                    });
                    if same {
                        continue;
                    }
                    Then::default()
                }
            };
            ask(&then.ask);
            for who in then.ringing {
                app.request(Peek::Call { who });
            }
            // The announcement goes with the ringing.
            if matches!(&*app.peek.borrow(), Some(Peek::Call { .. })) && !calls().iter().any(|c| c.ringing) {
                app.dismiss(Ending::Closed);
            }
            if let Some(said) = then.said {
                set_note(&app, said);
            }
            // Do Not Disturb keeps it in the Phone tab only, as it may be hiding a shared screen.
            if let Some((code, from)) = then.code
                && app.prefs.borrow().modes.allows_notification("", app.dnd.get(), false)
            {
                crate::typing::suggest(Some((&code, &from)));
                app.request(Peek::Code { code, from });
            }
            if level() != before {
                crate::batterylog::note(&app);
                if let Some(c) = app.control.borrow().as_ref() {
                    c.changed();
                }
            }
            app.redraw();
        }
    });
}

fn level() -> Option<(i32, bool)> {
    phone().and_then(|p| p.battery.map(|b| (b, p.reachable)))
}

/// Types `code` into whatever has the keyboard, which a click on the island leaves where it
/// was. Typed rather than pasted, so it never reaches the clipboard or its history.
pub fn paste_code(app: &Rc<App>, code: String) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let _quiet = crate::typing::pause();
        if crate::providers::wtype(&["-"], Some(&code)).await {
            return;
        }
        let Some(display) = gdk::Display::default() else { return };
        // Marked as a secret, which keeps it out of the history.
        let parts = [gdk::ContentProvider::for_value(&code.to_value()), gdk::ContentProvider::for_bytes("x-kde-passwordManagerHint", &glib::Bytes::from_static(b"secret"))];
        if display.clipboard().set_content(Some(&gdk::ContentProvider::new_union(&parts))).is_ok() {
            app.request(Peek::Note { text: "Code copied".into() });
        }
    });
}

/// Asks the daemon again about what it doesn't announce.
pub fn refresh(app: &Rc<App>) {
    watch(app);
    ask(&["state_snapshot", "bt_status", "bt_list_devices", "bt_connection"]);
}

pub fn act(action: Action) {
    match action {
        Action::Clipboard => send(json!({"command": "clipboard_send"})),
        Action::Open => tether::open_app(),
    }
}

/// Answers or ends the call at `path`.
pub fn answer(path: &str, yes: bool) {
    send(json!({"command": "bt_call_action", "action": if yes { "answer" } else { "hangup" }, "path": path}));
}

/// Dismisses a notification on the iPhone itself.
pub fn dismiss(note: &Note) {
    send(json!({"command": "bt_notification_action", "uid": note.uid, "action": "negative"}));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(model: &mut Model, m: Value) -> Then {
        model.take(&m).expect("a message the model knows")
    }

    fn paired() -> Model {
        let mut m = Model::default();
        let then = take(&mut m, json!({"command": "bt_status", "device_address": "AA:BB:CC:DD:EE:FF", "doorbell_subscribed": false}));
        assert!(then.ask.contains(&"bt_connection"));
        take(&mut m, json!({"command": "bt_devices", "devices": [{"address": "aa:bb:cc:dd:ee:ff", "name": "Ada's iPhone"}]}));
        m
    }

    #[test]
    fn a_new_message_with_a_code_offers_it_once() {
        let mut m = paired();
        let message = json!({"command": "bt_notification", "uid": 7, "app_name": "Messages", "title": "MyBank", "body": "Your code is 482913", "timestamp": 30});
        assert_eq!(take(&mut m, message.clone()).code, Some(("482913".into(), "MyBank".into())));
        assert_eq!(take(&mut m, message).code, None);
        // The list asked for on connecting is old news.
        let listed = take(&mut m, json!({"command": "bt_notifications", "notifications": [{"uid": 8, "title": "MyBank", "body": "Your code is 111222"}]}));
        assert_eq!(listed.code, None);
    }

    #[test]
    fn nothing_paired_is_no_phone() {
        let mut m = Model::default();
        take(&mut m, json!({"command": "state_snapshot", "paired_devices": [], "connected_clients": []}));
        take(&mut m, json!({"command": "bt_status", "device_address": ""}));
        take(&mut m, json!({"command": "bt_connection_changed", "device_present": false, "link_reason": "No paired iPhone selected."}));
        assert!(m.phone().is_none());
    }

    #[test]
    fn the_link_gives_its_reason_until_it_is_up() {
        let mut m = paired();
        take(&mut m, json!({"command": "bt_connection_changed", "classic_connected": false, "le_connected": false, "link_reason": "Out of range", "battery": null, "calls": null}));
        let p = m.phone().unwrap();
        assert_eq!((p.name.as_str(), p.reachable, p.why.as_str(), p.battery), ("Ada's iPhone", false, "Out of range", None));
        let then = take(&mut m, json!({"command": "bt_connection_changed", "classic_connected": true, "ancs_ready": true, "battery": 80,
            "calls": {"available": true, "indicators": true, "service": true, "operator": "Vodafone", "signal": 4, "battery": 4}}));
        assert_eq!(then.ask, ["bt_list_notifications"]);
        let p = m.phone().unwrap();
        assert_eq!((p.reachable, p.battery, p.signal.as_deref()), (true, Some(80), Some("Vodafone 4/5")));
    }

    #[test]
    fn a_phone_over_wifi_only_shows_and_a_computer_does_not() {
        let mut m = Model::default();
        take(&mut m, json!({"command": "client_connected", "paired": true, "fingerprint": "cc", "device_name": "desk", "device": "computer"}));
        assert!(m.phone().is_none());
        take(&mut m, json!({"command": "client_connected", "paired": true, "fingerprint": "aa", "device_name": "iPhone", "device": "phone"}));
        let p = m.phone().unwrap();
        assert_eq!((p.id.as_str(), p.reachable), ("aa", true));
    }

    #[test]
    fn notifications_come_newest_first_and_go_when_dismissed() {
        let mut m = paired();
        take(&mut m, json!({"command": "bt_notifications", "notifications": [
            {"uid": 1, "app_name": "Mail", "title": "Old", "subtitle": "", "body": "a\nb", "timestamp": 10, "negative_action": true}]}));
        take(&mut m, json!({"command": "bt_notification", "uid": 2, "app_id": "com.x", "app_name": "", "title": "New", "body": "c", "timestamp": 20, "negative_action": false}));
        let notes = m.phone().unwrap().notes;
        assert_eq!(notes.iter().map(|n| (n.uid, n.app.as_str(), n.text.as_str(), n.dismissable)).collect::<Vec<_>>(), [(2, "com.x", "c", false), (1, "Mail", "a b", true)]);
        assert_eq!(take(&mut m, json!({"command": "bt_notification_action_result", "uid": 1, "success": false})).said.as_deref(), Some("The iPhone couldn't dismiss it"));
        assert_eq!(m.notes.len(), 2);
        take(&mut m, json!({"command": "bt_notification_action_result", "uid": 1, "success": true}));
        take(&mut m, json!({"command": "bt_notification_removed", "uid": 2}));
        assert!(m.notes.is_empty());
    }

    #[test]
    fn a_call_rings_once_and_ends() {
        let mut m = paired();
        let ringing = json!({"command": "bt_calls", "calls": [{"path": "/c1", "number": "+301", "withheld": false, "name": "Ada", "state": "incoming", "ringing": true}]});
        assert_eq!(take(&mut m, ringing.clone()).ringing, ["Ada"]);
        assert!(take(&mut m, ringing).ringing.is_empty());
        assert_eq!(m.calls[0].label(), "Incoming call from Ada");
        take(&mut m, json!({"command": "bt_calls", "calls": [{"path": "/c1", "number": "+301", "name": "", "state": "active", "ringing": false}]}));
        assert_eq!((m.calls[0].label().as_str(), m.calls[0].ringing), ("On a call with +301", false));
        take(&mut m, json!({"command": "bt_calls", "calls": [{"path": "/c1", "state": "disconnected"}]}));
        assert!(m.calls.is_empty());
    }

    #[test]
    fn an_unknown_message_changes_nothing() {
        assert!(Model::default().take(&json!({"command": "bt_threads", "threads": []})).is_none());
    }
}
