//! 3D and CAD files, turned with the pointer. F3D (and ezdxf, for flat DXF drawings) reads them
//! in a process of its own, shut in a sandbox: what it reads can be anybody's, and large. It gets
//! a view at a time and answers with a picture of it, so none of it runs in Files.
use gtk::{gdk, gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SCRIPT: &str = include_str!("model.py");
const KINDS: [&str; 22] = ["step", "stp", "iges", "igs", "brep", "xbf", "stl", "3mf", "obj", "ply", "gltf", "glb", "fbx", "dae", "off", "3ds", "wrl", "vrml", "drc", "dxf", "kicad_pcb", "kicad_sch"];
/// These name other files next to them: their materials, pictures or points, or a project's other sheets and parts.
const LINKED: [&str; 7] = ["obj", "gltf", "fbx", "dae", "3ds", "kicad_pcb", "kicad_sch"];
/// A frame slower than this is drawn plainer, and if need be smaller, while it turns.
const SLOW: Duration = Duration::from_millis(40);
/// A full picture slower than this isn't drawn for every pixel of a dense screen again.
const HEAVY: Duration = Duration::from_millis(700);

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn matches(path: &Path) -> bool {
    KINDS.contains(&ext(path).as_str())
}

/// Drawn on paper, so it's moved and not turned.
fn flat(path: &Path) -> bool {
    matches!(ext(path).as_str(), "dxf" | "kicad_sch")
}

/// What `path` is first seen from: a board from above, as it's laid out.
fn first(path: &Path) -> View {
    if ext(path) == "kicad_pcb" { View { yaw: 20.0, pitch: 55.0, ..FIRST } } else { FIRST }
}

pub(super) fn hint(path: &Path) -> &'static str {
    if flat(path) { "Drag to move, scroll to zoom" } else { "Drag to turn, scroll to zoom" }
}

/// Whether what reads `path` is installed, looked up without starting it.
pub fn ready(path: &Path) -> bool {
    let kind = ext(path);
    let wanted: &[&str] = match kind.as_str() {
        "dxf" => &["ezdxf", "cairo", "PIL"],
        "kicad_sch" => &["gi", "cairo"],
        "kicad_pcb" => &["f3d", "numpy"],
        _ => &["f3d"],
    };
    if kind.starts_with("kicad") && !has_kicad() {
        return false;
    }
    let roots: Vec<PathBuf> = ["/usr/lib64", "/usr/lib"].iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("python3")).flat_map(|e| [e.path().join("site-packages"), e.path().join("dist-packages")]).collect();
    glib::find_program_in_path("bwrap").is_some() && wanted.iter().all(|m| roots.iter().any(|r| r.join(m).is_dir()))
}

fn has_kicad() -> bool {
    Path::new("/usr/bin/kicad-cli").is_file()
}

/// What to install for `path`, when `ready` says it isn't.
fn missing(path: &Path) -> &'static str {
    match ext(path).as_str() {
        "dxf" => "Install python3-ezdxf to see drawings here",
        "kicad_sch" | "kicad_pcb" if !has_kicad() => "Install kicad to see KiCad files here",
        "kicad_sch" => "Install python3-gobject to see schematics here",
        _ => "Install f3d-python3 to see 3D files here",
    }
}

