//! The window: its state, messages and background work.
use crate::pages::{self, Change, Page};
use crate::{dialogs, widgets};
use anr_core::backup::Backup;
use anr_core::compat::{self, Report};
use anr_core::discovery::{self, Library};
use anr_core::engine::{Engine, InstallOptions, LaunchSetup, Outcome, Progress};
use anr_core::gpu::{self, Gpu};
use anr_core::model::{Game, LauncherKind};
use anr_core::optiscaler::Detected;
use anr_core::package::Kind;
use anr_core::paths::Paths;
use anr_core::play::Watch;
use anr_core::releases::{self, DownloadProgress, Release, ReleaseClient};
use anr_core::settings::{Appearance, Settings};
use anr_core::state::{self, Activity, State};
use anr_core::{Error, Result};
use relm4::adw::prelude::*;
use relm4::{Component, ComponentParts, ComponentSender, adw, gtk};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

/// What the app knows about a game beyond its launcher entry.
#[derive(Debug, Clone)]
pub struct Info {
    /// Compatibility.
    pub report: Report,
    /// Installed ANR version, if known.
    pub version: Option<String>,
    /// Proton version to use instead, if the game's own one is known to crash with ANR.
    pub other_proton: Option<String>,
    /// Proton version that the game had before this app chose another; the inner `None` is Steam's own choice.
    pub old_proton: Option<Option<String>>,
    /// Launchers that do not load the installed ANR.
    pub not_loaded: Vec<String>,
    /// Whether this app installed it.
    pub managed: bool,
    /// Recovery points, newest first.
    pub points: Vec<Backup>,
}

impl Info {
    /// Whether ANR is installed.
    pub fn installed(&self) -> bool {
        matches!(self.report.detected, Some(Detected::Anr(_)))
    }
}

/// Everything read from disk in one go.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Games by all launchers.
    pub library: Library,
    /// Details by game id.
    pub info: HashMap<String, Info>,
    /// Graphics cards, best first.
    pub gpus: Vec<Gpu>,
    /// Past operations, newest first.
    pub activities: Vec<Activity>,
    /// File names of verified packages on disk.
    pub packages: Vec<String>,
}

/// Something that changes files.
#[derive(Debug, Clone)]
pub enum Operation {
    /// Install or update.
    Install { game: String, launch: LaunchSetup, proxy: Option<String> },
    /// Remove ANR.
    Remove { game: String, launch: LaunchSetup },
    /// Check the installation.
    Verify { game: String },
    /// Go back to a recovery point.
    Restore { game: String, id: Uuid, launch: LaunchSetup },
    /// Start the game and watch it.
    Play { game: String },
    /// Choose the Proton version of a Steam game; `None` is Steam's own choice.
    Proton { game: String, name: Option<String> },
    /// Download only.
    Fetch(Kind),
}

impl Operation {
    /// Name for headings.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Install { .. } => "Installation",
            Self::Remove { .. } => "Removal",
            Self::Verify { .. } => "Verification",
            Self::Restore { .. } => "Restoring",
            Self::Play { .. } => "Start",
            Self::Proton { .. } => "Choosing Proton",
            Self::Fetch(_) => "Download",
        }
    }

    fn game(&self) -> Option<&str> {
        match self {
            Self::Install { game, .. }
            | Self::Remove { game, .. }
            | Self::Verify { game }
            | Self::Play { game }
            | Self::Proton { game, .. }
            | Self::Restore { game, .. } => Some(game),
            Self::Fetch(_) => None,
        }
    }

    /// The same without touching launcher settings.
    pub fn by_hand(&self) -> Option<Self> {
        let mut copy = self.clone();
        match &mut copy {
            Self::Install { launch, .. } | Self::Remove { launch, .. } | Self::Restore { launch, .. } => {
                *launch = LaunchSetup::ByHand;
            }
            Self::Verify { .. } | Self::Play { .. } | Self::Proton { .. } | Self::Fetch(_) => return None,
        }
        Some(copy)
    }
}

/// The running operation.
#[derive(Debug, Clone)]
pub struct Busy {
    /// Game or package.
    pub title: String,
    /// Current step.
    pub step: String,
    /// Progress from 0 to 1, if it can be measured.
    pub fraction: Option<f64>,
}

