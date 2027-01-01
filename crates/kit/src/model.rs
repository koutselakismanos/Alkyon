//! What reads 3D and CAD files: a script in a sandbox of its own, for Files' Quick Look and for
//! the thumbnails Files and the dock show.
use gtk::glib;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SCRIPT: &str = include_str!("model.py");
const KINDS: [&str; 22] = ["step", "stp", "iges", "igs", "brep", "xbf", "stl", "3mf", "obj", "ply", "gltf", "glb", "fbx", "dae", "off", "3ds", "wrl", "vrml", "drc", "dxf", "kicad_pcb", "kicad_sch"];
/// These name other files next to them: their materials, pictures or points, or a project's other sheets and parts.
const LINKED: [&str; 7] = ["obj", "gltf", "fbx", "dae", "3ds", "kicad_pcb", "kicad_sch"];

pub fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn matches(path: &Path) -> bool {
    KINDS.contains(&ext(path).as_str())
}

/// Drawn on paper, so it's moved and not turned.
pub fn flat(path: &Path) -> bool {
    matches!(ext(path).as_str(), "dxf" | "kicad_sch")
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
pub fn missing(path: &Path) -> &'static str {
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
pub fn jail(path: &Path, out: Option<&Path>, graphics: bool) -> Option<Command> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_known_by_their_name() {
        assert!(matches(Path::new("/a/board.kicad_pcb")) && matches(Path::new("/a/Part.STEP")) && matches(Path::new("/a/plate.dxf")));
        assert!(!matches(Path::new("/a/step")) && !matches(Path::new("/a/notes.txt")));
    }
}
