use gtk::{cairo, gdk, gio, glib, prelude::*};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct Prefs {
    pub dir: PathBuf,
    pub name: String,
    pub format: String,
    pub after: String,
    pub save_on_copy: bool,
    pub cursor: bool,
    pub loupe: bool,
    pub notify: bool,
    pub float: bool,
    pub palette: Vec<String>,
}

pub fn prefs() -> Prefs {
    let t = kit::prefs::read();
    let pictures = glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(|| glib::home_dir().join("Pictures"));
    let dir = kit::prefs::text(&t, "snap_dir", "");
    let mut palette = kit::prefs::list(&t, "snap_palette");
    palette.retain(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit()));
    if palette.is_empty() {
        palette = ["#ff3b30", "#ff9500", "#ffcc00", "#34c759", "#0a84ff", "#bf5af2", "#ffffff", "#111111"].iter().map(|s| s.to_string()).collect();
    }
    Prefs {
        dir: if dir.is_empty() { pictures.join("Screenshots") } else { kit::prefs::home(&dir) },
        name: kit::prefs::text(&t, "snap_name", "Screenshot %Y-%m-%d at %H.%M.%S"),
        format: kit::prefs::text(&t, "snap_format", "png"),
        after: kit::prefs::text(&t, "snap_after", "copy"),
        save_on_copy: kit::prefs::flag(&t, "snap_save_on_copy", true),
        cursor: kit::prefs::flag(&t, "snap_cursor", false),
        loupe: kit::prefs::flag(&t, "snap_loupe", false),
        notify: kit::prefs::flag(&t, "snap_notify", true),
        float: kit::prefs::flag(&t, "snap_float", true),
        palette,
    }
}

pub fn texture(surface: &cairo::ImageSurface) -> Option<gdk::Texture> {
    surface.flush();
    let (w, h) = (surface.width(), surface.height());
    let mut copy = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = cairo::Context::new(&copy).ok()?;
        cr.set_source_surface(surface, 0.0, 0.0).ok()?;
        cr.paint().ok()?;
    }
    copy.flush();
    let data = copy.data().ok()?.to_vec();
    Some(gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(data), copy.stride() as usize).upcast())
}

pub fn encode(tex: &gdk::Texture, format: &str) -> (Vec<u8>, &'static str) {
    if format == "jpg" || format == "jpeg" {
        let (w, h) = (tex.width(), tex.height());
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        tex.download(&mut rgba, (w * 4) as usize);
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for px in rgba.chunks_exact(4) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        let pb = gtk::gdk_pixbuf::Pixbuf::from_bytes(&glib::Bytes::from_owned(rgb), gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, w, h, w * 3);
        if let Ok(bytes) = pb.save_to_bufferv("jpeg", &[("quality", "92")]) {
            return (bytes, "jpg");
        }
    }
    (tex.save_to_png_bytes().to_vec(), "png")
}

