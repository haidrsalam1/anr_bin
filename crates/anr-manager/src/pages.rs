//! The pages of the window. Each is built from the state when it is shown or the state changes.
use crate::app::{App, Info, Msg, Operation};
use crate::dialogs;
use crate::widgets::{button, column, group, megabytes, message, pill, row, state_pill, time};
use anr_core::compat::{Check, State};
use anr_core::engine::{LaunchSetup, NO_START};
use anr_core::model::{Game, LauncherKind};
use anr_core::optiscaler::Detected;
use anr_core::package::Kind;
use anr_core::platform::DLL_OVERRIDES;
use anr_core::play;
use anr_core::settings::{Appearance, Channel, LogLevel, Settings};
use anr_core::state::Activity;
use relm4::adw::prelude::*;
use relm4::{ComponentSender, adw, gtk};
use std::path::{Path, PathBuf};

type Sender = ComponentSender<App>;

/// A page of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Overview.
    Dashboard,
    /// All games.
    Games,
    /// One game.
    Details,
    /// Releases and packages.
    Downloads,
    /// Past operations.
    Logs,
    /// Settings.
    Settings,
}

impl Page {
    /// Pages in the sidebar.
    pub const MENU: [Self; 5] = [Self::Dashboard, Self::Games, Self::Downloads, Self::Logs, Self::Settings];

    /// Position in the sidebar.
    pub fn index(self) -> i32 {
        let page = if self == Self::Details { Self::Games } else { self };
        (0..).zip(Self::MENU).find_map(|(i, p)| (p == page).then_some(i)).unwrap_or(0)
    }

    /// Title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Games => "My Games",
            Self::Details => "Game",
            Self::Downloads => "Downloads",
            Self::Logs => "Activity Logs",
            Self::Settings => "Settings",
        }
    }

    /// Icon name.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Dashboard => "go-home-symbolic",
            Self::Games | Self::Details => "applications-games-symbolic",
            Self::Downloads => "folder-download-symbolic",
            Self::Logs => "document-open-recent-symbolic",
            Self::Settings => "emblem-system-symbolic",
        }
    }
}

/// Builds the visible page.
pub fn view(app: &App, sender: &Sender) -> gtk::Widget {
    match app.page {
        Page::Dashboard => dashboard(app, sender),
        Page::Games => games(app, sender),
        Page::Details => details(app, sender),
        Page::Downloads => downloads(app, sender),
        Page::Logs => logs(app, sender),
        Page::Settings => settings(app, sender),
    }
}

/// A button that sends one message.
fn send(sender: &Sender, label: &str, class: Option<&str>, message: impl Fn() -> Msg + 'static) -> gtk::Button {
    let sender = sender.clone();
    button(label, class, move || sender.input(message()))
}

// Dashboard

fn dashboard(app: &App, sender: &Sender) -> gtk::Widget {
    let infos: Vec<_> = app.data.info.values().collect();
    let count = |f: &dyn Fn(&&&Info) -> bool| infos.iter().filter(f).count();
    let problems = |i: &&&Info| matches!(i.report.state, State::Unsupported | State::Unknown);
    let tiles = gtk::FlowBox::builder()
        .homogeneous(true)
        .max_children_per_line(4)
        .min_children_per_line(2)
        .column_spacing(12)
        .row_spacing(12)
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for (title, number, filter) in [
        ("Games", infos.len(), 0),
        ("With ANR", count(&|i| i.installed()), 1),
        ("Updates", count(&|i| app.has_update(i)), 2),
        ("Need attention", count(&problems), 3),
    ] {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.add_css_class("game");
        let value = gtk::Label::new(Some(&number.to_string()));
        value.add_css_class("number");
        let label = gtk::Label::new(Some(title));
        label.add_css_class("dim-label");
        content.append(&value);
        content.append(&label);
        let sender = sender.clone();
        let tile = gtk::Button::builder().child(&content).css_classes(["card"]).build();
        tile.connect_clicked(move |_| sender.input(Msg::ShowGames(filter)));
        tiles.append(&tile);
    }

    let mut system: Vec<_> = app
        .data
        .gpus
        .iter()
        .map(|g| {
            let row = row(&format!("{} {}", g.vendor, g.model), &format!("Driver: {}", g.driver));
            row.add_suffix(&match g.support {
                anr_core::gpu::Support::Listed => pill("Supported by ANR", "good"),
                anr_core::gpu::Support::NotListed => pill("Not supported by ANR", "bad"),
                anr_core::gpu::Support::Unknown => pill("Unknown", "plain"),
            });
            row
        })
        .collect();
    system.push(release_row(app, sender));
    let mut children = vec![tiles.upcast(), group("System", &system).upcast()];
    if !app.data.library.warnings.is_empty() {
        let rows: Vec<_> = app.data.library.warnings.iter().map(|w| row(w, "")).collect();
        children.push(group("Problems while reading", &rows).upcast());
    }
    let recent: Vec<_> = app.data.activities.iter().take(5).map(activity_row).collect();
    let recent = if recent.is_empty() { vec![row("Nothing yet", "Operations appear here")] } else { recent };
    children.push(group("Recent operations", &recent).upcast());
    column(&children)
}