/// What the user does.
#[derive(Debug)]
pub enum Msg {
    /// Opens a page.
    Show(Page),
    /// Opens the details of a game.
    Open(String),
    /// Opens the activity log, for one game or all.
    ShowLogs(Option<String>),
    /// Searches for games again.
    Scan,
    /// Asks for a folder to add.
    AddGame,
    /// Adds it.
    GameChosen(PathBuf),
    /// Forgets a game added by hand.
    ForgetGame(PathBuf),
    /// Sets the program that runs a game.
    SetExecutable(String, PathBuf),
    /// Asks before installing or updating.
    AskInstall(String),
    /// Starts an operation.
    Run(Operation),
    /// Closes Steam, then starts an operation.
    CloseSteamAndRun(Operation),
    /// Asks GitHub for releases.
    CheckReleases,
    /// Opens the games page with a filter.
    ShowGames(u32),
    /// Remembers the search text and filter of the games page.
    Filter(String, u32),
    /// Changes the settings. The flag redraws the page.
    Change(Change, bool),
}

/// What background work reports.
#[derive(Debug)]
pub enum Event {
    /// Operations cut off earlier were undone.
    Recovered(Result<Vec<String>>),
    /// Game data was read.
    Loaded(Box<Snapshot>),
    /// The release list arrived.
    Releases(Result<Vec<Release>>),
    /// An operation went on.
    Progress(Progress),
    /// An operation ended.
    Done(Operation, String, Result<Outcome>),
}

/// The application.
pub struct App {
    /// Directories.
    pub paths: Paths,
    /// Settings.
    pub settings: Settings,
    engine: Option<Arc<Engine>>,
    /// Data from disk.
    pub data: Snapshot,
    /// Whether games are being searched.
    pub scanning: bool,
    /// Published releases.
    pub releases: Vec<Release>,
    /// Why the list is not up to date.
    pub release_error: Option<String>,
    /// Running operation.
    pub busy: Option<Busy>,
    /// Visible page.
    pub page: Page,
    /// Game of the details page.
    pub selected: Option<String>,
    /// Game whose activities are shown.
    pub log_filter: Option<String>,
    /// Search text of the games page.
    pub search: RefCell<String>,
    /// Selected filter of the games page.
    pub filter: Cell<u32>,
    /// Loaded cover images.
    pub covers: RefCell<HashMap<PathBuf, Option<gtk::gdk::Texture>>>,
    redraw: Cell<bool>,
    /// Shared with the close button, which must not cut off an operation.
    working: std::rc::Rc<Cell<bool>>,
}

/// Parts of the window that change.
pub struct Widgets {
    list: gtk::ListBox,
    content: adw::Bin,
    title: adw::WindowTitle,
    back: gtk::Button,
    progress: gtk::Revealer,
    step: gtk::Label,
    bar: gtk::ProgressBar,
}

fn engine(paths: &Paths, settings: &Settings) -> Result<Arc<Engine>> {
    Ok(Arc::new(Engine::new(paths.clone(), settings.clone(), ReleaseClient::official()?)))
}

