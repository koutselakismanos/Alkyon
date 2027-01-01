use super::*;
use std::path::Path;
use std::process::Command;

// GLib caches XDG paths. Each case runs in its own process, with the environment set
// before any GLib calls; other tests can run in parallel without environment mutation.
fn isolated(name: &str, session: Option<&str>, check: impl FnOnce(&Path)) {
    let kind = if session == Some("hyprland") { Kind::Hyprland } else { Kind::Niri };
    isolated_on(name, kind, session, check)
}

fn isolated_on(name: &str, kind: Kind, session: Option<&str>, check: impl FnOnce(&Path)) {
    if std::env::var("ALKYON_SESSION_TEST").as_deref() == Ok(name) {
        check(&gtk::glib::user_config_dir());
        return;
    }
    let root = std::env::temp_dir().join(format!("alkyon-session-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", &format!("setup::tests::{name}"), "--nocapture"])
        .env("ALKYON_SESSION_TEST", name)
        .env("XDG_CONFIG_HOME", &root)
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("XDG_RUNTIME_DIR", &root)
        .env("PATH", format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap_or_default()))
        .env("GSETTINGS_BACKEND", "memory")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("NIRI_SOCKET", root.join("unused-socket"))
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .env_remove("ALKYON_SESSION")
        .env_remove("DESKTOP_SESSION")
        .env_remove("XDG_SESSION_DESKTOP")
        .env_remove("NIRI_CONFIG")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    if kind == Kind::Hyprland {
        cmd.env_remove("NIRI_SOCKET").env("HYPRLAND_INSTANCE_SIGNATURE", "unused-socket");
    }
    if let Some(session) = session {
        cmd.env("ALKYON_SESSION", session);
    }
    let out = cmd.output().unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn prepare_creates_session_files_and_preserves_user_changes() {
    isolated(
        "prepare_creates_session_files_and_preserves_user_changes",
        None,
        |root| {
            for (wm, main, user, ext) in [
                ("hyprland", "hyprland.lua", "user.lua", "lua"),
                ("niri", "config.kdl", "user.kdl", "kdl"),
            ] {
                prepare(wm).unwrap();
                let dir = root.join("alkyon").join(wm);
                assert!(dir.join(main).is_file());
                let startup = std::fs::read_to_string(dir.join("alkyon").join(format!("alkyon-autostart.{ext}"))).unwrap();
                assert!(startup.contains("alkyonctl") && startup.contains("supervise"));
                assert!(dir.join("alkyon").join(format!("init.{ext}")).is_file());
                assert!(
                    dir.join("alkyon")
                        .join(format!("alkyon-keybinds.{ext}"))
                        .is_file()
                );
                assert!(
                    std::fs::read_to_string(dir.join(user))
                        .unwrap()
                        .contains("load last")
                );
                std::fs::write(dir.join(user), "personal additions\n").unwrap();
                std::fs::write(dir.join(main), "old entry").unwrap();
                prepare(wm).unwrap();
                assert_eq!(
                    std::fs::read_to_string(dir.join(user)).unwrap(),
                    "personal additions\n"
                );
                assert_ne!(
                    std::fs::read_to_string(dir.join(main)).unwrap(),
                    "old entry"
                );
            }
            assert!(!root.join("hypr").exists());
            assert!(!root.join("niri").exists());
        },
    );
}

#[test]
fn apply_outside_alkyon_session_writes_nothing() {
    isolated("apply_outside_alkyon_session_writes_nothing", None, |root| {
        assert!(!installed());
        assert!(!hyprconf::installed());
        assert!(!niriconf::installed());
        apply().unwrap();
        hyprconf::apply().unwrap();
        assert!(!sync_all().unwrap());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    });
}

#[test]
fn sync_only_writes_the_active_alkyon_session() {
    isolated(
        "sync_only_writes_the_active_alkyon_session",
        Some("niri"),
        |root| {
            assert!(installed());
            assert!(!hyprconf::installed());
            assert!(niriconf::installed());
            apply().unwrap();
            assert!(root.join("alkyon/niri/config.kdl").is_file());
            assert!(!root.join("alkyon/hyprland").exists());
            let user = root.join("alkyon/niri/user.kdl");
            std::fs::write(&user, "// my settings").unwrap();
            assert!(!sync_all().unwrap());
            assert_eq!(std::fs::read_to_string(user).unwrap(), "// my settings");
        },
    );
}

