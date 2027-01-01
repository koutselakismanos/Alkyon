use crate::{desktop, flatpak, fw, pk, prefs, system, ui};
use gtk::{gio, glib, prelude::*};
use kit::update::{self, Stage};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Copy)]
enum Update {
    System(pk::Progress),
    Flatpak,
    /// Alkyon itself: updating, or going back to the version of that time.
    Alkyon(Option<i64>),
}

thread_local! {
    static ACTIVE: std::cell::Cell<Option<Update>> = const { std::cell::Cell::new(None) };
    static ALKYON: RefCell<Alkyon> = RefCell::default();
}

/// How far an Alkyon update is, kept here so it survives the window.
#[derive(Default)]
struct Alkyon {
    stage: Stage,
    built: f64,
    cancel: Option<update::Canceller>,
    /// What to call the update that finished, until the shell is restarted.
    done: Option<String>,
    /// The running row's title, bar and Cancel, changed in place.
    view: Option<(glib::WeakRef<gtk::Label>, glib::WeakRef<gtk::ProgressBar>, glib::WeakRef<gtk::Button>)>,
}

fn stage_title(stage: Stage) -> &'static str {
    match stage {
        Stage::Check => "Looking for the newest version…",
        Stage::Tools => "Getting what it needs…",
        Stage::Source => "Downloading…",
        Stage::Build => "Building Alkyon…",
        Stage::Install | Stage::Done => "Installing…",
    }
}

fn finished_title(back: Option<i64>) -> String {
    back.map_or_else(|| "Alkyon is updated".into(), |time| format!("You're back on {}", update::when(time)))
}

/// A new window gets a new activity bar, even when the transaction is still running.
pub fn show_progress() {
    match ACTIVE.get() {
        Some(Update::System(progress)) => ui::progress("Updating")(progress),
        Some(Update::Flatpak) => ui::busy("Updating Flatpak apps", None),
        // Its row has a bar of its own.
        Some(Update::Alkyon(_)) | None => {}
    }
}

fn start(update: Update, task: impl Future<Output = Result<(), String>> + 'static) {
    if !ui::begin() { return; }
    ACTIVE.set(Some(update));
    show_progress();
    crate::reload("updates");
    // Take the hold before yielding to GTK. Closing the last window can happen
    // before the first poll, and the notification also needs the main loop.
    let hold = gio::Application::default().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _hold = hold;
        let result = task.await;
        ACTIVE.set(None);
        ui::end();
        let (success, failure) = match update {
            Update::System(_) => ("Updates installed".to_string(), "System update failed"),
            Update::Flatpak => ("Flatpak apps updated".to_string(), "Flatpak update failed"),
            Update::Alkyon(back) => (finished_title(back), "Alkyon update failed"),
        };
        if crate::main_window().is_some() {
            match result {
                Ok(()) => ui::done(&success),
                // Cancelled, or there turned out to be nothing to do.
                Err(e) if e.is_empty() => ui::quiet(),
                Err(e) => ui::fail(&e),
            }
            crate::reload("updates");
        } else {
            let summary = match result {
                Ok(()) => success.as_str(),
                Err(e) if e.is_empty() => return,
                Err(e) => {
                    eprintln!("alkyon-settings: {failure}: {e}");
                    failure
                }
            };
            notify(summary).await;
        }
    });
}

async fn notify(summary: &str) {
    let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
    let hints = glib::VariantDict::new(None);
    hints.insert("desktop-entry", crate::APP_ID);
    let args = ("Alkyon Settings", 0u32, crate::APP_ID, summary, "", Vec::<String>::new(), hints, -1i32).to_variant();
    let interface = "org.freedesktop.Notifications";
    if let Err(e) = conn.call_future(Some(interface), "/org/freedesktop/Notifications", interface, "Notify",
        Some(&args), None, gio::DBusCallFlags::NONE, 3000).await {
        eprintln!("alkyon-settings: could not send update notification: {e}");
    }
}

fn rolling() -> bool {
    let id = system::os_id();
    id.contains("tumbleweed") || id.contains("slowroll") || id.contains("microos")
}