/// The sandbox around the reader: no network, nothing to write to but `out`, and of the
/// person's files only this one, or its folder when it's made of several. `graphics` lets the
/// graphics card in, which draws many times faster.
fn jail(path: &Path, out: Option<&Path>, graphics: bool) -> Option<Command> {
    let (dir, name) = (path.parent()?, path.file_name()?);
    let inside = Path::new("/model").join(name);
    let mut cmd = Command::new("bwrap");
    cmd.args(["--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    for top in ["/lib", "/lib64", "/bin", "/sbin"] {
        if let Ok(to) = std::fs::read_link(top) {
            cmd.arg("--symlink").arg(to).arg(top);
        } else if Path::new(top).is_dir() {
            cmd.args(["--ro-bind", top, top]);
        }
    }
    if graphics {
        cmd.args(["--ro-bind-try", "/sys", "/sys", "--dev-bind-try", "/dev/dri", "/dev/dri"]);
        for d in ["/dev/nvidia0", "/dev/nvidiactl", "/dev/nvidia-modeset"] {
            cmd.args(["--dev-bind-try", d, d]);
        }
    }
    if LINKED.contains(&ext(path).as_str()) {
        cmd.arg("--ro-bind").arg(dir).arg("/model");
    } else {
        cmd.arg("--ro-bind").arg(path).arg(&inside);
    }
    if let Some(out) = out {
        cmd.arg("--bind").arg(out).arg("/out");
    }
    cmd.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "HOME", "/tmp", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8", "--"]);
    cmd.args(["/usr/bin/python3", "-I", "-c", SCRIPT]).arg(inside);
    cmd.stderr(Stdio::null());
    Some(cmd)
}

/// Writes a picture of `path`, `n` pixels wide, to `out`. Not on the GTK thread.
pub fn picture(path: &Path, n: i32, out: &Path) -> bool {
    let work = glib::user_cache_dir().join("alkyon/files/work").join(format!("{}-{}", std::process::id(), glib::random_int()));
    if std::fs::create_dir_all(&work).is_err() {
        return false;
    }
    let drawn = jail(path, Some(&work), false).is_some_and(|mut cmd| {
        cmd.args(["/out/thumb.png", &n.to_string()]).stdin(Stdio::null()).stdout(Stdio::null());
        let Ok(mut child) = cmd.spawn() else { return false };
        let (start, most) = (Instant::now(), if ext(path).starts_with("kicad") { 60 } else { 20 });
        loop {
            match child.try_wait() {
                Ok(Some(s)) => break s.success(),
                Ok(None) if start.elapsed() < Duration::from_secs(most) => std::thread::sleep(Duration::from_millis(40)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        }
    });
    let done = drawn && gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(work.join("thumb.png"), n, n, true).is_ok_and(|p| p.savev(out, "png", &[("tEXt::Software", "Alkyon Files")]).is_ok());
    let _ = std::fs::remove_dir_all(&work);
    done
}

/// From where the model is seen: turned `yaw` and `pitch` degrees, and how far its middle moved,
/// in heights of the picture at zoom 1.
#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    yaw: f64,
    pitch: f64,
    zoom: f64,
    x: f64,
    y: f64,
}

const FIRST: View = View { yaw: 40.0, pitch: 25.0, zoom: 1.0, x: 0.0, y: 0.0 };

impl View {
    fn turned(self, dx: f64, dy: f64) -> Self {
        View { yaw: (self.yaw - dx * 0.45) % 360.0, pitch: (self.pitch + dy * 0.45).clamp(-89.0, 89.0), ..self }
    }

    /// Moved by `dx` and `dy` heights of the picture: what's under the pointer goes with it.
    fn moved(self, dx: f64, dy: f64) -> Self {
        View { x: self.x - dx / self.zoom, y: self.y + dy / self.zoom, ..self }
    }

    /// Zoomed `by`, keeping what's `cx` and `cy` heights from the middle where it is.
    fn zoomed(self, by: f64, cx: f64, cy: f64) -> Self {
        let zoom = (self.zoom * by).clamp(0.3, 40.0);
        let k = 1.0 / self.zoom - 1.0 / zoom;
        View { zoom, x: self.x + cx * k, y: self.y - cy * k, ..self }
    }
}

/// Why nothing shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Failed {
    Missing,
    Unreadable,
}

struct Reader {
    to: ChildStdin,
    from: ChildStdout,
}

/// The reader's process, and whether nothing wants it any more, which can be before it started.
#[derive(Default)]
struct Process {
    child: Option<Child>,
    unwanted: bool,
}

type Running = Arc<Mutex<Process>>;

fn start(path: &Path, running: &Running, graphics: bool) -> Option<Reader> {
    let mut cmd = jail(path, None, graphics)?;
    let mut process = running.lock().ok()?;
    if process.unwanted {
        return None;
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    let (to, from) = (child.stdin.take()?, child.stdout.take()?);
    process.child = Some(child);
    Some(Reader { to, from })
}

/// Ends the reader, and tells how it went when it ended by itself.
fn end(running: &Running) -> Option<i32> {
    let mut child = running.lock().ok()?.child.take()?;
    // It closed its output just before it goes: a moment to say why.
    for _ in 0..20 {
        if let Ok(Some(s)) = child.try_wait() {
            return s.code();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

impl Reader {
    fn draw(&mut self, v: View, size: (i32, i32), fine: bool) -> Option<gdk::Texture> {
        writeln!(self.to, "{} {} {} {} {} {} {} {}", size.0, size.1, v.yaw, v.pitch, v.zoom, v.x, v.y, fine as u8).ok()?;
        let mut head = [0u8; 9];
        self.from.read_exact(&mut head).ok()?;
        let n = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        // What comes out of the sandbox is trusted no further than its size.
        if head[0] != b'F' || (n(1), n(5)) != (size.0 as u32, size.1 as u32) {
            return None;
        }
        let mut data = vec![0; size.0 as usize * size.1 as usize * 4];
        self.from.read_exact(&mut data).ok()?;
        Some(gdk::MemoryTexture::new(size.0, size.1, gdk::MemoryFormat::R8g8b8a8Premultiplied, &glib::Bytes::from_owned(data), size.0 as usize * 4).upcast())
    }
}

/// What the reader says when it's asked for the rest of a file that it shows part of.
#[derive(Clone, Copy, PartialEq)]
enum More {
    Done,
    Wait,
    Ready,
}

impl Reader {
    fn more(&mut self) -> More {
        let mut said = [0u8];
        if self.to.write_all(b"more\n").and_then(|()| self.from.read_exact(&mut said)).is_err() {
            return More::Done;
        }
        match said[0] {
            b'W' => More::Wait,
            b'R' => More::Ready,
            _ => More::Done,
        }
    }
}

struct Model {
    path: PathBuf,
    size: (i32, i32),
    // The picture's controllers hold this, so it doesn't hold the picture.
    picture: glib::WeakRef<gtk::Picture>,
    note: glib::WeakRef<gtk::Label>,
    tools: glib::WeakRef<gtk::Box>,
    wanted: Cell<View>,
    reader: RefCell<Option<Reader>>,
    running: Running,
    /// It's drawing, and looks at what's wanted again once it has.
    busy: Cell<bool>,
    gone: Cell<bool>,
    /// All of the file is in the picture.
    whole: Cell<bool>,
    /// How long the last full picture took, and the last plain one.
    took: Cell<(Duration, Duration)>,
}

impl Model {
    fn want(self: &Rc<Self>, v: View) {
        let Some(picture) = self.picture.upgrade() else { return };
        if self.gone.get() || (v == self.wanted.replace(v) && picture.paintable().is_some()) || self.busy.replace(true) {
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            let went = me.follow().await;
            me.busy.set(false);
            if let Err(why) = went && !me.gone.get() {
                me.gone.set(true);
                let (Some(picture), Some(note), Some(tools)) = (me.picture.upgrade(), me.note.upgrade(), me.tools.upgrade()) else { return };
                picture.set_paintable(gdk::Paintable::NONE);
                picture.set_cursor(None);
                tools.set_visible(false);
                note.set_visible(true);
                note.set_text(match why {
                    Failed::Unreadable => "Can't read this file",
                    Failed::Missing => missing(&me.path),
                });
            }
        });
    }

    /// Draws what's wanted until it shows, in full once it's held still.
    async fn follow(&self) -> Result<(), Failed> {
        let mut drawn: Option<(View, bool)> = None;
        loop {
            let v = self.wanted.get();
            let Some(picture) = self.picture.upgrade().filter(|_| !self.gone.get()) else { return Ok(()) };
            let (full, plain) = self.took.get();
            let fine = full < SLOW || drawn == Some((v, false));
            if drawn == Some((v, true)) {
                if self.whole.get() {
                    return Ok(());
                }
                match self.more().await {
                    More::Done => self.whole.set(true),
                    More::Ready => drawn = None,
                    More::Wait => {
                        // In short steps: turning it meanwhile isn't held up.
                        for _ in 0..12 {
                            glib::timeout_future(Duration::from_millis(25)).await;
                            if self.wanted.get() != v || self.gone.get() {
                                break;
                            }
                        }
                    }
                }
                continue;
            }
            if fine && full >= SLOW {
                glib::timeout_future(Duration::from_millis(140)).await;
                if self.wanted.get() != v {
                    drawn = None;
                    continue;
                }
            }
            let scale = if full < HEAVY { picture.scale_factor() } else { 1 };
            let (w, h) = self.size;
            let size = if fine { (w * scale, h * scale) } else if plain >= SLOW { (w / 2, h / 2) } else { (w, h) };
            let texture = self.draw(v, size, fine).await?;
            if self.gone.get() {
                return Ok(());
            }
            if let Some(note) = self.note.upgrade() {
                note.set_visible(false);
            }
            picture.set_paintable(Some(&texture));
            drawn = Some((v, fine));
        }
    }

    async fn more(&self) -> More {
        let Some(mut reader) = self.reader.borrow_mut().take() else { return More::Done };
        let Ok((reader, more)) = gio::spawn_blocking(move || {
            let more = reader.more();
            (reader, more)
        })
        .await
        else {
            return More::Done;
        };
        if !self.gone.get() {
            *self.reader.borrow_mut() = Some(reader);
        }
        more
    }

    async fn draw(&self, v: View, size: (i32, i32), fine: bool) -> Result<gdk::Texture, Failed> {
        let (path, running, reader) = (self.path.clone(), self.running.clone(), self.reader.borrow_mut().take());
        let (drawn, why, took) = gio::spawn_blocking(move || {
            if let Some(mut r) = reader {
                let t = Instant::now();
                let drawn = r.draw(v, size, fine);
                return (drawn.map(|d| (r, d)), None, t.elapsed());
            }
            let mut why = None;
            // Again without the graphics card, when its driver doesn't get along with the sandbox.
            for graphics in [true, false] {
                let Some(mut r) = start(&path, &running, graphics) else { break };
                if let Some(d) = r.draw(v, size, fine) {
                    // The first one waited for the file, so it's timed again.
                    let t = Instant::now();
                    let d = r.draw(v, size, fine).unwrap_or(d);
                    return (Some((r, d)), None, t.elapsed());
                }
                why = end(&running);
                if matches!(why, Some(3 | 4)) {
                    break;
                }
            }
            (None, why, Duration::ZERO)
        })
        .await
        .map_err(|_| Failed::Unreadable)?;
        let Some((reader, texture)) = drawn else {
            return Err(if why == Some(3) { Failed::Missing } else { Failed::Unreadable });
        };
        if !self.gone.get() {
            *self.reader.borrow_mut() = Some(reader);
        }
        let (full, plain) = self.took.get();
        self.took.set(if fine { (took, plain) } else { (full, if plain >= SLOW { plain } else { took }) });
        Ok(texture)
    }
}

/// Shows `path` in `stage`, as large as `size`, with a way back to the first view in `tools`.
pub(super) fn show(stage: &gtk::Box, tools: &gtk::Box, path: PathBuf, size: (i32, i32)) {
    let held = gtk::Overlay::new();
    held.add_css_class("look-model");
    held.set_overflow(gtk::Overflow::Hidden);
    held.set_size_request(size.0, size.1);
    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Fill);
    picture.set_can_shrink(true);
    held.set_halign(gtk::Align::Center);
    held.set_valign(gtk::Align::Center);
    // Over an empty child, so the pictures, drawn for the screen's scale, don't widen the card.
    held.set_child(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
    held.add_overlay(&picture);
    let note = kit::ui::text("Opening…", "sub");
    note.set_halign(gtk::Align::Center);
    note.set_valign(gtk::Align::Center);
    note.set_can_target(false);
    held.add_overlay(&note);
    stage.append(&held);
    let (flat, home) = (flat(&path), first(&path));
    let m = Rc::new(Model { path, size, picture: picture.downgrade(), note: note.downgrade(), tools: tools.downgrade(), wanted: Cell::new(home), reader: RefCell::default(), running: Arc::default(), busy: Cell::new(false), gone: Cell::new(false), whole: Cell::new(false), took: Cell::new((SLOW, Duration::ZERO)) });
    picture.set_cursor_from_name(Some("grab"));

    fn cursor(g: &gtk::GestureDrag, name: &str) {
        if let Some(w) = g.widget().filter(|w| w.cursor().is_some()) {
            w.set_cursor_from_name(Some(name));
        }
    }
    let drag = gtk::GestureDrag::new();
    drag.set_button(0);
    let from = Rc::new(Cell::new(FIRST));
    drag.connect_drag_begin({
        let (m, from) = (m.clone(), from.clone());
        move |g, _, _| {
            from.set(m.wanted.get());
            cursor(g, "grabbing");
        }
    });
    drag.connect_drag_update({
        let m = m.clone();
        move |g, dx, dy| {
            let h = m.size.1 as f64;
            let slide = flat || g.current_button() != gdk::BUTTON_PRIMARY || g.current_event_state().contains(gdk::ModifierType::SHIFT_MASK);
            m.want(if slide { from.get().moved(dx / h, dy / h) } else { from.get().turned(dx, dy) });
        }
    });
    drag.connect_drag_end(|g, _, _| cursor(g, "grab"));
    picture.add_controller(drag);

    let pointer = Rc::new(Cell::new((0.0, 0.0)));
    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion({
        let pointer = pointer.clone();
        move |_, x, y| pointer.set((x, y))
    });
    picture.add_controller(motion);
    let zoom = {
        let m = m.clone();
        move |v: View, by: f64| {
            let ((x, y), (w, h)) = (pointer.get(), (m.size.0 as f64, m.size.1 as f64));
            m.want(v.zoomed(by, (x - w / 2.0) / h, (y - h / 2.0) / h));
        }
    };
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll({
        let (m, zoom) = (m.clone(), zoom.clone());
        move |c, _, dy| {
            let step = if c.unit() == gdk::ScrollUnit::Wheel { 0.15 } else { 0.01 };
            zoom(m.wanted.get(), (-dy * step).exp());
            glib::Propagation::Stop
        }
    });
    picture.add_controller(scroll);
    let pinch = gtk::GestureZoom::new();
    let pinched = Rc::new(Cell::new(FIRST));
    pinch.connect_begin({
        let (m, pinched) = (m.clone(), pinched.clone());
        move |_, _| pinched.set(m.wanted.get())
    });
    pinch.connect_scale_changed(move |_, by| zoom(pinched.get(), by));
    picture.add_controller(pinch);

    let back = kit::app::control("restart_alt", "");
    back.set_focusable(false);
    back.set_tooltip_text(Some("Back to the first view"));
    back.connect_clicked({
        let m = m.clone();
        move |_| m.want(home)
    });
    tools.append(&back);
    tools.set_visible(true);

    picture.connect_unrealize({
        let m = m.clone();
        move |_| {
            m.gone.set(true);
            m.reader.borrow_mut().take();
            let running = m.running.clone();
            // Also while it's still opening a large file: nothing waits for that any more.
            gio::spawn_blocking(move || {
                let Ok(mut process) = running.lock() else { return };
                process.unwanted = true;
                if let Some(mut child) = process.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            });
        }
    });
    m.want(home);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_known_by_their_name() {
        assert!(matches(Path::new("/a/board.kicad_pcb")) && matches(Path::new("/a/Part.STEP")) && matches(Path::new("/a/plate.dxf")));
        assert!(!matches(Path::new("/a/step")) && !matches(Path::new("/a/notes.txt")));
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer() {
        let v = FIRST.moved(0.1, -0.2);
        let z = v.zoomed(3.0, 0.3, 0.1);
        let at = |v: View| (v.x + 0.3 / v.zoom, v.y - 0.1 / v.zoom);
        let (a, b) = (at(v), at(z));
        assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{a:?} {b:?}");
        assert_eq!(FIRST.zoomed(1e9, 0.0, 0.0).zoom, 40.0);
        assert_eq!(FIRST.turned(0.0, 1e4).pitch, 89.0);
    }

    #[test]
    fn a_model_is_drawn_in_the_sandbox_and_a_broken_one_is_told_apart() {
        let dir = std::env::temp_dir().join(format!("alkyon-model-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("a b.stl"), dir.join("bad.step"));
        std::fs::write(&good, "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 9 0 0\nvertex 0 9 0\nendloop\nendfacet\nendsolid a\n").unwrap();
        std::fs::write(&bad, "nothing").unwrap();
        if ready(&good) {
            let running = Running::default();
            let mut r = start(&good, &running, false).unwrap();
            let t = r.draw(FIRST, (64, 48), true).expect("a picture");
            assert_eq!((t.width(), t.height()), (64, 48));
            drop(r);
            end(&running);
            let mut r = start(&bad, &running, false).unwrap();
            assert!(r.draw(FIRST, (64, 48), true).is_none());
            assert_eq!(end(&running), Some(4));
            running.lock().unwrap().unwanted = true;
            assert!(start(&good, &running, false).is_none(), "closed before it started");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