fn release_row(app: &App, sender: &Sender) -> adw::ActionRow {
    let row = match (app.latest(), &app.release_error) {
        (Some(release), error) => {
            let date = release.published_at.map(time).unwrap_or_default();
            let note = error.as_ref().map(|e| format!(". The list may be old: {e}")).unwrap_or_default();
            row(&format!("ANR FG {}", release.version()), &format!("Published {date}{note}"))
        }
        (None, Some(error)) => row("Releases are not available", error),
        (None, None) => row("Releases have not been checked", ""),
    };
    row.add_suffix(&send(sender, "Check now", None, || Msg::CheckReleases));
    row
}

// Games

/// Shows a game's cover, or a placeholder.
fn cover(app: &App, game: &Game, width: i32) -> gtk::Widget {
    let height = width * 3 / 2;
    let texture = game.cover.as_ref().and_then(|path| {
        let load = || gtk::gdk::Texture::from_filename(path).inspect_err(|e| tracing::debug!("cover: {e}")).ok();
        app.covers.borrow_mut().entry(path.clone()).or_insert_with(load).clone()
    });
    let child: gtk::Widget = match texture {
        Some(texture) => gtk::Picture::builder()
            .paintable(&texture)
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .build()
            .upcast(),
        None => gtk::Image::builder().icon_name("applications-games-symbolic").pixel_size(width / 3).build().upcast(),
    };
    child.set_size_request(width, height);
    child.set_overflow(gtk::Overflow::Hidden);
    child.add_css_class("cover");
    // A picture asks for the size of its image; the clamps hold it to ours.
    let clamp = |child: &gtk::Widget, orientation, size| {
        let clamp = adw::Clamp::builder().orientation(orientation).maximum_size(size).tightening_threshold(size);
        clamp.unit(adw::LengthUnit::Px).child(child).build().upcast::<gtk::Widget>()
    };
    let child = clamp(&clamp(&child, gtk::Orientation::Vertical, height), gtk::Orientation::Horizontal, width);
    child.set_halign(gtk::Align::Center);
    child.set_valign(gtk::Align::Start);
    child
}

fn status(app: &App, info: &Info) -> gtk::Label {
    if app.has_update(info) {
        pill("Update available", "warn")
    } else if !info.not_loaded.is_empty() {
        pill("ANR is not loaded", "warn")
    } else if info.installed() {
        pill(&format!("ANR {}", info.version.as_deref().unwrap_or("installed")), "good")
    } else {
        state_pill(info.report.state)
    }
}