pub fn build() -> gtk::Widget {
    let (scroll, body) = ui::page("Updates", "Nothing is installed without your confirmation. Packages must be signed by a trusted repository.");
    if let Some(engine) = update::engine() {
        body.append(&ui::heading("Alkyon"));
        let card = ui::card();
        body.append(&card);
        card.set_sensitive(matches!(ACTIVE.get(), None | Some(Update::Alkyon(_))));
        load_alkyon(&card, &engine);
    }
    body.append(&ui::heading("System packages"));
    let sys = Rc::new(ui::card());
    body.append(&*sys);
    body.append(&ui::heading("Flatpak apps"));
    let apps = Rc::new(ui::card());
    body.append(&*apps);
    body.append(&ui::heading("Firmware"));
    let firm = Rc::new(ui::card());
    body.append(&*firm);
    sys.set_sensitive(ACTIVE.get().is_none());
    apps.set_sensitive(ACTIVE.get().is_none());
    if matches!(ACTIVE.get(), Some(Update::System(_))) {
        sys.append(&ui::row(Some("system_update_alt"), "Updating system packages…", "").0);
    } else {
        load_system(sys, false);
    }
    if matches!(ACTIVE.get(), Some(Update::Flatpak)) {
        apps.append(&ui::row(Some("package_2"), "Updating Flatpak apps…", "").0);
    } else {
        load_flatpak(apps);
    }
    load_firmware(firm.clone());
    scroll.upcast()
}

/// The rows about Alkyon itself: where it stands, the version to go back to, the daily look.
fn load_alkyon(card: &gtk::Box, engine: &Path) {
    let (status, previous) = (ui::group(), ui::group());
    card.append(&status);
    card.append(&previous);
    previous.set_visible(false);
    let running = matches!(ACTIVE.get(), Some(Update::Alkyon(_)));
    previous.set_sensitive(!running);
    if running {
        status.append(&running_row());
    } else if let Some(title) = ALKYON.with_borrow(|a| a.done.clone()) {
        status.append(&restart_row(&title));
    } else {
        check_alkyon(status, engine.to_path_buf());
    }
    load_previous(previous, engine.to_path_buf());
    let (key, on) = update::daily(&prefs::read());
    desktop::toggle(card, "notifications", "Look for updates every day", "Tells you in a notification. Nothing is installed until you press Update", key, on);
}

fn check_alkyon(holder: gtk::Box, engine: std::path::PathBuf) {
    ui::clear(&holder);
    holder.append(&ui::row(Some("system_update_alt"), "Checking for updates…", "").0);
    glib::spawn_future_local(async move {
        let answer = update::ask(&engine, &["update", "--check"]).await
            .and_then(|text| update::check(&text).ok_or_else(|| "The check gave no answer. Try again.".to_string()));
        ui::clear(&holder);
        let again = {
            let (holder, engine) = (holder.downgrade(), engine.clone());
            let check = ui::button("Check", "");
            check.connect_clicked(move |_| {
                if let Some(holder) = holder.upgrade() { check_alkyon(holder, engine.clone()); }
            });
            check
        };
        let check = match answer {
            Ok(check) => check,
            Err(e) => {
                let (row, end) = ui::row(Some("error"), "Could not check for updates", &e);
                end.append(&again);
                holder.append(&row);
                return;
            }
        };
        let have = check.have.as_ref().map(|(_, time)| update::when(*time));
        match check.state {
            update::State::Current => {
                let (row, end) = ui::row(Some("check_circle"), "Alkyon is up to date", have.as_deref().unwrap_or(""));
                end.append(&again);
                holder.append(&row);
            }
            update::State::SignIn => {
                let (row, end) = ui::row(Some("key"), "Sign in to GitHub to get updates", "Alkyon is private, so this computer signs in once");
                let sign_in = ui::button("Sign in", "accent");
                sign_in.connect_clicked(move |_| {
                    let Some(engine) = engine.to_str() else { return };
                    if let Err(e) = ui::terminal(&[engine, "sign-in"]) {
                        ui::fail(&format!("Could not open a terminal: {e}"));
                    }
                });
                end.append(&again);
                end.append(&sign_in);
                holder.append(&row);
            }
            update::State::New => {
                let newest = check.newest.as_ref().map(|(_, time)| update::when(*time)).unwrap_or_default();
                let sub = match have {
                    Some(have) => format!("{newest} · you have {have}"),
                    None => newest,
                };
                let (row, end) = ui::row(Some("system_update_alt"), "A new Alkyon is ready", &sub);
                let go = ui::button("Update", "accent");
                go.connect_clicked(|_| install(vec!["update".into()], None));
                end.append(&again);
                end.append(&go);
                if check.changes.is_empty() {
                    holder.append(&row);
                } else {
                    let block = ui::block();
                    block.append(&row);
                    block.append(&change_list(&check.changes));
                    holder.append(&block);
                }
            }
        }
    });
}

