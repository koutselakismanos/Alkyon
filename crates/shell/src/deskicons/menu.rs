//! The desktop's right-click menu and new folders.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuAction {
    NewFolder,
    Wallpaper,
    Terminal,
    Sort,
    OpenFolder,
    Separator,
    DesktopSettings,
    DisplaySettings,
    Open,
    Reveal,
    Cut,
    Copy,
    CopyPath,
    Rename,
    Duplicate,
    Trash,
    Undo,
    Paste,
    SelectAll,
    AllowLaunching,
    QuickLook,
    Extract,
    Compress,
    CompressAs,
    Stop,
}
impl MenuAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::NewFolder => "New Folder…",
            Self::Wallpaper => "Change Wallpaper",
            Self::Terminal => "Open Terminal Here",
            Self::Sort => "Sort by Name",
            Self::OpenFolder => "Open Desktop Folder",
            Self::Separator => "",
            Self::DesktopSettings => "Desktop Settings",
            Self::DisplaySettings => "Display Settings",
            Self::Open => "Open",
            Self::Reveal => "Show in Files",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::CopyPath => "Copy Path",
            Self::Rename => "Rename…",
            Self::Duplicate => "Duplicate",
            Self::Trash => "Move to Trash",
            Self::Undo => "Undo",
            Self::Paste => "Paste",
            Self::SelectAll => "Select All",
            Self::AllowLaunching => "Allow Launching",
            Self::QuickLook => "Quick Look",
            Self::Extract => "Extract",
            Self::Compress => "Compress",
            Self::CompressAs => "Compress As…",
            Self::Stop => "Stop",
        }
    }

    /// The same glyphs Files uses for these.
    pub(super) fn glyph(self) -> &'static str {
        match self {
            Self::NewFolder => "create_new_folder",
            Self::Wallpaper => "wallpaper",
            Self::Terminal => "terminal",
            Self::Sort => "sort",
            Self::OpenFolder => "folder_open",
            Self::Separator => "",
            Self::DesktopSettings => "settings",
            Self::DisplaySettings => "monitor",
            Self::Open => "open_in_new",
            Self::Reveal => "folder_open",
            Self::Cut => "content_cut",
            Self::Copy => "content_copy",
            Self::CopyPath => "link",
            Self::Rename => "edit",
            Self::Duplicate => "library_add",
            Self::Trash => "delete",
            Self::Undo => "undo",
            Self::Paste => "content_paste",
            Self::SelectAll => "select_all",
            Self::AllowLaunching => "verified_user",
            Self::QuickLook => "visibility",
            Self::Extract => "unarchive",
            Self::Compress => "folder_zip",
            Self::CompressAs => "tune",
            Self::Stop => "close",
        }
    }

    pub(super) fn keys(self) -> &'static str {
        match self {
            Self::Cut => "Ctrl+X",
            Self::Copy => "Ctrl+C",
            Self::Paste => "Ctrl+V",
            Self::SelectAll => "Ctrl+A",
            Self::Undo => "Ctrl+Z",
            Self::Rename => "F2",
            Self::Trash => "Delete",
            Self::Open | Self::Extract => "Enter",
            Self::QuickLook => "Space",
            _ => "",
        }
    }
}
/// `archive`: one file that opening extracts. `working`: the selection is being compressed or
/// extracted.
pub(super) fn menu_entries(on_icon: bool, selected: usize, undo: bool, untrusted: bool, archive: bool, working: bool) -> Vec<MenuAction> {
    use MenuAction::*;
    if !on_icon {
        let mut rows = vec![NewFolder, Paste, SelectAll];
        if undo {
            rows.push(Undo);
        }
        rows.extend([Separator, Terminal, Sort, OpenFolder, Separator, Wallpaper, DesktopSettings, DisplaySettings]);
        return rows;
    }
    let mut rows = if selected > 1 {
        vec![Open, QuickLook, Separator, Cut, Copy, Duplicate, Separator]
    } else if untrusted {
        vec![Open, QuickLook, AllowLaunching, Reveal, Separator, Cut, Copy, CopyPath, Separator, Rename, Duplicate, Separator]
    } else {
        vec![Open, QuickLook, Reveal, Separator, Cut, Copy, CopyPath, Separator, Rename, Duplicate, Separator]
    };
    rows.extend([Compress, CompressAs, Separator, Trash]);
    if archive && selected == 1 {
        rows[0] = Extract;
    }
    if working {
        rows.splice(0..0, [Stop, Separator]);
    }
    rows
}
/// `widget`: the desktop widget clicked on, whose settings head the menu.
pub(super) fn menu(d: &Rc<RefCell<Desktop>>, on_icon: bool, x: f64, y: f64, widget: Option<&'static str>) {
    preview::close(d);
    // Only what the desktop had before the menu comes back to it: a right click on a widget's
    // own surface leaves the keyboard with the window that had it.
    let had_keyboard = d.try_borrow().is_ok_and(|d| d.keyboard);
    release_keyboard();
    let (app, monitor, entries) = {
        let Ok(state) = d.try_borrow() else { return };
        let Some(app) = state.app.upgrade() else {
            return;
        };
        let chosen: Vec<&FileData> = state.items.iter().filter(|i| state.selected.contains(&i.data.name)).map(|i| &i.data).collect();
        let untrusted = chosen.iter().any(|f| f.launcher && !f.trusted);
        let archive = chosen.iter().any(|f| !f.directory && f.path.file_name().is_some_and(|n| kit::archive::opens(&n.to_string_lossy())));
        let working = chosen.iter().any(|f| crate::archives::progress(&f.path).is_some());
        (app, state.monitor.clone(), menu_entries(on_icon, state.selected.len(), can_undo(), untrusted, archive, working))
    };
    let mut rows = rows(d, &app, entries, (x, y));
    if let Some(name) = widget {
        rows.insert(0, Row::Sep);
        rows.insert(0, Row::item("Widget Settings", move || crate::deskcards::open_settings(name)).glyph("widgets"));
    }
    // The shared menu uses an Overlay surface with Exclusive keyboard mode and
    // a Top-layer outside-click scrim: no popup grab from the Bottom desktop.
    // However it closes, a desktop that had the keyboard takes it back: the selection stays,
    // and Delete or Ctrl+V should still reach it. What a row opens next takes it again.
    if had_keyboard {
        let weak = Rc::downgrade(d);
        popmenu::then(move || {
            if let Some(d) = weak.upgrade() {
                reclaim_keyboard(&d);
            }
        });
    }
    popmenu::show_desktop(&app, Some(monitor), x, y, rows);
}
/// The rows of `entries`, for the desktop `d`: what they make or paste lands at (`x`, `y`).
fn rows(d: &Rc<RefCell<Desktop>>, app: &Rc<App>, entries: Vec<MenuAction>, (x, y): (f64, f64)) -> Vec<Row> {
    let (folder, files, clipboard) = {
        let Ok(state) = d.try_borrow() else { return Vec::new() };
        (
            state.folder.clone(),
            state
                .items
                .iter()
                .filter(|i| state.selected.contains(&i.data.name))
                .map(|i| i.data.clone())
                .collect::<Vec<_>>(),
            state.paint.clone(),
        )
    };
    entries
        .into_iter()
        .map(|action| {
            if action == MenuAction::Separator {
                return Row::Sep;
            }
            let weak = Rc::downgrade(d);
            let app = Rc::downgrade(app);
            let folder = folder.clone();
            let files = files.clone();
            let paint = clipboard.clone();
            let row = Row::item(action.label(), move || match action {
                MenuAction::Cut | MenuAction::Copy => clip(&paint, &files, action == MenuAction::Cut),
                MenuAction::Paste => {
                    if let Some(d) = weak.upgrade() {
                        paste(&d, (x, y));
                    }
                }
                MenuAction::Duplicate => {
                    if let Some(d) = weak.upgrade() {
                        let uris = files.iter().map(|f| gio::File::for_path(&f.path).uri().to_string()).collect();
                        import_drop(&d, uris, (x + 24.0, y + 24.0), true, false, |_| {});
                    }
                }
                MenuAction::SelectAll => {
                    if let Some(d) = weak.upgrade() {
                        select_all(&d);
                    }
                }
                MenuAction::Undo => {
                    if let Some(d) = weak.upgrade() {
                        super::ops::undo(&d);
                    }
                }
                MenuAction::NewFolder => {
                    let folder = folder.clone();
                    let weak = weak.clone();
                    glib::spawn_future_local(async move {
                        match gio::spawn_blocking(move || new_folder(&folder)).await {
                            Ok(Ok(path)) => {
                                if let Some(d) = weak.upgrade() {
                                    {
                                        let mut state = d.borrow_mut();
                                        if state.closed {
                                            return;
                                        }
                                        state.rename_pending = path.file_name().map(name_key);
                                        if let Some(name) = state.rename_pending.clone() {
                                            let pos =
                                                drop_cascade(state.grid, (x, y), state.page, 1)[0];
                                            state.saved.insert(name, pos);
                                        }
                                    }
                                    save(&d);
                                    refresh(&d);
                                }
                            }
                            other => eprintln!("alkyon: desktop new folder: {other:?}"),
                        }
                    });
                }
                MenuAction::Wallpaper => {
                    if let Some(app) = app.upgrade() {
                        crate::picker::toggle(&app);
                    }
                }
                MenuAction::Terminal => {
                    let command = kit::terminal::command();
                    let argv: Vec<_> = command
                        .split_whitespace()
                        .map(std::ffi::OsStr::new)
                        .collect();
                    let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
                    launcher.set_cwd(&folder);
                    if !argv.is_empty()
                        && let Err(e) = launcher.spawn(&argv)
                    {
                        eprintln!("alkyon: desktop terminal: {e}");
                    }
                }
                MenuAction::Sort => {
                    if let Some(d) = weak.upgrade() {
                        {
                            let Ok(mut state) = d.try_borrow_mut() else {
                                return;
                            };
                            state.sort_by_name();
                        }
                        save(&d);
                        animate(&d);
                    }
                }
                MenuAction::OpenFolder => show_files(&folder),
                MenuAction::DesktopSettings | MenuAction::DisplaySettings => {
                    let page = if action == MenuAction::DesktopSettings {
                        "desktop"
                    } else {
                        "displays"
                    };
                    if let Err(e) = gio::Subprocess::newv(
                        &[
                            std::ffi::OsStr::new("alkyon-settings"),
                            std::ffi::OsStr::new(page),
                        ],
                        gio::SubprocessFlags::NONE,
                    ) {
                        eprintln!("alkyon: desktop settings: {e}");
                    }
                }
                MenuAction::Open => {
                    let app = app.upgrade();
                    files.iter().for_each(|f| open(app.as_ref(), f));
                }
                MenuAction::AllowLaunching => {
                    use std::os::unix::fs::PermissionsExt;
                    for f in files.iter().filter(|f| f.launcher) {
                        if let Ok(meta) = std::fs::metadata(&f.path) {
                            let mut perms = meta.permissions();
                            perms.set_mode(perms.mode() | 0o100);
                            if let Err(e) = std::fs::set_permissions(&f.path, perms) {
                                eprintln!("alkyon: allow launching: {e}");
                            }
                        }
                    }
                    if let Some(d) = weak.upgrade() {
                        refresh(&d);
                    }
                }
                MenuAction::Extract => {
                    if let (Some(app), Some(file)) = (app.upgrade(), files.first()) {
                        unpack(&app, file.path.clone());
                    }
                }
                MenuAction::Compress | MenuAction::CompressAs => {
                    if let (Some(app), Some(d)) = (app.upgrade(), weak.upgrade()) {
                        let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
                        if action == MenuAction::Compress {
                            match kit::archive::Order::plain(&paths) {
                                Ok(order) => compress(&app, paths, order, true),
                                Err(text) => app.request(crate::app::Peek::Note { text }),
                            }
                        } else {
                            let output = d.borrow().output.clone();
                            let weak = Rc::downgrade(&app);
                            crate::archives::order(&app, &output, paths.clone(), move |order| {
                                if let Some(app) = weak.upgrade() {
                                    compress(&app, paths, order, false);
                                }
                            });
                        }
                    }
                }
                MenuAction::Stop => files.iter().for_each(|f| crate::archives::stop(&f.path)),
                MenuAction::QuickLook => {
                    if let Some(d) = weak.upgrade() {
                        quick_look(&d);
                    }
                }
                MenuAction::Reveal => {
                    if let Some(file) = files.first() {
                        reveal_file(&file.path);
                    }
                }
                MenuAction::Rename => {
                    if let Some(d) = weak.upgrade() {
                        rename(&d);
                    }
                }
                MenuAction::CopyPath => {
                    if let Some(file) = files.first() {
                        paint.clipboard().set_text(&file.path.to_string_lossy());
                    }
                }
                MenuAction::Trash => {
                    if let Some(d) = weak.upgrade() {
                        trash(&d, files.iter().map(|f| f.path.clone()).collect());
                    }
                }
                MenuAction::Separator => {}
            });
            let row = row.glyph(action.glyph()).hint(action.keys());
            if action == MenuAction::Trash {
                row.danger()
            } else {
                row
            }
        })
        .collect()
}
/// Compresses desktop files and selects what that makes.
fn compress(app: &Rc<App>, paths: Vec<PathBuf>, order: kit::archive::Order, rename: bool) {
    let made = RefCell::new(Vec::new());
    crate::archives::compress(app, paths.clone(), order, move |out| {
        made.borrow_mut().push(out);
        arrived(&paths, &made.borrow(), None, rename && made.borrow().len() == 1);
    });
}
/// The menu bar's File menu for the desktop on `output`. Without desktop icons, or while the
/// lyrics hide them, nothing that lands there would be seen, so only its folder is offered.
pub fn file_rows(app: &Rc<App>, output: &str) -> Vec<Row> {
    use MenuAction::*;
    let all = surfaces();
    let Some(d) = all.iter().find(|d| d.borrow().output == output).or(all.first()).filter(|d| !crate::alone::away(&d.borrow().output)) else {
        return vec![Row::item(OpenFolder.label(), || show_files(&desktop_folder()))];
    };
    // The menu bar's menus have no glyphs.
    rows(d, app, vec![NewFolder, Paste, Separator, OpenFolder], screen_middle(d)).into_iter().map(|r| r.glyph("")).collect()
}
pub(super) fn folder_names() -> impl Iterator<Item = String> {
    (1..10000).map(|n| {
        if n == 1 {
            "New Folder".into()
        } else {
            format!("New Folder {n}")
        }
    })
}
pub(super) fn next_folder_name(mut exists: impl FnMut(&str) -> bool) -> Option<String> {
    folder_names().find(|name| !exists(name))
}
pub(super) fn new_folder(folder: &Path) -> std::io::Result<PathBuf> {
    loop {
        let name = next_folder_name(|name| folder.join(name).symlink_metadata().is_ok())
            .ok_or_else(|| std::io::Error::other("No free folder name"))?;
        let path = folder.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            // Another creator can win between the name search and mkdir.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}