fn games(app: &App, sender: &Sender) -> gtk::Widget {
    let scan = send(sender, "Search again", None, || Msg::Scan);
    scan.set_sensitive(!app.scanning);
    let add = send(sender, "Add a game…", None, || Msg::AddGame);
    if app.data.library.games.is_empty() {
        let (title, text) = if app.scanning {
            ("Searching for games", if DLL_OVERRIDES { "Steam, Lutris, Heroic and Bottles" } else { "Steam" })
        } else {
            (
                "No games found",
                if DLL_OVERRIDES {
                    "Install a game in Steam, Lutris, Heroic or Bottles, or add one by hand"
                } else {
                    "Install a game in Steam, or add the folder of any other game"
                },
            )
        };
        return message("applications-games-symbolic", title, text, Some(&add));
    }

    let bar = adw::WrapBox::builder().child_spacing(8).line_spacing(8).build();
    let search = gtk::SearchEntry::builder().placeholder_text("Search").hexpand(true).build();
    search.set_text(&app.search.borrow());
    let filter = gtk::DropDown::from_strings(FILTERS);
    filter.set_selected(app.filter.get());
    filter.set_tooltip_text(Some("Show only"));
    bar.append(&filter);
    bar.append(&scan);
    bar.append(&add);

    let list = gtk::FlowBox::builder()
        .homogeneous(true)
        .max_children_per_line(6)
        .column_spacing(12)
        .row_spacing(12)
        .valign(gtk::Align::Start)
        .selection_mode(gtk::SelectionMode::None)
        .build();
    use gtk::pango::EllipsizeMode::{End, Start};
    let mut entries = vec![];
    for game in &app.data.library.games {
        let Some(info) = app.data.info.get(&game.id) else { continue };
        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("game");
        card.append(&cover(app, game, 140));
        let label = |text: &str, class: &str, ellipsize| {
            let label = gtk::Label::builder().label(text).xalign(0.0).ellipsize(ellipsize);
            let label = label.max_width_chars(16).tooltip_text(text).build();
            label.add_css_class(class);
            label
        };
        card.append(&label(&game.name, "heading", End));
        card.append(&label(&game.launcher_names(), "caption", End));
        card.append(&label(&game.install_dir.display().to_string(), "dim-label", Start));
        card.append(&status(app, info));
        let (sender, id) = (sender.clone(), game.id.clone());
        let tile = gtk::Button::builder().child(&card).css_classes(["card"]).build();
        tile.connect_clicked(move |_| sender.input(Msg::Open(id.clone())));
        list.append(&tile);
        entries.push((game.name.to_lowercase(), matching_filters(app, game, info)));
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&search);
    let none = gtk::Label::new(Some("No game matches"));
    none.add_css_class("dim-label");

    let shared = std::rc::Rc::new((entries, list.clone(), none.clone()));
    let apply = move |text: &str, filter: u32| {
        let (entries, list, none) = &*shared;
        let text = text.to_lowercase();
        let mut visible = 0;
        for (index, (name, filters)) in entries.iter().enumerate() {
            let show = name.contains(&text) && filters.contains(&filter);
            visible += usize::from(show);
            if let Some(child) = i32::try_from(index).ok().and_then(|i| list.child_at_index(i)) {
                child.set_visible(show);
            }
        }
        none.set_visible(visible == 0);
    };
    apply(&search.text(), filter.selected());
    let (apply_search, sender_search, filter_ref) = (apply.clone(), sender.clone(), filter.clone());
    search.connect_search_changed(move |s| {
        apply_search(&s.text(), filter_ref.selected());
        sender_search.input(Msg::Filter(s.text().into(), filter_ref.selected()));
    });
    let sender = sender.clone();
    filter.connect_selected_notify(move |f| {
        apply(&search.text(), f.selected());
        sender.input(Msg::Filter(search.text().into(), f.selected()));
    });
    content.append(&bar);
    content.append(&none);
    content.append(&list);
    column(&[content.upcast()])
}

const FILTERS: &[&str] = if DLL_OVERRIDES {
    &["All games", "With ANR", "Updates", "Need attention", "Steam", "Added by hand", "Lutris", "Heroic", "Bottles"]
} else {
    &["All games", "With ANR", "Updates", "Need attention", "Steam", "Added by hand"]
};