/// Up to six changes, each with a dot, under the words of the row above.
fn change_list(changes: &[String]) -> gtk::Box {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    list.set_margin_start(WORDS_START);
    list.set_margin_end(14);
    list.set_margin_bottom(10);
    for change in changes.iter().take(6) {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let dot = ui::text("•", "sub");
        dot.set_valign(gtk::Align::Start);
        line.append(&dot);
        let text = ui::text(change, "sub");
        text.set_wrap(true);
        text.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        line.append(&text);
        list.append(&line);
    }
    if changes.len() > 6 {
        list.append(&ui::text(&format!("and {} more", changes.len() - 6), "sub"));
    }
    list
}

/// Where a row's words start: its padding, its icon and the space after it.
const WORDS_START: i32 = 52;

fn running_row() -> gtk::Box {
    let (stage, built) = ALKYON.with_borrow(|a| (a.stage, a.built));
    let block = ui::block();
    let (row, end) = ui::row(Some("system_update_alt"), stage_title(stage), "You can keep working. Your password is asked once, at the end");
    let cancel = ui::button("Cancel", "");
    cancel.connect_clicked(|b| {
        if let Some(cancel) = ALKYON.with_borrow(|a| a.cancel.clone()) {
            b.set_sensitive(false);
            cancel.cancel();
        }
    });
    end.append(&cancel);
    block.append(&row);
    let bar = gtk::ProgressBar::new();
    bar.set_margin_start(WORDS_START);
    bar.set_margin_end(14);
    bar.set_margin_bottom(10);
    block.append(&bar);
    if let Some(title) = desktop::name_label(row.upcast_ref()) {
        ALKYON.with_borrow_mut(|a| a.view = Some((title.downgrade(), bar.downgrade(), cancel.downgrade())));
    }
    draw_running(stage, built);
    block
}

fn draw_running(stage: Stage, built: f64) {
    ALKYON.with_borrow(|a| {
        let Some((title, bar, cancel)) = &a.view else { return };
        if let Some(title) = title.upgrade() { title.set_text(stage_title(stage)); }
        let installing = matches!(stage, Stage::Install | Stage::Done);
        if let Some(bar) = bar.upgrade() {
            bar.set_fraction(if installing { 1.0 } else if stage == Stage::Build { built } else { 0.0 });
        }
        // Stopping halfway through would leave some of each version.
        if installing && let Some(cancel) = cancel.upgrade() { cancel.set_sensitive(false); }
    });
}

/// Runs the engine to update, or to go back to the version of time `back`.
fn install(args: Vec<String>, back: Option<i64>) {
    let Some(engine) = update::engine() else { return };
    if ACTIVE.get().is_none() {
        ALKYON.with_borrow_mut(|a| {
            a.stage = if back.is_some() { Stage::Install } else { Stage::Check };
            a.built = 0.0;
            a.cancel = None;
        });
    }
    start(Update::Alkyon(back), async move {
        ALKYON.with_borrow_mut(|a| a.done = None);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let job = update::start(&engine, &args)?;
        ALKYON.with_borrow_mut(|a| a.cancel = Some(job.canceller()));
        let result = job.follow(|event| {
            let (stage, built) = ALKYON.with_borrow_mut(|a| {
                match event {
                    update::Event::Stage(stage) => a.stage = stage,
                    update::Event::Built(built) => a.built = built,
                }
                (a.stage, a.built)
            });
            draw_running(stage, built);
        }).await;
        ALKYON.with_borrow_mut(|a| {
            a.cancel = None;
            a.view = None;
            match result {
                Ok(true) => {
                    a.done = Some(finished_title(back));
                    Ok(())
                }
                // Signing in has its own row, which the check brings up.
                Ok(false) | Err(update::Failure::SignIn | update::Failure::Cancelled) => Err(String::new()),
                Err(update::Failure::Error(e)) => Err(e),
            }
        })
    });
}