#[test]
fn both_sessions_use_the_backup_before_shell_startup() {
    isolated("both_sessions_use_the_backup_before_shell_startup", None, |root| {
        crate::prefs::set("theme_qt", true.into()).unwrap();
        crate::prefs::load().unwrap();
        let broken = "theme_qt = false\nfont = 42";
        std::fs::write(crate::prefs::path(), broken).unwrap();
        for (wm, ext) in [("hyprland", "lua"), ("niri", "kdl")] {
            prepare(wm).unwrap();
            let base = root.join(format!("alkyon/{wm}/alkyon/alkyon-base.{ext}"));
            assert!(std::fs::read_to_string(base).unwrap().contains("qt6ct"), "{wm}");
            assert_eq!(std::fs::read_to_string(crate::prefs::path()).unwrap(), broken);
        }
    });
}

#[test]
fn nvidia_variables_require_opt_in_and_can_be_removed() {
    isolated(
        "nvidia_variables_require_opt_in_and_can_be_removed",
        None,
        |root| {
            assert!(!crate::prefs::path().exists());
            // Missing preferences default off; regenerate the same files when toggled.
            for enabled in [None, Some(true), Some(false)] {
                if let Some(enabled) = enabled {
                    crate::prefs::set("nvidia_env", toml::Value::Boolean(enabled)).unwrap();
                }
                for (wm, ext) in [("hyprland", "lua"), ("niri", "kdl")] {
                    // Preparing again, as a later install does, preserves the opt-in.
                    for _ in 0..2 {
                        prepare(wm).unwrap();
                        let path = root.join(format!("alkyon/{wm}/alkyon/alkyon-base.{ext}"));
                        let base = std::fs::read_to_string(path).unwrap();
                        for (key, value) in [
                            ("LIBVA_DRIVER_NAME", "nvidia"),
                            ("__GLX_VENDOR_LIBRARY_NAME", "nvidia"),
                            ("NVD_BACKEND", "direct"),
                        ] {
                            let line = if wm == "hyprland" {
                                format!("hl.env(\"{key}\", \"{value}\")")
                            } else {
                                format!("    {key} \"{value}\"")
                            };
                            assert_eq!(
                                base.lines().filter(|l| *l == line).count(),
                                usize::from(enabled.unwrap_or(false)),
                                "{wm}: {key}, preference {enabled:?}"
                            );
                            assert_eq!(base.contains(key), enabled.unwrap_or(false));
                        }
                    }
                }
            }
        },
    );
}

#[test]
fn prepare_reports_write_failures() {
    isolated("prepare_reports_write_failures", None, |root| {
        std::fs::write(root.join("alkyon"), "not a directory").unwrap();
        assert!(prepare("hyprland").is_err());
        assert!(prepare("niri").is_err());
        assert!(prepare("unsupported").is_err());
    });
}

