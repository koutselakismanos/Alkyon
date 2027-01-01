//! Asks the running shell to do something, as alkyonctl does. Blocks: call it off the main thread.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// The shell's answer, or nothing when it isn't running or takes too long.
pub fn shell(words: &[String]) -> Option<String> {
    let mut stream = UnixStream::connect(gtk::glib::user_runtime_dir().join("alkyon.sock")).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(1500))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(100))).ok()?;
    writeln!(stream, "{}", serde_json::to_string(words).ok()?).ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    Some(line.trim().to_string())
}