/// Positions in [`FILTERS`] that a game belongs to.
fn matching_filters(app: &App, game: &Game, info: &Info) -> Vec<u32> {
    let has = |kind| game.launchers.iter().any(|l| l.kind == kind);
    let tests = [
        true,
        info.installed(),
        app.has_update(info),
        matches!(info.report.state, State::Unsupported | State::Unknown),
        has(LauncherKind::Steam),
        has(LauncherKind::Manual),
        has(LauncherKind::Lutris),
        has(LauncherKind::Heroic),
        has(LauncherKind::Bottles),
    ];
    (0..).zip(tests).filter_map(|(i, matches)| matches.then_some(i)).collect()
}

// Details

/// Shown when a launcher setting is missing.
const NOT_LOADED: &str = "ANR is installed, but the game's launch setting does not load it, so the game runs without ANR. \
                          Reinstall ANR to set it again";

fn check_row(title: &str, check: &Check) -> adw::ActionRow {
    let row = row(title, &check.text);
    row.add_suffix(&state_pill(check.state));
    row
}

fn details(app: &App, sender: &Sender) -> gtk::Widget {
    let found = app.selected.as_ref().and_then(|id| Some((app.game(id)?, app.data.info.get(id)?)));
    let Some((game, info)) = found else {
        return message("applications-games-symbolic", "This game is no longer there", "Search for games again", None);
    };
    let report = &info.report;

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    head.append(&cover(app, game, 150));
    let side = gtk::Box::new(gtk::Orientation::Vertical, 10);
    side.set_hexpand(true);
    let name = gtk::Label::builder().label(&game.name).xalign(0.0).wrap(true).css_classes(["title-1"]).build();
    side.append(&name);
    side.append(&status(app, info));
    let ready = gtk::Label::builder().label(&report.ready.text).xalign(0.0).wrap(true).build();
    side.append(&ready);
    side.append(&actions(app, sender, game, info));
    head.append(&side);

    let folder = game.exe_dir().unwrap_or_else(|| game.install_dir.clone());
    let place = row("Installation folder", &game.install_dir.display().to_string());
    place.add_suffix(&button("Open", None, move || open(&folder)));
    let mut about = vec![row("Launcher", &game.launcher_names()), place, executable_row(sender, game)];
    for entry in &game.launchers {
        if let Some(prefix) = &entry.prefix {
            about.push(row(&format!("{} prefix", entry.kind), &prefix.display().to_string()));
        }
    }
    if info.installed() {
        let version = info.version.as_deref().unwrap_or("Unknown version");
        let origin = if info.managed { "" } else { ", not installed by this app" };
        about.push(row("ANR version", &format!("{version}{origin}")));
    }
    if let Some(latest) = app.latest() {
        about.push(row("Available version", latest.version()));
    }

    if let Some(old) = &info.old_proton {
        let name = old.as_deref().unwrap_or("chosen by Steam");
        let place = row("Proton before ANR", name);
        let (game_id, old) = (game.id.clone(), old.clone());
        let back = Operation::Proton { game: game_id, name: old };
        let button = send(sender, "Put back", None, move || Msg::Run(back.clone()));
        button.set_valign(gtk::Align::Center);
        button.set_sensitive(app.busy.is_none());
        place.add_suffix(&button);
        about.push(place);
    }

    let mut checks = vec![
        check_row("Graphics card", &report.gpu),
        check_row("Launcher", &report.launcher),
        check_row("OptiScaler", &report.optiscaler),
        check_row("Graphics API", &report.api),
    ];
    if DLL_OVERRIDES {
        checks.insert(2, check_row("Wine or Proton", &report.tool));
    }
    let package = report.package.map_or("Cannot be decided".into(), |k| k.to_string());
    checks.push(row("Package", &package));
    let mut children = vec![head.upcast(), group("About", &about).upcast(), group("Compatibility", &checks).upcast()];
    let mut hints: Vec<_> = report.limitations.iter().map(String::as_str).collect();
    if matches!(&report.detected, Some(Detected::Anr(anr)) if anr.proxy.is_some()) {
        hints.push(NO_START);
    }
    let not_loaded = info.not_loaded.join("; ");
    if !not_loaded.is_empty() {
        hints.insert(0, NOT_LOADED);
    }
    if !hints.is_empty() {
        let rows: Vec<_> =
            hints.into_iter().map(|hint| row(hint, if hint == NOT_LOADED { &not_loaded } else { "" })).collect();
        if let Some(name) = &info.other_proton {
            let hint = rows.iter().find(|r| r.title().contains("uses Proton build"));
            let operation = Operation::Proton { game: game.id.clone(), name: Some(name.clone()) };
            let button = send(sender, &format!("Use {name}"), None, move || Msg::Run(operation.clone()));
            button.set_valign(gtk::Align::Center);
            button.set_sensitive(app.busy.is_none());
            if let Some(hint) = hint {
                hint.add_suffix(&button);
            }
        }
        children.push(group("Good to know", &rows).upcast());
    }
    if !info.points.is_empty() {
        let rows: Vec<_> = info
            .points
            .iter()
            .map(|point| {
                let version = point.details.version.as_deref().map(|v| format!(", with ANR {v}")).unwrap_or_default();
                let row = row(&time(point.created), &format!("{}{version}", point.details.reason));
                let (id, game_id, sender) = (point.id, game.id.clone(), sender.clone());
                let restore = gtk::Button::with_label("Restore…");
                restore.set_valign(gtk::Align::Center);
                restore.set_sensitive(app.busy.is_none());
                restore.connect_clicked(move |b| {
                    let Some(window) = b.root().and_downcast::<adw::ApplicationWindow>() else { return };
                    let operation = Operation::Restore { game: game_id.clone(), id, launch: LaunchSetup::Automatic };
                    let what = if DLL_OVERRIDES { "files and the launch setting go" } else { "files go" };
                    let body = format!(
                        "ANR's and OptiScaler's {what} back to that time. The current state is saved as a new \
                         recovery point first."
                    );
                    let accept = ("Restore", adw::ResponseAppearance::Destructive);
                    dialogs::confirm(&window, &sender, "Restore this recovery point?", &body, accept, operation);
                });
                row.add_suffix(&restore);
                row
            })
            .collect();
        children.push(group("Recovery points", &rows).upcast());
    }
    column(&children)
}

