//! Publish the generated includes as one directory at login. Live sync keeps
//! the directory in place for compositor file monitors and takes the same lock.
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::fs;
use std::io;
use std::path::Path;

pub(crate) fn generate(root: &Path, login: bool, render: fn(&Path) -> Result<bool, String>) -> Result<bool, String> {
    let error = |e: io::Error| format!("Could not prepare {}: {e}", root.display());
    fs::create_dir_all(root).map_err(error)?;
    let lock = fs::OpenOptions::new().write(true).create(true).truncate(false)
        .open(root.join(".generation.lock")).map_err(error)?;
    lock.lock().map_err(error)?;
    if !crate::prefs::usable() {
        return Err("No valid Alkyon preferences. Keeping the previous session configuration.".into());
    }
    if !login {
        return render(root);
    }

    let stage = tempfile::Builder::new().prefix(".prepare-").tempdir_in(root).map_err(error)?;
    let niri = root == super::niriconf::niri();
    seed(root, stage.path(), niri).map_err(error)?;
    let changed = render(stage.path())?;
    publish(root, stage.path(), niri).map_err(error)?;
    Ok(changed)
}

// The generators replace files by rename. Hard links retain custom monitor
// layouts, workspace overrides and unchanged includes without editing the live set.
fn seed(root: &Path, stage: &Path, niri: bool) -> io::Result<()> {
    let live = root.join("alkyon");
    let next = stage.join("alkyon");
    fs::create_dir(&next)?;
    if live.try_exists()? {
        if !live.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Expected a generated alkyon directory"));
        }
        for item in fs::read_dir(live)? {
            let item = item?;
            if !item.metadata()?.is_file() {
                return Err(io::Error::other(format!("Unexpected entry in generated config: {}", item.path().display())));
            }
            fs::hard_link(item.path(), next.join(item.file_name()))?;
        }
    }
    let outputs = root.join("alkyon-outputs.kdl");
    if niri && outputs.try_exists()? {
        fs::hard_link(outputs, stage.join("alkyon-outputs.kdl"))?;
    }
    Ok(())
}

fn publish(root: &Path, stage: &Path, niri: bool) -> io::Result<()> {
    // User files are create-only. Publish the entry last so a first login
    // never sees a config referring to includes that do not exist yet.
    let (user, main) = if !niri {
        ("user.lua", "hyprland.lua")
    } else {
        ("user.kdl", "config.kdl")
    };
    match fs::hard_link(stage.join(user), root.join(user)) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && root.join(user).is_file() => {}
        other => other?,
    }
    let mut applied = Vec::new();
    for name in ["alkyon", "alkyon-outputs.kdl", main] {
        let from = stage.join(name);
        let to = root.join(name);
        let result = (|| -> io::Result<()> {
            if !from.try_exists()? { return Ok(()); }
            let exists = to.try_exists()?;
            if exists && name != "alkyon" {
                if !to.symlink_metadata()?.is_file() {
                    return Err(io::Error::other(format!("Expected a regular file at {}", to.display())));
                }
                if fs::read(&from)? == fs::read(&to)? { return Ok(()); }
            }
            let flags = if exists { RenameFlags::EXCHANGE } else { RenameFlags::NOREPLACE };
            renameat_with(CWD, &from, CWD, &to, flags)?;
            applied.push((from, to, flags));
            Ok(())
        })();
        if let Err(error) = result {
            for (from, to, flags) in applied.into_iter().rev() {
                renameat_with(CWD, to, CWD, from, flags)?;
            }
            return Err(error);
        }
    }
    Ok(())
}