fn restart_row(title: &str) -> gtk::Box {
    let (row, end) = ui::row(Some("check_circle"), title, "Restart the desktop parts to see it. Your windows stay open");
    let restart = ui::button("Restart now", "accent");
    restart.connect_clicked(|button| {
        button.set_sensitive(false);
        let button = button.clone();
        glib::spawn_future_local(async move {
            if restart_shell().await {
                ALKYON.with_borrow_mut(|a| a.done = None);
                crate::reload("updates");
            } else {
                button.set_sensitive(true);
                ui::fail("Could not restart Alkyon. Log out and back in to see it");
            }
        });
    });
    end.append(&restart);
    row
}

async fn restart_shell() -> bool {
    let Some(alkyon) = update::program("alkyon") else { return false };
    let argv: [&std::ffi::OsStr; 3] = [alkyon.as_os_str(), "msg".as_ref(), "restart".as_ref()];
    let Ok(proc) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE) else { return false };
    let Ok((out, _)) = proc.communicate_utf8_future(None).await else { return false };
    proc.is_successful() && out.is_some_and(|reply| reply.trim() == "ok")
}

/// The version before the one in use, and with a choice when more are kept.
fn load_previous(holder: gtk::Box, engine: std::path::PathBuf) {
    glib::spawn_future_local(async move {
        let Ok(text) = update::ask(&engine, &["downgrade", "--list"]).await else { return };
        let list = update::versions(&text);
        let older = update::older(&list).to_vec();
        let Some(first) = older.first() else { return };
        let kept = "kept on this computer, so going back is quick";
        let sub = if older.len() == 1 { format!("{} · {kept}", update::when(first.time)) } else { "Kept on this computer, so going back is quick".into() };
        let (row, end) = ui::row(Some("history"), "Previous version", &sub);
        let pick = (older.len() > 1).then(|| {
            let labels: Vec<String> = older.iter().map(|v| update::when(v.time)).collect();
            let pick = ui::dropdown(&labels.iter().map(String::as_str).collect::<Vec<_>>(), 0);
            end.append(&pick);
            pick
        });
        let back = ui::button("Go back", "");
        back.connect_clicked(move |b| {
            let Some(version) = older.get(pick.as_ref().map_or(0, |p| p.selected() as usize)) else { return };
            let (id, time) = (version.id.clone(), version.time);
            ui::confirm(ui::root(b), &format!("Go back to {}?", update::when(time)), "Your settings stay as they are. It asks for your password.", &[], "Go back", "accent", move || {
                install(vec!["downgrade".into(), id], Some(time));
            });
        });
        end.append(&back);
        holder.append(&row);
        holder.set_visible(true);
    });
}

fn load_system(card: Rc<gtk::Box>, refresh: bool) {
    ui::clear(&card);
    let (row, _) = ui::row(Some("deployed_code"), if refresh { "Refreshing repositories…" } else { "Checking for updates…" }, "");
    card.append(&row);
    glib::spawn_future_local(async move {
        if refresh {
            if !ui::begin() {
                return;
            }
            let r = pk::refresh(ui::progress("Refreshing")).await;
            ui::end();
            match r {
                Ok(()) => ui::done("Repositories refreshed"),
                Err(e) => ui::fail(&e),
            }
        }
        let result = pk::updates().await;
        ui::clear(&card);
        let list = match result {
            Ok(l) => l,
            Err(e) => {
                card.append(&ui::packages_failed("Could not check for updates", &e));
                return;
            }
        };
        let security = list.iter().filter(|p| p.info == pk::INFO_SECURITY).count();
        let important = list.iter().filter(|p| matches!(p.info, pk::INFO_IMPORTANT | pk::INFO_CRITICAL)).count();
        let (title, sub) = if list.is_empty() {
            ("Your system is up to date".to_string(), String::new())
        } else {
            (format!("{} updates available", list.len()), [(security, "security"), (important, "important")].iter().filter(|(n, _)| *n > 0).map(|(n, l)| format!("{n} {l}")).collect::<Vec<_>>().join(" · "))
        };
        let (row, end) = ui::row(Some(if list.is_empty() { "check_circle" } else { "system_update_alt" }), &title, &sub);
        let check = ui::button("Check", "");
        end.append(&check);
        let c = card.clone();
        check.connect_clicked(move |_| load_system(c.clone(), true));
        if !list.is_empty() {
            let update = ui::button("Update", "accent");
            end.append(&update);
            let ids: Vec<String> = list.iter().map(|p| p.id.clone()).collect();
            update.connect_clicked(move |b| update_system(b, ids.clone()));
        }
        card.append(&row);
        if !list.is_empty() {
            let mut sorted = list.clone();
            sorted.sort_by_key(|p| (p.info != pk::INFO_SECURITY, p.name().to_lowercase()));
            let exp = gtk::Expander::new(Some("Show packages"));
            exp.set_margin_start(14);
            exp.set_margin_bottom(6);
            let pending = std::cell::RefCell::new(Some(sorted));
            exp.connect_expanded_notify(move |e| {
                if !e.is_expanded() {
                    return;
                }
                let Some(sorted) = pending.borrow_mut().take() else { return };
                let inner = ui::list();
                for p in sorted.iter().take(300) {
                    let (r, end) = ui::row(None, p.name(), &format!("{} · {}", p.version(), p.repo()));
                    if p.info == pk::INFO_SECURITY {
                        end.append(&ui::badge("Security", "warn"));
                    }
                    inner.append(&r);
                }
                e.set_child(Some(&inner));
            });
            card.append(&exp);
        }
    });
}