fn actions(app: &App, sender: &Sender, game: &Game, info: &Info) -> gtk::Widget {
    let bar = adw::WrapBox::builder().child_spacing(8).line_spacing(8).build();
    let id = || game.id.clone();
    let add = |button: gtk::Button, enabled: bool| {
        button.set_sensitive(enabled && app.busy.is_none());
        bar.append(&button);
    };
    if play::playable(game).is_some() {
        let game_id = id();
        let class = info.installed().then_some("suggested-action");
        add(send(sender, "Play", class, move || Msg::Run(Operation::Play { game: game_id.clone() })), true);
    }
    let game_id = id();
    if info.installed() {
        let label = if app.has_update(info) { "Update…" } else { "Reinstall…" };
        let class = app.has_update(info).then_some("suggested-action");
        add(send(sender, label, class, move || Msg::AskInstall(game_id.clone())), app.latest().is_some());
        let game_id = id();
        add(send(sender, "Verify", None, move || Msg::Run(Operation::Verify { game: game_id.clone() })), true);
        let (game_id, name, sender_remove) = (id(), game.name.clone(), sender.clone());
        let remove = gtk::Button::with_label("Remove…");
        remove.add_css_class("destructive-action");
        remove.connect_clicked(move |b| {
            let Some(window) = b.root().and_downcast::<adw::ApplicationWindow>() else { return };
            let body = if DLL_OVERRIDES {
                "The official uninstaller removes ANR, and its launch setting is taken out. Your other launch options \
                 stay. A recovery point is made first."
            } else {
                "The official uninstaller removes ANR. A recovery point is made first."
            };
            let operation = Operation::Remove { game: game_id.clone(), launch: LaunchSetup::Automatic };
            let accept = ("Remove", adw::ResponseAppearance::Destructive);
            dialogs::confirm(&window, &sender_remove, &format!("Remove ANR from {name}?"), body, accept, operation);
        });
        add(remove, true);
    } else {
        let ready = info.report.ready.state == State::Compatible && app.latest().is_some();
        let install = send(sender, "Install…", Some("suggested-action"), move || Msg::AskInstall(game_id.clone()));
        add(install, ready);
    }
    let name = game.name.clone();
    add(send(sender, "View logs", None, move || Msg::ShowLogs(Some(name.clone()))), true);
    if game.launchers.iter().any(|l| l.kind == LauncherKind::Manual) {
        let path = game.install_dir.clone();
        let forget = send(sender, "Remove from list", None, move || Msg::ForgetGame(path.clone()));
        add(forget, !info.installed());
    }
    bar.upcast()
}

