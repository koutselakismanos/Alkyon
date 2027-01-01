//! Talking to `tetherd`, Tether's daemon: newline-delimited JSON on a Unix socket. It mirrors an
//! iPhone's notifications and calls and carries files to it.

use crate::send::{Peer, Via};
use gtk::glib;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const FLATPAK: &str = "io.github.zackb.tether";

fn sockets(runtime: &Path) -> [PathBuf; 2] {
    [runtime.join("tether/tetherd.sock"), runtime.join("app").join(FLATPAK).join("tether/tetherd.sock")]
}

/// A connection to the daemon, if it is running.
pub fn connect() -> Option<UnixStream> {
    let stream = sockets(&glib::user_runtime_dir()).iter().find_map(|p| UnixStream::connect(p).ok())?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    Some(stream)
}

pub fn installed() -> bool {
    glib::find_program_in_path("tetherd").is_some() || connect().is_some()
}

/// Starts the daemon the way Tether's own clients do: its systemd unit when that is enabled,
/// else on its own. `TETHER_NO_AUTOSTART=1` leaves it to whoever looks after it.
pub fn start_daemon() {
    if std::env::var("TETHER_NO_AUTOSTART").is_ok_and(|v| v == "1") {
        return;
    }
    let unit = |verb: &str| Command::new("systemctl").args(["--user", "--quiet", verb, "tetherd.service"]).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if unit("is-enabled") && unit("start") {
        return;
    }
    spawn(Command::new("tetherd"));
}

/// Opens Tether's own app, where phones are paired and messages read.
pub fn open_app() {
    if glib::find_program_in_path("tether-gtk").is_some() {
        spawn(Command::new("tether-gtk"));
    } else {
        let mut flatpak = Command::new("flatpak");
        flatpak.args(["run", FLATPAK]);
        spawn(flatpak);
    }
}

fn spawn(mut command: Command) {
    if let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

pub fn say(mut stream: &UnixStream, message: &Value) -> std::io::Result<()> {
    stream.write_all(format!("{message}\n").as_bytes())
}

/// A line from the daemon. The bare "OK" it answers some commands with is not a message.
pub fn message(line: &str) -> Option<Value> {
    serde_json::from_str(line.trim()).ok().filter(|v: &Value| v["command"].is_string())
}

/// Reads until `wanted` takes one of the daemon's messages.
fn wait<T>(reader: &mut impl BufRead, mut wanted: impl FnMut(&Value) -> Option<T>) -> Option<T> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if let Some(found) = message(&line).as_ref().and_then(&mut wanted) {
            return Some(found);
        }
    }
}

/// The devices a file can go to: paired ones connected over Wi-Fi, and an away iPhone that
/// Tether can wake over Bluetooth to fetch it.
pub fn peers() -> Vec<Peer> {
    let Some(stream) = connect() else { return Vec::new() };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if say(&stream, &json!({"command": "state_snapshot"})).and_then(|()| say(&stream, &json!({"command": "bt_status"}))).is_err() {
        return Vec::new();
    }
    let (mut snapshot, mut status) = (Value::Null, Value::Null);
    wait(&mut BufReader::new(&stream), |v| {
        match v["command"].as_str() {
            Some("state_snapshot") => snapshot = v.clone(),
            Some("bt_status") => status = v.clone(),
            _ => {}
        }
        (!snapshot.is_null() && !status.is_null()).then_some(())
    });
    peers_from(&snapshot, &status)
}

fn peers_from(snapshot: &Value, status: &Value) -> Vec<Peer> {
    let list = |key: &str| snapshot[key].as_array().cloned().unwrap_or_default();
    let mut out: Vec<Peer> = Vec::new();
    let mut add = |d: &Value, kind: &str| {
        let Some(fingerprint) = d["fingerprint"].as_str().filter(|f| !f.is_empty()) else { return };
        let via = Via::Tether { fingerprint: fingerprint.to_string() };
        if !out.iter().any(|p| p.via == via) {
            out.push(Peer { name: d["device_name"].as_str().unwrap_or("iPhone").to_string(), kind: kind.to_string(), via });
        }
    };
    for c in list("connected_clients").iter().filter(|c| c["paired"] == true) {
        add(c, if c["device"] == "computer" { "computer" } else { "phone" });
    }
    // The daemon only holds a file for an absent phone when it is sure which one is meant.
    let paired = list("paired_devices");
    if status["doorbell_subscribed"] == true && paired.len() == 1 {
        add(&paired[0], "phone");
    }
    out
}