#[test]
fn cursor_configs_validate_with_selected_and_default_theme() {
    isolated("cursor_configs_validate_with_selected_and_default_theme", None, |root| {
        for theme in ["Breeze", ""] {
            crate::prefs::set("cursor_theme", toml::Value::String(theme.into())).unwrap();
            crate::prefs::set("cursor_size", toml::Value::Integer(32)).unwrap();
            for wm in ["hyprland", "niri"] {
                prepare(wm).unwrap();
                let mut cmd = if wm == "niri" {
                    let mut cmd = Command::new("niri");
                    cmd.args(["validate", "-c"]).arg(root.join("alkyon/niri/config.kdl"));
                    cmd
                } else {
                    let mut cmd = Command::new("Hyprland");
                    cmd.args(["--verify-config", "-c"]).arg(root.join("alkyon/hyprland/hyprland.lua"));
                    cmd
                };
                cmd.env("XDG_RUNTIME_DIR", root).env_remove("NIRI_SOCKET");
                let out = match cmd.output() {
                    Ok(out) => out,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => { eprintln!("{wm} validator unavailable; skipped"); continue; }
                    Err(e) => panic!("{wm}: {e}"),
                };
                assert!(out.status.success(), "{wm}, cursor {theme:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            }
        }
    });
}

#[test]
fn niri_says_super_alone_does_nothing_and_whether_other_keys_still_work() {
    let keys = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(can_bind_on(false, "SUPER"));
    assert!(!can_bind_on(true, "SUPER"));
    assert!(can_bind_on(true, "SUPER + K"));
    assert_eq!(unbindable_on(false, &keys(&["SUPER"])), None);
    assert_eq!(unbindable_on(true, &keys(&["SUPER + K"])), None);
    assert_eq!(unbindable_on(true, &keys(&["SUPER"])), Some("niri can't use Super alone yet; give it other keys"));
    assert_eq!(unbindable_on(true, &keys(&["SUPER", "SUPER + K"])), Some("niri can't use Super alone yet; its other keys still work"));
    assert_eq!(unbindable_on(true, &[]), None);
}

#[test]
fn failed_preparation_keeps_the_previous_generation() {
    isolated("failed_preparation_keeps_the_previous_generation", None, |root| {
        use std::fs;
        for (wm, main, ext) in [("hyprland", "hyprland.lua", "lua"), ("niri", "config.kdl", "kdl")] {
            let dir = root.join("alkyon").join(wm);
            fs::create_dir_all(&dir).unwrap();
            let includes = dir.join("alkyon");
            fs::write(&includes, "not a directory").unwrap();
            assert!(prepare(wm).is_err());
            assert!(!dir.join(main).exists());
            fs::remove_file(&includes).unwrap();
            prepare(wm).unwrap();
            let base = includes.join(format!("alkyon-base.{ext}"));
            fs::write(&base, "previous generation").unwrap();
            // Fail on the last rename, after exchanging the includes.
            fs::remove_file(dir.join(main)).unwrap();
            fs::create_dir(dir.join(main)).unwrap();
            assert!(prepare(wm).is_err());
            assert_eq!(fs::read_to_string(&base).unwrap(), "previous generation");
            fs::remove_dir(dir.join(main)).unwrap();
            prepare(wm).unwrap();
            assert_ne!(fs::read_to_string(base).unwrap(), "previous generation");
            assert!(!fs::read_dir(dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".prepare-")));
        }
    });
}

#[test]
fn invalid_preferences_without_backup_keep_the_session_and_displays() {
    isolated("invalid_preferences_without_backup_keep_the_session_and_displays", Some("hyprland"), |root| {
        use std::fs;
        crate::prefs::set("theme_qt", true.into()).unwrap();
        let monitors = root.join("alkyon/hyprland/alkyon/alkyon-monitors.lua");
        let outputs = root.join("alkyon/niri/alkyon-outputs.kdl");
        prepare("hyprland").unwrap();
        prepare("niri").unwrap();
        fs::write(&monitors, "-- my monitors\n").unwrap();
        fs::write(&outputs, "// my outputs\n").unwrap();
        prepare("hyprland").unwrap();
        prepare("niri").unwrap();
        assert_eq!(fs::read_to_string(monitors).unwrap(), "-- my monitors\n");
        assert_eq!(fs::read_to_string(outputs).unwrap(), "// my outputs\n");
        fs::write(crate::prefs::path(), "font = 42").unwrap();
        fs::write(crate::prefs::path().with_extension("toml.last-good"), "[").unwrap();
        assert!(sync_all().is_err());
        for (wm, ext) in [("hyprland", "lua"), ("niri", "kdl")] {
            assert!(prepare(wm).is_err());
            let base = root.join(format!("alkyon/{wm}/alkyon/alkyon-base.{ext}"));
            assert!(fs::read_to_string(base).unwrap().contains("qt6ct"));
        }
    });
}

fn fake_command(root: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn foreign_hyprland_saves_only_for_the_next_alkyon_login() {
    isolated_on("foreign_hyprland_saves_only_for_the_next_alkyon_login", Kind::Hyprland, None, check_deferred_settings);
}

#[test]
fn foreign_niri_saves_only_for_the_next_alkyon_login() {
    isolated_on("foreign_niri_saves_only_for_the_next_alkyon_login", Kind::Niri, None, check_deferred_settings);
}

fn check_deferred_settings(root: &Path) {
    for command in ["hyprctl", "niri", "xrandr"] {
        fake_command(root, command, r#"touch "$XDG_RUNTIME_DIR/called"; exit 1"#);
    }
    crate::prefs::set("hypr_gaps_in", 9.into()).unwrap();
    crate::keybinds::set_custom(&[("SUPER + F10".into(), "echo test".into(), "My command".into())]).unwrap();
    apply().unwrap();
    assert!(!sync_all().unwrap());
    assert!(!root.join("called").exists());
    assert!(!root.join("alkyon/hyprland").exists() && !root.join("alkyon/niri").exists());
    let (wm, file, gaps, ext) = match super::kind().unwrap() {
        Kind::Hyprland => ("hyprland", "alkyon-decorations.lua", "gaps_in = 9", "lua"),
        Kind::Niri => ("niri", "alkyon-compositor.kdl", "gaps 18", "kdl"),
    };
    prepare(wm).unwrap();
    let dir = root.join("alkyon").join(wm).join("alkyon");
    assert!(std::fs::read_to_string(dir.join(file)).unwrap().contains(gaps));
    assert!(std::fs::read_to_string(dir.join(format!("alkyon-keybinds.{ext}"))).unwrap().contains("echo test"));
}