fn executable_row(sender: &Sender, game: &Game) -> adw::ActionRow {
    let short = |path: &Path| path.strip_prefix(&game.install_dir).unwrap_or(path).display().to_string();
    let current = game.executable.as_deref().map_or("Not known".into(), short);
    let row = row("Executable", &current);
    if game.candidates.len() > 1 || (game.executable.is_none() && !game.candidates.is_empty()) {
        let names: Vec<_> = game.candidates.iter().map(|c| short(c)).collect();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        let popover = gtk::Popover::new();
        for (name, path) in names.iter().zip(&game.candidates) {
            let (sender, id, path, popover) = (sender.clone(), game.id.clone(), path.clone(), popover.clone());
            list.append(&button(name, Some("flat"), move || {
                popover.popdown();
                sender.input(Msg::SetExecutable(id.clone(), path.clone()));
            }));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(360)
            .child(&list)
            .build();
        popover.set_child(Some(&scroll));
        let choose = gtk::MenuButton::builder().label("Choose").popover(&popover).valign(gtk::Align::Center).build();
        row.add_suffix(&choose);
    }
    row
}

/// Opens a folder in the file manager.
fn open(path: &Path) {
    #[cfg(windows)]
    if path.is_dir() {
        // GTK asks for a program that opens folders, which Windows does not list.
        if let Err(e) = std::process::Command::new("explorer.exe").arg(path).spawn() {
            tracing::warn!("cannot open the folder: {e}");
        }
        return;
    }
    if let Some(data_dirs) = std::env::var_os("ANR_MANAGER_HOST_DATA_DIRS") {
        return open_from_appimage(path, &data_dirs);
    }
    let launcher = gtk::FileLauncher::new(Some(&gtk::gio::File::for_path(path)));
    launcher.launch(gtk::Window::NONE, gtk::gio::Cancellable::NONE, |result| {
        if let Err(e) = result {
            tracing::warn!("cannot open the folder: {e}");
        }
    });
}

/// Opens a folder from the AppImage, whose own environment (see `packaging/appimage/AppRun`) would
/// make the host's file manager load files that are not meant for it.
fn open_from_appimage(path: &Path, data_dirs: &std::ffi::OsStr) {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let context = display.app_launch_context();
    for var in [
        "GSK_RENDERER",
        "GDK_DISABLE",
        "GIO_MODULE_DIR",
        "GIO_LAUNCH_DESKTOP",
        "GDK_PIXBUF_MODULE_FILE",
        "ANR_MANAGER_HOST_DATA_DIRS",
    ] {
        context.unsetenv(var);
    }
    context.setenv("XDG_DATA_DIRS", data_dirs);
    if let Err(e) = gtk::gio::AppInfo::launch_default_for_uri(&gtk::gio::File::for_path(path).uri(), Some(&context)) {
        tracing::warn!("cannot open the folder: {e}");
    }
}

// Downloads

fn downloads(app: &App, sender: &Sender) -> gtk::Widget {
    let mut children = vec![group("Latest release", &[release_row(app, sender)]).upcast()];
    if let Some(release) = app.latest() {
        let rows: Vec<_> = [
            (Kind::Full, "With its own OptiScaler, for games without one"),
            (Kind::Addon, "For games that already have OptiScaler"),
        ]
        .into_iter()
        .filter_map(|(kind, about)| {
            let asset = release.package(kind)?;
            let verified = app.data.packages.contains(&asset.name);
            let state = if verified { "SHA-256 verified" } else { "Not downloaded" };
            let row = row(&format!("{kind} package"), &format!("{about}\n{}, {}", asset.name, megabytes(asset.size)));
            row.add_suffix(&pill(state, if verified { "good" } else { "plain" }));
            let label = if verified { "Verify again" } else { "Download" };
            let fetch = send(sender, label, None, move || Msg::Run(Operation::Fetch(kind)));
            fetch.set_sensitive(app.busy.is_none());
            row.add_suffix(&fetch);
            Some(row)
        })
        .collect();
        children.push(group("Packages", &rows).upcast());
        if let Some(text) = release.body.as_deref().filter(|t| !t.trim().is_empty()) {
            let label = gtk::Label::builder().label(text.trim()).wrap(true).xalign(0.0).selectable(true).build();
            let notes = adw::PreferencesGroup::new();
            notes.set_title("Release notes");
            notes.add(&label);
            children.push(notes.upcast());
        }
    }
    let folder = app.settings.downloads(&app.paths);
    let place = row("Download folder", &folder.display().to_string());
    place.add_suffix(&button("Open", None, move || open(&folder)));
    children.push(group("Storage", &[place]).upcast());
    column(&children)
}

// Logs

fn activity_row(activity: &Activity) -> adw::ActionRow {
    let detail = format!("{}\n{}", time(activity.time), activity.detail);
    let row = row(&format!("{}: {}", activity.operation, activity.game), &detail);
    row.add_suffix(&if activity.success { pill("Succeeded", "good") } else { pill("Failed", "bad") });
    row
}

fn logs(app: &App, sender: &Sender) -> gtk::Widget {
    let wanted = |a: &&Activity| app.log_filter.as_ref().is_none_or(|name| a.game == *name);
    let rows: Vec<_> = app.data.activities.iter().filter(wanted).map(activity_row).collect();
    let folder = app.paths.logs();
    let files = row("Log files", &format!("{}. They hold everything the official scripts printed", folder.display()));
    files.add_suffix(&button("Open", None, move || open(&folder)));
    let title = app.log_filter.as_ref().map_or("All games".into(), |name| format!("Operations on {name}"));
    let operations = if rows.is_empty() { group(&title, &[row("Nothing yet", "")]) } else { group(&title, &rows) };
    if app.log_filter.is_some() {
        operations.set_header_suffix(Some(&send(sender, "Show all", None, || Msg::ShowLogs(None))));
    }
    column(&[group("Files", &[files]).upcast(), operations.upcast()])
}

// Settings

/// Sends a changed copy of the settings.
fn save(sender: &Sender, redraw: bool, change: impl FnOnce(&mut Settings) + 'static) {
    sender.input(Msg::Change(Change(Box::new(change)), redraw));
}

/// An edit of the settings.
pub struct Change(pub Box<dyn FnOnce(&mut Settings)>);

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Change")
    }
}