pub fn filename(p: &Prefs, ext: &str) -> PathBuf {
    let stamp = glib::DateTime::now_local().ok().and_then(|d| d.format(&p.name).ok()).map(|s| s.to_string()).unwrap_or_else(|| "Screenshot".into());
    let stamp: String = stamp.chars().map(|c| if c == '/' { '-' } else { c }).collect();
    let mut path = p.dir.join(format!("{stamp}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = p.dir.join(format!("{stamp} ({n}).{ext}"));
        n += 1;
    }
    path
}

pub fn save(tex: &gdk::Texture, p: &Prefs) -> Result<PathBuf, String> {
    std::fs::create_dir_all(&p.dir).map_err(|e| e.to_string())?;
    let (bytes, ext) = encode(tex, &p.format);
    let path = filename(p, ext);
    atomic_write(&path, &bytes).map_err(|e| e.to_string())?;
    remember(&path);
    Ok(path)
}

/// Lists it under recent files. The shell does it: it outlives us.
fn remember(path: &Path) {
    let words = ["recent-add".to_string(), path.to_string_lossy().into_owned()];
    std::thread::spawn(move || kit::tell::shell(&words));
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_with(path, |file| file.write_all(bytes))
}

fn atomic_write_with(path: &Path, write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(".alkyon-save-{}.part", glib::uuid_string_random()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let result = (|| {
        let permissions = match std::fs::metadata(path) {
            Ok(m) => Some(m.permissions()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        write(&mut file)?;
        if let Some(p) = permissions { file.set_permissions(p)?; }
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() { let _ = std::fs::remove_file(&tmp); }
    result
}

pub fn save_as(tex: gdk::Texture, parent: Option<&gtk::Window>, done: impl FnOnce(Result<Option<PathBuf>, String>) + 'static) {
    let p = prefs();
    let d = gtk::FileDialog::new();
    d.set_title("Save Screenshot");
    let _ = std::fs::create_dir_all(&p.dir);
    d.set_initial_folder(Some(&gio::File::for_path(&p.dir)));
    d.set_initial_name(Some(&filename(&p, if p.format == "jpg" { "jpg" } else { "png" }).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    d.save(parent, None::<&gio::Cancellable>, move |r| {
        let file = match r {
            Ok(file) => file,
            Err(e) if e.matches(gtk::DialogError::Dismissed) || e.matches(gio::IOErrorEnum::Cancelled) => return done(Ok(None)),
            Err(e) => return done(Err(e.to_string())),
        };
        let Some(path) = file.path() else { return done(Err("Choose a local folder".into())) };
        let fmt = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg")) { "jpg" } else { "png" };
        let (bytes, _) = encode(&tex, fmt);
        done(atomic_write(&path, &bytes).map(|_| {
            remember(&path);
            Some(path)
        }).map_err(|e| e.to_string()));
    });
}

fn wl_copy(data: &[u8], args: &[&str]) -> bool {
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("wl-copy").args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let written = child.stdin.take().is_some_and(|mut input| input.write_all(data).is_ok());
    child.wait().is_ok_and(|status| status.success()) && written
}

pub fn copy(tex: &gdk::Texture, app: &gtk::Application) -> bool {
    if wl_copy(&tex.save_to_png_bytes(), &["--type", "image/png"]) { return true; }
    let Some(display) = gdk::Display::default() else { return false };
    let clip = display.clipboard();
    clip.set_texture(tex);
    keep_clipboard(&clip, app);
    clip.is_local()
}

/// A failed secondary save matters even when copying succeeded. Editors stay open on failure.
/// `corner` is the screen a fresh screenshot was taken on: its preview waits there.
pub fn deliver(tex: &gdk::Texture, app: &gtk::Application, p: &Prefs, save_only: bool, corner: Option<&str>) -> bool {
    let copied = !save_only && copy(tex, app);
    let path = if save_only || p.save_on_copy {
        match save(tex, p) {
            Ok(path) => Some(path),
            Err(e) => {
                notify(if copied { "Copied, but couldn't save the screenshot" } else { "Couldn't save the screenshot" }, &e, None);
                return false;
            }
        }
    } else { None };
    let name = path.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !save_only && !copied {
        notify("Couldn't copy the screenshot", &if path.is_some() { format!("Saved as {name}") } else { "Clipboard unavailable".into() }, path.as_deref());
        return false;
    }
    if let Some(output) = corner.filter(|_| p.float)
        && let Some(file) = path.clone().or_else(|| crate::float::keep(tex))
    {
        // The preview says it was taken, so no notification as well.
        crate::float::show(app, tex, file, path.is_some(), output);
        return true;
    }
    if p.notify {
        let detail = if copied && path.is_some() { format!("Also saved as {name}") } else { name };
        notify(if copied { "Screenshot copied" } else { "Screenshot saved" }, &detail, path.as_deref());
    }
    true
}

/// Wayland clipboards live in the process that set them, so stay until something replaces it.
fn keep_clipboard(clip: &gdk::Clipboard, app: &gtk::Application) {
    let guard = std::rc::Rc::new(std::cell::RefCell::new(Some(app.hold())));
    let g = guard.clone();
    clip.connect_changed(move |c| {
        if !c.is_local() {
            g.borrow_mut().take();
        }
    });
    glib::timeout_add_local_once(std::time::Duration::from_secs(600), move || {
        guard.borrow_mut().take();
    });
}

pub fn copy_text(text: &str, app: &gtk::Application) -> bool {
    if wl_copy(text.as_bytes(), &[]) { return true; }
    let Some(d) = gdk::Display::default() else { return false };
    let clip = d.clipboard();
    clip.set_text(text);
    keep_clipboard(&clip, app);
    clip.is_local()
}

pub fn notify(summary: &str, body: &str, image: Option<&std::path::Path>) {
    let summary = summary.to_string();
    let body = body.to_string();
    let image = image.map(|p| p.to_string_lossy().into_owned());
    let hold = gio::Application::default().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _hold = hold;
        let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
        let hints = glib::VariantDict::new(None);
        hints.insert("desktop-entry", crate::APP_ID);
        if let Some(i) = &image {
            hints.insert("image-path", i.as_str());
        }
        let actions: Vec<String> = Vec::new();
        let args = ("Screenshot", 0u32, crate::APP_ID, summary.as_str(), body.as_str(), actions, hints, 4000i32).to_variant();
        if let Err(e) = conn.call_future(Some("org.freedesktop.Notifications"), "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify", Some(&args), None, gio::DBusCallFlags::NONE, 3000).await {
            eprintln!("alkyon-snap: could not send notification: {e}");
        }
    });
}

pub fn swatch(rgb: (u8, u8, u8)) -> Option<PathBuf> {
    let size = 96;
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        kit::paint::rounded(&cr, 0.0, 0.0, size as f64, size as f64, 22.0);
        cr.set_source_rgb(rgb.0 as f64 / 255.0, rgb.1 as f64 / 255.0, rgb.2 as f64 / 255.0);
        cr.fill().ok()?;
    }
    let tex = texture(&surface)?;
    let path = glib::user_runtime_dir().join(format!("alkyon-color-{:02x}{:02x}{:02x}.png", rgb.0, rgb.1, rgb.2));
    tex.save_to_png(&path).ok()?;
    Some(path)
}

pub fn ocr_available() -> bool {
    glib::find_program_in_path("tesseract").is_some()
}

pub fn ocr(tex: &gdk::Texture, app: &gtk::Application) {
    let tex = tex.clone();
    let app = app.clone();
    // The selection closes straight away; without this the program exits before reading.
    let hold = app.hold();
    glib::spawn_future_local(async move {
        // Let the editor paint “Reading text…” before encoding and starting OCR.
        glib::timeout_future(std::time::Duration::from_millis(40)).await;
        let result = gio::spawn_blocking(move || {
            let png = tex.save_to_png_bytes();
            let langs = kit::prefs::text(&kit::prefs::read(), "snap_ocr_langs", "eng+tur");
            read_text(&png, &langs)
        }).await;
        match result {
            Ok(Ok(text)) if text.is_empty() => notify("No text found", "The selection has no readable text", None),
            Ok(Ok(text)) => {
                if copy_text(&text, &app) {
                    notify("Text copied", &text.chars().take(120).collect::<String>(), None);
                } else {
                    notify("Couldn't copy text", "Clipboard unavailable", None);
                }
            }
            _ => notify("Couldn't read text", "tesseract failed or timed out; check the installed languages", None),
        }
        // The notification is sent asynchronously too.
        glib::timeout_future(std::time::Duration::from_millis(500)).await;
        drop(hold);
    });
}

fn wait_ocr(child: &mut std::process::Child, timeout: std::time::Duration) -> std::io::Result<()> {
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(_)) => return Err(std::io::Error::other("tesseract failed")),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(std::time::Duration::from_millis(20)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "tesseract timed out")));
            }
        }
    }
}

fn read_text(png: &[u8], langs: &str) -> std::io::Result<String> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = glib::user_runtime_dir().join(format!("alkyon-ocr-{}", glib::uuid_string_random()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let result = (|| {
        let input = dir.join("input.png");
        let output = dir.join("text");
        std::fs::write(&input, png)?;
        let mut child = std::process::Command::new("tesseract").arg(&input).arg(&output).args(["-l", langs])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
        wait_ocr(&mut child, std::time::Duration::from_secs(30))?;
        Ok(std::fs::read_to_string(output.with_extension("txt"))?.trim().to_string())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn timed_out_ocr_is_killed_and_reaped() {
        let mut child = std::process::Command::new("sleep").arg("10").spawn().unwrap();
        let error = wait_ocr(&mut child, std::time::Duration::from_millis(20)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn atomic_save_preserves_original_on_failure_and_permissions_on_success() {
        let dir = std::env::temp_dir().join(format!("alkyon-save-test-{}", glib::uuid_string_random()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("existing.png");
        std::fs::write(&path, b"original").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(atomic_write_with(&path, |f| {
            f.write_all(b"partial")?;
            Err(std::io::Error::other("injected write failure"))
        }).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        atomic_write(&path, b"replacement").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