/// Sends `files` one by one, telling `progress` how many are through. Gives the daemon's words
/// when a file only waits for the phone to wake.
pub fn send(fingerprint: &str, files: &[PathBuf], progress: &dyn Fn(f64)) -> Result<Option<String>, String> {
    let stream = connect().ok_or("Tether isn't running")?;
    send_on(stream, fingerprint, files, progress)
}

fn send_on(stream: UnixStream, fingerprint: &str, files: &[PathBuf], progress: &dyn Fn(f64)) -> Result<Option<String>, String> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let gone = |_| "Tether stopped".to_string();
    let _ = stream.set_read_timeout(Some(Duration::from_secs(600)));
    // The result is an event, which only subscribers get.
    say(&stream, &json!({"command": "subscribe"})).map_err(gone)?;
    let mut reader = BufReader::new(&stream);
    let mut queued = None;
    for (i, file) in files.iter().enumerate() {
        progress(i as f64 / files.len() as f64);
        let path = file.to_str().ok_or("That file's name can't be sent")?;
        let id = format!("alkyon-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        say(&stream, &json!({"command": "send_file", "path": path, "operation_id": id, "target": fingerprint})).map_err(gone)?;
        let done = wait(&mut reader, |v| (v["command"] == "file_send_complete" && v["operation_id"] == id.as_str()).then(|| v.clone())).ok_or("Tether didn't answer")?;
        let said = done["message"].as_str().unwrap_or_default().to_string();
        if done["success"] != true {
            return Err(if said.is_empty() { "Tether couldn't send".into() } else { said });
        }
        if done["queued"] == true {
            queued = Some(said);
        }
    }
    Ok(queued)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_messages_with_a_command_count() {
        assert_eq!(message("OK\n"), None);
        assert_eq!(message("{\"status\":\"ok\"}"), None);
        assert_eq!(message("{\"command\":\"bt_calls\",\"calls\":[]}\n").unwrap()["command"], "bt_calls");
    }

    #[test]
    fn files_go_to_connected_peers_or_the_one_phone_that_can_be_woken() {
        let snapshot = json!({
            "command": "state_snapshot",
            "paired_devices": [{"fingerprint": "aa", "device_name": "Ada's iPhone"}],
            "connected_clients": [
                {"fd": 9, "fingerprint": "aa", "device_name": "Ada's iPhone", "paired": true, "device": "phone"},
                {"fd": 10, "fingerprint": "aa", "device_name": "Ada's iPhone", "paired": true, "device": "phone"},
                {"fd": 11, "fingerprint": "bb", "device_name": "stranger", "paired": false, "device": "phone"},
            ],
        });
        let peers = peers_from(&snapshot, &json!({"doorbell_subscribed": false}));
        assert_eq!(peers.len(), 1);
        assert_eq!((peers[0].name.as_str(), peers[0].kind.as_str()), ("Ada's iPhone", "phone"));

        let away = json!({"paired_devices": snapshot["paired_devices"], "connected_clients": []});
        assert!(peers_from(&away, &json!({"doorbell_subscribed": false})).is_empty());
        assert_eq!(peers_from(&away, &json!({"doorbell_subscribed": true}))[0].via, Via::Tether { fingerprint: "aa".into() });
    }

    #[test]
    fn a_send_waits_for_its_own_result_and_knows_a_queued_one() {
        for (answer, want) in [
            (r#""success":true,"message":"Sent a""#, Ok(None)),
            (r#""success":true,"queued":true,"message":"Queued a""#, Ok(Some("Queued a".to_string()))),
            (r#""success":false,"message":"Send failed: x""#, Err("Send failed: x".to_string())),
        ] {
            let (here, there) = UnixStream::pair().unwrap();
            let daemon = std::thread::spawn(move || {
                let mut reader = BufReader::new(there.try_clone().unwrap());
                wait(&mut reader, |v| (v["command"] == "subscribe").then_some(()));
                let asked = wait(&mut reader, |v| (v["command"] == "send_file").then(|| v.clone())).unwrap();
                assert_eq!((asked["path"].as_str(), asked["target"].as_str()), (Some("/tmp/a"), Some("aa")));
                let mut w = &there;
                writeln!(w, "OK\n{{\"command\":\"file_send_complete\",\"operation_id\":\"other\",\"success\":false}}").unwrap();
                writeln!(w, "{{\"command\":\"file_send_complete\",\"operation_id\":{},{answer}}}", asked["operation_id"]).unwrap();
            });
            assert_eq!(send_on(here, "aa", &[PathBuf::from("/tmp/a")], &|_| {}), want);
            daemon.join().unwrap();
        }
    }
}