/// Reads everything the pages show. `scan` searches all launchers, otherwise the last result is used if there is one.
fn load(paths: &Paths, settings: &Settings, engine: Option<&Engine>, scan: bool) -> Snapshot {
    let mut problems = vec![];
    let cached = if scan { None } else { discovery::load_cache(paths) };
    let mut library = cached.unwrap_or_else(|| {
        let Some(engine) = engine else { return Library::default() };
        let library = discovery::discover(engine.adapters(), settings);
        problems.extend(discovery::save_cache(paths, &library).err().map(|e| e.to_string()));
        library
    });
    let state = State::load(paths).unwrap_or_else(|e| {
        problems.push(e.to_string());
        State::default()
    });
    let gpus = gpu::detect(paths);
    let describe = |game: &Game| {
        let mut report = compat::report(game, &gpus);
        let dir = game.exe_dir().unwrap_or_default();
        if engine.is_some_and(|e| e.damaged(&dir)) {
            report.mark_damaged();
        }
        let hash = match &report.detected {
            Some(Detected::Anr(anr)) => anr.provider_sha256.clone(),
            _ => None,
        };
        let not_loaded = match (&report.detected, engine) {
            (Some(Detected::Anr(anr)), Some(engine)) => engine.launch_problems(game, anr),
            _ => vec![],
        };
        let steam = game.launchers.iter().find(|e| e.kind == LauncherKind::Steam);
        let info = Info {
            not_loaded,
            other_proton: compat::crashing_proton(game).and(engine).and_then(Engine::other_proton),
            old_proton: steam.and_then(|e| state.protons.get(&e.app_id)).cloned(),
            version: hash.and_then(|h| state.version(&dir, Some(&h)).map(Into::into)),
            managed: state.installs.contains_key(&dir),
            points: engine.map(|e| e.recovery_points(game)).unwrap_or_default(),
            report,
        };
        (game.id.clone(), info)
    };
    let info = library.games.iter().map(describe).collect();
    let activities = state::activities(paths, 300).unwrap_or_else(|e| {
        problems.push(e.to_string());
        vec![]
    });
    let downloads = settings.downloads(paths);
    let packages = state.packages.into_keys().filter(|name| downloads.join(name).is_file()).collect();
    library.warnings.extend(problems);
    Snapshot { library, info, gpus, activities, packages }
}

impl App {
    /// A game by its id.
    pub fn game(&self, id: &str) -> Option<&Game> {
        self.data.library.games.iter().find(|g| g.id == id)
    }

    /// Newest release of the chosen channel.
    pub fn latest(&self) -> Option<&Release> {
        releases::latest(&self.releases, self.settings.channel)
    }

    /// Whether a newer version than the installed one exists.
    pub fn has_update(&self, info: &Info) -> bool {
        info.installed()
            && self.latest().is_some_and(|l| releases::is_update(&self.releases, l, info.version.as_deref()))
    }

    fn reload(&mut self, sender: &ComponentSender<Self>, scan: bool) {
        self.scanning |= scan;
        self.redraw.set(true);
        let (paths, settings, engine) = (self.paths.clone(), self.settings.clone(), self.engine.clone());
        sender.spawn_oneshot_command(move || Event::Loaded(Box::new(load(&paths, &settings, engine.as_deref(), scan))));
    }

    fn check_releases(&self, sender: &ComponentSender<Self>, refresh: bool) {
        if let Some(engine) = self.engine.clone() {
            sender.oneshot_command(async move { Event::Releases(engine.releases(refresh).await) });
        }
    }

    fn run(
        &mut self,
        operation: Operation,
        close_steam: bool,
        sender: &ComponentSender<Self>,
        window: &adw::ApplicationWindow,
    ) {
        let Some(engine) = self.engine.clone().filter(|_| self.busy.is_none()) else { return };
        let game = operation.game().and_then(|id| self.game(id)).cloned();
        let release = self.latest().cloned();
        let title = match (&operation, &game) {
            (Operation::Fetch(kind), _) => format!("{kind} package"),
            (_, Some(game)) => game.name.clone(),
            // The list was read again and the game is gone.
            (_, None) => return,
        };
        if release.is_none() && matches!(operation, Operation::Install { .. } | Operation::Fetch(_)) {
            let reason = self.release_error.as_deref().unwrap_or("The list of releases has not arrived yet.");
            return dialogs::inform(window, "No release available", reason);
        }
        self.busy = Some(Busy { title: title.clone(), step: format!("{} started", operation.name()), fraction: None });
        self.redraw.set(true);
        sender.command(move |out, _shutdown| async move {
            let progress_out = out.clone();
            let progress = move |p| {
                // Fails only when the window is gone.
                let _ = progress_out.send(Event::Progress(p));
            };
            let closed = match &game {
                Some(game) if close_steam => engine.close_steam(game, &progress).await,
                _ => Ok(()),
            };
            let result = match closed {
                Ok(()) => perform(&engine, &operation, game.as_ref(), release.as_ref(), &progress).await,
                Err(e) => Err(e),
            };
            let _ = out.send(Event::Done(operation, title, result));
        });
    }
}

