use gtk::{gio, glib, prelude::*};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

pub fn candidate(items: &[gio::FileInfo]) -> Option<String> {
    let [item] = items else { return None };
    if crate::pane::is_dir(item) {
        return None;
    }
    let file = crate::pane::target_of(item)?;
    if !file.is_native() {
        return None;
    }
    let path = file.path()?;
    let text = path.to_str()?;
    (kit::wallfocus::is_image(&path) && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

// A crashed shell can leave a socket behind. Probe it without waiting on GTK.
fn listening(path: &Path) -> bool {
    let Ok(socket) = gio::Socket::new(
        gio::SocketFamily::Unix,
        gio::SocketType::Stream,
        gio::SocketProtocol::Default,
    ) else {
        return false;
    };
    socket.set_blocking(false);
    gio::prelude::SocketExt::connect(
        &socket,
        &gio::UnixSocketAddress::new(path),
        gio::Cancellable::NONE,
    )
    .is_ok()
}

pub fn running() -> bool {
    listening(&glib::user_runtime_dir().join("alkyon.sock"))
}

fn request(socket: &Path, output: &str, path: &str) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    serde_json::to_writer(&mut stream, &["wallpaper-on", output, path])?;
    stream.write_all(b"\n")?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim().to_owned())
}

pub fn set(path: String) {
    let output = crate::files()
        .and_then(|f| f.window.surface())
        .and_then(|s| s.display().monitor_at_surface(&s))
        .map(|m| kit::screens::name(&m))
        .unwrap_or_default();
    glib::spawn_future_local(async move {
        let reply = gio::spawn_blocking(move || {
            request(&glib::user_runtime_dir().join("alkyon.sock"), &output, &path)
        })
        .await;
        match reply {
            Ok(Ok(s)) if s == "ok" => {}
            Ok(Ok(s)) if !s.is_empty() => crate::toast(&s),
            _ => crate::toast("Could not reach Alkyon"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn only_one_local_picture_can_be_a_wallpaper() {
        let item = |uri: &str| {
            let info = gio::FileInfo::new();
            info.set_file_type(gio::FileType::Regular);
            info.set_attribute_object("standard::file", &gio::File::for_uri(uri));
            info
        };
        let picture = item("file:///home/me/a%20b.PNG");
        assert_eq!(
            candidate(std::slice::from_ref(&picture)).as_deref(),
            Some("/home/me/a b.PNG")
        );
        assert!(candidate(&[picture.clone(), picture.clone()]).is_none());
        assert!(candidate(&[item("sftp://host/a.png")]).is_none());
        assert!(candidate(&[item("file:///home/me/readme.txt")]).is_none());
        assert!(candidate(&[item("file:///home/me/a%0Ab.png")]).is_none());
        picture.set_file_type(gio::FileType::Directory);
        assert!(candidate(&[picture]).is_none());
    }

    #[test]
    fn live_socket_accepts_the_exact_path_and_stale_socket_is_hidden() {
        let dir = std::env::temp_dir().join(format!("alkyon-wallpaper-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let socket = dir.join("alkyon.sock");
        assert!(!listening(&socket));
        let listener = UnixListener::bind(&socket).unwrap();
        assert!(listening(&socket));
        drop(listener.accept().unwrap());
        let path = "/home/me/A \"photo\" \\ İstanbul.jpg";
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Vec<String>>(&line).unwrap(),
                ["wallpaper-on", "DP-2", path]
            );
            conn.write_all(b"ok\n").unwrap();
        });
        assert_eq!(request(&socket, "DP-2", path).unwrap(), "ok");
        server.join().unwrap();
        assert!(!listening(&socket));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