fn switch(sender: &Sender, title: &str, subtitle: &str, active: bool, set: fn(&mut Settings, bool)) -> adw::ActionRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build();
    let sender = sender.clone();
    row.connect_active_notify(move |r| {
        let active = r.is_active();
        save(&sender, false, move |s| set(s, active));
    });
    row.upcast()
}

fn combo<T: Copy + PartialEq + 'static>(
    sender: &Sender,
    title: &str,
    subtitle: &str,
    choices: &'static [(&'static str, T)],
    current: T,
    set: fn(&mut Settings, T),
) -> adw::ActionRow {
    let names: Vec<_> = choices.iter().map(|c| c.0).collect();
    let row = adw::ComboRow::builder().title(title).subtitle(subtitle).build();
    row.set_model(Some(&gtk::StringList::new(&names)));
    row.set_selected(choices.iter().position(|c| c.1 == current).and_then(|i| u32::try_from(i).ok()).unwrap_or(0));
    let sender = sender.clone();
    row.connect_selected_notify(move |r| {
        if let Some((_, value)) = choices.get(r.selected() as usize) {
            save(&sender, false, move |s| set(s, *value));
        }
    });
    row.upcast()
}

fn folder_row(
    sender: &Sender,
    title: &str,
    current: &Path,
    changed: bool,
    set: fn(&mut Settings, Option<PathBuf>),
) -> adw::ActionRow {
    let row = row(title, &current.display().to_string());
    if changed {
        let sender = sender.clone();
        row.add_suffix(&button("Reset", None, move || save(&sender, true, move |s| set(s, None))));
    }
    row.add_suffix(&folder_button(sender, "Change…", move |s, path| set(s, Some(path))));
    row
}