async fn perform(
    engine: &Engine,
    operation: &Operation,
    game: Option<&Game>,
    release: Option<&Release>,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<Outcome> {
    let missing = || Error::Refused("the game or release is not available".into());
    match operation {
        Operation::Install { launch, proxy, .. } => {
            let options = InstallOptions { launch: *launch, proxy: proxy.clone() };
            engine.install(game.ok_or_else(missing)?, release.ok_or_else(missing)?, &options, progress).await
        }
        Operation::Remove { launch, .. } => engine.remove(game.ok_or_else(missing)?, *launch, progress).await,
        Operation::Verify { .. } => {
            let problems = engine.verify(game.ok_or_else(missing)?)?;
            let summary = if problems.is_empty() { "The installation is intact" } else { "Problems were found" };
            Ok(Outcome { summary: summary.into(), notes: problems })
        }
        Operation::Restore { id, launch, .. } => engine.restore(game.ok_or_else(missing)?, *id, *launch),
        Operation::Play { .. } => engine.play(game.ok_or_else(missing)?, Watch::default(), progress).await,
        Operation::Proton { name, .. } => engine.choose_proton(game.ok_or_else(missing)?, name.as_deref()),
        Operation::Fetch(kind) => {
            engine.fetch(release.ok_or_else(missing)?, *kind, progress).await?;
            Ok(Outcome { summary: "The package was downloaded and its checksum is correct".into(), notes: vec![] })
        }
    }
}

fn apply_appearance(appearance: Appearance) {
    adw::StyleManager::default().set_color_scheme(match appearance {
        Appearance::System => adw::ColorScheme::Default,
        Appearance::Light => adw::ColorScheme::ForceLight,
        Appearance::Dark => adw::ColorScheme::ForceDark,
    });
}

impl Component for App {
    type CommandOutput = Event;
    type Input = Msg;
    type Output = ();
    type Init = (Paths, Settings, Option<String>);
    type Root = adw::ApplicationWindow;
    type Widgets = Widgets;

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("anr_bin")
            .icon_name(crate::APP_ID)
            .default_width(1100)
            .default_height(760)
            .width_request(360)
            .height_request(400)
            .build()
    }

    fn init(init: Self::Init, root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let (paths, settings, problem) = init;
        apply_appearance(settings.appearance);
        let engine = engine(&paths, &settings);
        if let Some(text) = problem.or_else(|| engine.as_ref().err().map(|e| e.to_string())) {
            dialogs::inform(&root, "The settings could not be read", &text);
        }
        let model = Self {
            paths,
            settings,
            engine: engine.ok(),
            data: Snapshot::default(),
            scanning: true,
            releases: vec![],
            release_error: None,
            busy: None,
            page: Page::Dashboard,
            selected: None,
            log_filter: None,
            search: RefCell::default(),
            filter: Cell::new(0),
            covers: RefCell::default(),
            redraw: Cell::new(true),
            working: std::rc::Rc::default(),
        };
        let working = model.working.clone();
        root.connect_close_request(move |window| {
            if working.get() {
                dialogs::inform(
                    window,
                    "An operation is in progress",
                    "Wait until it has finished, then close the app.",
                );
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });

        let list = gtk::ListBox::new();
        list.add_css_class("navigation-sidebar");
        for page in Page::MENU {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            line.append(&gtk::Image::from_icon_name(page.icon()));
            line.append(&gtk::Label::new(Some(page.title())));
            list.append(&line);
        }
        let sidebar = adw::ToolbarView::new();
        sidebar.add_top_bar(&adw::HeaderBar::new());
        sidebar.set_content(Some(&list));

        let title = adw::WindowTitle::new("", "");
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some("Back to My Games"));
        let back_sender = sender.clone();
        back.connect_clicked(move |_| back_sender.input(Msg::Show(Page::Games)));
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&back);
        let content = adw::Bin::new();
        let step = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let bar = gtk::ProgressBar::new();
        let status = gtk::Box::new(gtk::Orientation::Vertical, 6);
        status.add_css_class("toolbar");
        status.append(&step);
        status.append(&bar);
        let progress = gtk::Revealer::builder().child(&status).build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&content));
        view.add_bottom_bar(&progress);

        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&adw::NavigationPage::new(&sidebar, "anr_bin")));
        split.set_content(Some(&adw::NavigationPage::new(&view, "Content")));
        split.set_min_sidebar_width(200.0);
        split.set_max_sidebar_width(240.0);
        root.set_content(Some(&split));
        let narrow = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            640.0,
            adw::LengthUnit::Sp,
        );
        let breakpoint = adw::Breakpoint::new(narrow);
        breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
        root.add_breakpoint(breakpoint);

        let row_sender = sender.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(page) = usize::try_from(row.index()).ok().and_then(|i| Page::MENU.get(i)) {
                row_sender.input(Msg::Show(*page));
            }
            split.set_show_content(true);
        });

        // First undo what was cut off, then read the state.
        if let Some(engine) = model.engine.clone() {
            sender.spawn_oneshot_command(move || Event::Recovered(engine.recover()));
        }
        if model.settings.check_updates {
            model.check_releases(&sender, false);
        }
        let mut widgets = Widgets { list, content, title, back, progress, step, bar };
        model.update_view(&mut widgets, sender);
        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Msg, sender: ComponentSender<Self>, window: &Self::Root) {
        match message {
            Msg::Show(page) => {
                self.page = page;
                self.log_filter = None;
                self.redraw.set(true);
            }
            Msg::Open(id) => {
                self.selected = Some(id);
                self.page = Page::Details;
                self.redraw.set(true);
            }
            Msg::ShowLogs(game) => {
                self.log_filter = game;
                self.page = Page::Logs;
                self.redraw.set(true);
            }
            Msg::Scan => self.reload(&sender, true),
            Msg::AddGame => {
                let sender = sender.clone();
                dialogs::choose(window, "Choose the folder of the game", move |path| {
                    sender.input(Msg::GameChosen(path));
                });
            }
            Msg::GameChosen(path) => match discovery::check_manual(path) {
                Ok(game) => {
                    let mut settings = self.settings.clone();
                    settings.manual_games.retain(|g| g.path != game.path);
                    settings.manual_games.push(game);
                    self.save(settings, &sender, window);
                    self.reload(&sender, true);
                }
                Err(e) => dialogs::inform(window, "This folder cannot be added", &e.to_string()),
            },
            Msg::ForgetGame(path) => {
                let mut settings = self.settings.clone();
                settings
                    .manual_games
                    .retain(|g| anr_core::platform::canonicalize(&g.path).unwrap_or_else(|_| g.path.clone()) != path);
                self.save(settings, &sender, window);
                self.page = Page::Games;
                self.reload(&sender, true);
            }
            Msg::SetExecutable(game, path) => {
                let mut settings = self.settings.clone();
                settings.executables.insert(game, path);
                self.save(settings, &sender, window);
                self.reload(&sender, true);
            }
            Msg::AskInstall(id) => {
                let info = self.data.info.get(&id);
                let (Some(game), Some(info), Some(release)) = (self.game(&id), info, self.latest()) else {
                    let reason = self.release_error.as_deref().unwrap_or("The list of releases has not arrived yet.");
                    return dialogs::inform(window, "No release available", reason);
                };
                let version = release.version();
                if info.installed() {
                    let old = info.version.as_deref().unwrap_or("an unknown version");
                    let proxy = match &info.report.detected {
                        Some(Detected::Anr(anr)) => anr.proxy.as_deref(),
                        _ => None,
                    };
                    dialogs::update(window, &sender, game, self.has_update(info), (old, version), proxy);
                } else if let Some(kind) = info.report.package {
                    dialogs::install(window, &sender, game, kind, version, &info.report.limitations);
                }
            }
            Msg::Run(operation) => self.run(operation, false, &sender, window),
            Msg::CloseSteamAndRun(operation) => self.run(operation, true, &sender, window),
            Msg::CheckReleases => {
                self.release_error = None;
                self.check_releases(&sender, true);
            }
            Msg::ShowGames(filter) => {
                self.filter.set(filter);
                self.search.borrow_mut().clear();
                self.page = Page::Games;
                self.redraw.set(true);
            }
            Msg::Filter(text, filter) => {
                *self.search.borrow_mut() = text;
                self.filter.set(filter);
            }
            Msg::Change(change, redraw) => {
                let mut settings = self.settings.clone();
                change.0(&mut settings);
                self.save(settings, &sender, window);
                self.redraw.set(redraw || self.redraw.get());
            }
        }
    }

    fn update_cmd(&mut self, event: Event, sender: ComponentSender<Self>, window: &Self::Root) {
        match event {
            Event::Recovered(result) => {
                match result {
                    Ok(messages) if messages.is_empty() => {}
                    Ok(messages) => {
                        dialogs::inform(window, "An interrupted operation was handled", &messages.join("\n\n"))
                    }
                    Err(e) => dialogs::inform(window, "An interrupted operation could not be undone", &e.to_string()),
                }
                self.reload(&sender, self.settings.auto_discovery);
            }
            Event::Loaded(data) => {
                self.scanning = false;
                self.data = *data;
                self.redraw.set(true);
            }
            Event::Releases(result) => {
                match result {
                    Ok(releases) => (self.releases, self.release_error) = (releases, None),
                    Err(e) => self.release_error = Some(e.to_string()),
                }
                self.redraw.set(true);
            }
            Event::Progress(progress) => {
                if let Some(busy) = &mut self.busy {
                    (busy.step, busy.fraction) = match progress {
                        Progress::Step(step) => (step.into(), None),
                        Progress::Download(name, DownloadProgress::Receiving(done, total)) => (
                            format!(
                                "Downloading {name}: {} of {}",
                                widgets::megabytes(done),
                                widgets::megabytes(total)
                            ),
                            Some(done as f64 / total.max(1) as f64),
                        ),
                        Progress::Download(name, DownloadProgress::Verifying) => {
                            (format!("Verifying the checksum of {name}"), None)
                        }
                        Progress::Download(name, DownloadProgress::Cached) => {
                            (format!("{name} was already downloaded and verified"), Some(1.0))
                        }
                    };
                }
            }
            Event::Done(operation, title, result) => {
                self.busy = None;
                match &result {
                    Ok(outcome) => dialogs::success(window, &title, outcome),
                    Err(e) => dialogs::failure(window, &sender, &operation, e),
                }
                // Which Proton version a game uses is read in the search.
                self.reload(&sender, matches!(operation, Operation::Proton { .. }));
            }
        }
    }

    fn update_view(&self, widgets: &mut Widgets, sender: ComponentSender<Self>) {
        if self.redraw.replace(false) {
            widgets.content.set_child(Some(&pages::view(self, &sender)));
            let details = self.selected.as_deref().filter(|_| self.page == Page::Details).and_then(|id| self.game(id));
            widgets.title.set_title(details.map_or(self.page.title(), |g| &g.name));
            widgets.title.set_subtitle(if self.scanning { "Searching for games…" } else { "" });
            widgets.list.select_row(widgets.list.row_at_index(self.page.index()).as_ref());
            widgets.back.set_visible(self.page == Page::Details);
        }
        self.working.set(self.busy.is_some());
        widgets.progress.set_reveal_child(self.busy.is_some());
        if let Some(busy) = &self.busy {
            widgets.step.set_label(&format!("{}: {}", busy.title, busy.step));
            match busy.fraction {
                Some(fraction) => widgets.bar.set_fraction(fraction),
                None => widgets.bar.pulse(),
            }
        }
    }
}

impl App {
    fn save(&mut self, settings: Settings, sender: &ComponentSender<Self>, window: &adw::ApplicationWindow) {
        if let Err(e) = settings.save(&self.paths) {
            return dialogs::inform(window, "The settings could not be saved", &e.to_string());
        }
        apply_appearance(settings.appearance);
        let rescan = settings.extra_steam_dirs != self.settings.extra_steam_dirs;
        self.settings = settings;
        match engine(&self.paths, &self.settings) {
            Ok(engine) => self.engine = Some(engine),
            Err(e) => dialogs::inform(window, "The settings cannot be used", &e.to_string()),
        }
        if rescan {
            self.reload(sender, true);
        }
    }
}