fn update_system(button: &gtk::Button, ids: Vec<String>) {
    let parent = ui::root(button);
    if rolling() {
        ui::confirm(
            parent,
            "Update with zypper dup",
            "Rolling releases are updated with a full distribution upgrade. It can ask about conflicts or vendor changes, so it opens in a terminal where you see every step and answer each question. Your password goes to sudo in the terminal, never to this app.",
            &[],
            "Open terminal",
            "accent",
            || {
                if let Err(e) = ui::terminal(&["sudo", "zypper", "dup"]) {
                    ui::fail(&format!("Could not open a terminal: {e}"));
                }
            },
        );
        return;
    }
    let ids: Vec<String> = ids.into_iter().filter(|i| crate::guard::package_id(i)).collect();
    glib::spawn_future_local(async move {
        if !ui::begin() {
            return;
        }
        let sim = pk::update(&ids, true, ui::progress("Checking")).await;
        ui::end();
        match sim {
            Ok(changes) => {
                ui::done("Ready to update");
                let items: Vec<String> = changes.iter().map(|p| format!("{} {}", p.name(), p.version())).collect();
                ui::confirm(parent, "Install updates?", &format!("{} packages will change.", changes.len()), &items, "Update", "accent", move || {
                    start(Update::System(pk::Progress::default()), async move {
                        pk::update(&ids, false, |progress| {
                            ACTIVE.set(Some(Update::System(progress)));
                            show_progress();
                        }).await.map(|_| ())
                    });
                });
            }
            Err(e) => ui::fail(&e),
        }
    });
}

fn load_flatpak(card: Rc<gtk::Box>) {
    ui::clear(&card);
    if !flatpak::available() {
        card.append(&ui::get("Flatpak isn't installed", "Apps from Flathub need it. Get it from Alkyon Store", "flatpak"));
        return;
    }
    card.append(&ui::row(Some("package_2"), "Checking Flatpak apps…", "").0);
    glib::spawn_future_local(async move {
        let result = flatpak::updates().await;
        let installed = flatpak::installed().await.unwrap_or_default();
        ui::clear(&card);
        match result {
            Ok(list) => {
                let title = if list.is_empty() { "All Flatpak apps are up to date".to_string() } else { format!("{} app updates", list.len()) };
                let (row, end) = ui::row(Some("package_2"), &title, if list.is_empty() { "" } else { "Updated from Flathub without touching the system" });
                if !list.is_empty() {
                    let b = ui::button("Update apps", "accent");
                    end.append(&b);
                    b.connect_clicked(|_| start(Update::Flatpak, flatpak::update_all()));
                }
                card.append(&row);
                for (id, version) in &list {
                    let app = installed.iter().find(|a| a.id == *id);
                    let desktop = gio_unix::DesktopAppInfo::new(&format!("{id}.desktop"));
                    let name = app.map(|a| a.name.clone()).filter(|n| !n.is_empty()).or_else(|| desktop.as_ref().map(|d| d.display_name().to_string())).unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string());
                    let from = app.map(|a| a.version.clone()).unwrap_or_default();
                    let sub = match (from.is_empty(), version.is_empty()) {
                        (false, false) if from != *version => format!("{from} → {version}"),
                        (_, false) => version.clone(),
                        _ => "New build available".to_string(),
                    };
                    let (r, _) = ui::row(None, &name, &sub);
                    let image = match desktop.as_ref().and_then(kit::terminal::icon) {
                        Some(i) => gtk::Image::from_gicon(&i),
                        None => gtk::Image::from_icon_name("application-x-executable"),
                    };
                    image.set_pixel_size(28);
                    r.prepend(&image);
                    card.append(&r);
                }
            }
            Err(e) => card.append(&ui::row(Some("error"), "Could not check Flatpak apps", &e).0),
        }
    });
}