fn folder_button(sender: &Sender, label: &str, set: impl Fn(&mut Settings, PathBuf) + Copy + 'static) -> gtk::Button {
    let choose = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    let sender = sender.clone();
    choose.connect_clicked(move |b| {
        let Some(window) = b.root().and_downcast::<adw::ApplicationWindow>() else { return };
        let sender = sender.clone();
        dialogs::choose(&window, "Choose a folder", move |path| save(&sender, true, move |s| set(s, path)));
    });
    choose
}

fn settings(app: &App, sender: &Sender) -> gtk::Widget {
    let s = &app.settings;
    let discovery = group(
        "Finding games",
        &[switch(
            sender,
            "Search at start",
            "Otherwise the last result is shown until you search again",
            s.auto_discovery,
            |s, v| s.auto_discovery = v,
        )],
    );
    for dir in &s.extra_steam_dirs {
        let row = row("Additional Steam folder", &dir.display().to_string());
        let (sender, dir) = (sender.clone(), dir.clone());
        let forget = button("Forget", None, move || {
            let dir = dir.clone();
            save(&sender, true, move |s| s.extra_steam_dirs.retain(|d| *d != dir));
        });
        row.add_suffix(&forget);
        discovery.add(&row);
    }
    let more = row("Steam in another place", "A Steam folder the app does not find by itself");
    more.add_suffix(&folder_button(sender, "Add…", |s, path| {
        if !s.extra_steam_dirs.contains(&path) {
            s.extra_steam_dirs.push(path);
        }
    }));
    discovery.add(&more);

    let releases = group(
        "Releases",
        &[
            switch(
                sender,
                "Check for updates at start",
                "Asks GitHub for the list of releases",
                s.check_updates,
                |s, v| {
                    s.check_updates = v;
                },
            ),
            combo(
                sender,
                "Channel",
                "Beta includes releases marked as pre-release",
                &[("Stable", Channel::Stable), ("Beta", Channel::Beta)],
                s.channel,
                |s, v| s.channel = v,
            ),
        ],
    );
    let storage = group(
        "Storage",
        &[
            folder_row(sender, "Downloads", &s.downloads(&app.paths), s.download_dir.is_some(), |s, v| {
                s.download_dir = v
            }),
            folder_row(sender, "Recovery points", &s.backups(&app.paths), s.backup_dir.is_some(), |s, v| {
                s.backup_dir = v
            }),
        ],
    );
    storage.set_description(Some(
        "Existing files are not moved. Recovery points in the old folder are not shown until you change it back",
    ));
    let look = group(
        "Application",
        &[
            combo(
                sender,
                "Appearance",
                "",
                &[("Like the system", Appearance::System), ("Light", Appearance::Light), ("Dark", Appearance::Dark)],
                s.appearance,
                |s, v| s.appearance = v,
            ),
            combo(
                sender,
                "Logging",
                "Takes effect at the next start",
                &[("Problems only", LogLevel::Warn), ("Normal", LogLevel::Info), ("Detailed", LogLevel::Debug)],
                s.log_level,
                |s, v| s.log_level = v,
            ),
        ],
    );
    column(&[discovery.upcast(), releases.upcast(), storage.upcast(), look.upcast()])
}