fn load_firmware(card: Rc<gtk::Box>) {
    ui::clear(&card);
    card.append(&ui::row(Some("memory"), "Reading devices…", "").0);
    glib::spawn_future_local(async move {
        let result = fw::devices().await;
        ui::clear(&card);
        match result {
            Ok(devices) => {
                let updatable = devices.iter().filter(|d| d.updatable).count();
                let (row, end) = ui::row(Some("memory"), &format!("{} devices", devices.len()), &format!("{updatable} support firmware updates through fwupd"));
                let b = ui::button("Check firmware", "");
                end.append(&b);
                b.connect_clicked(|_| {
                    if let Err(e) = ui::terminal(&["fwupdmgr", "update"]) {
                        ui::fail(&e);
                    }
                });
                card.append(&row);
                for d in devices.iter().take(12) {
                    let (r, end) = ui::row(None, &d.name, &format!("{} · {}", d.vendor, d.version));
                    if d.updatable {
                        end.append(&ui::badge("Updatable", ""));
                    }
                    card.append(&r);
                }
            }
            Err(e) if e == fw::MISSING => card.append(&ui::get(&e, "Firmware updates need it. Get it from Alkyon Store", "fwupd")),
            Err(e) => card.append(&ui::row(Some("error"), "Firmware service unavailable", &e).0),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windowless_update_waits_for_result_and_notifies_once() {
        // Own the notifications name only in an isolated child bus.
        let Ok(case) = std::env::var("ALKYON_UPDATE_TEST") else {
            for case in ["success", "failure"] {
                let out = std::process::Command::new("dbus-run-session")
                    .arg("--").arg(std::env::current_exe().unwrap())
                    .args(["--exact", "updates::tests::windowless_update_waits_for_result_and_notifies_once", "--nocapture"])
                    .env("ALKYON_UPDATE_TEST", case).output().unwrap();
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            }
            return;
        };
        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
        let name = "org.freedesktop.Notifications";
        conn.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "RequestName", Some(&(name, 0u32).to_variant()), None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE).unwrap();
        let node = gio::DBusNodeInfo::for_xml(r#"<node><interface name="org.freedesktop.Notifications">
            <method name="Notify"><arg type="s"/><arg type="u"/><arg type="s"/><arg type="s"/>
            <arg type="s"/><arg type="as"/><arg type="a{sv}"/><arg type="i"/><arg type="u" direction="out"/>
            </method></interface></node>"#).unwrap();
        let messages = Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = messages.clone();
        let _id = conn.register_object("/org/freedesktop/Notifications", &node.lookup_interface(name).unwrap())
            .method_call(move |_, _, _, _, _, params, invocation| {
                received.borrow_mut().push(params.child_value(3).get::<String>().unwrap());
                invocation.return_value(Some(&(1u32,).to_variant()));
            }).build().unwrap();

        let app = gio::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        let success = case == "success";
        app.connect_activate(move |_| {
            let update = if success { Update::System(pk::Progress::default()) } else { Update::Flatpak };
            start(update, async move {
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
                if success { Ok(()) } else { Err("private backend details".into()) }
            });
        });
        assert_eq!(app.run_with_args(&["test"]), glib::ExitCode::SUCCESS);
        assert!(ACTIVE.get().is_none());
        assert_eq!(messages.borrow().as_slice(), [if success { "Updates installed" } else { "Flatpak update failed" }]);
    }
}
