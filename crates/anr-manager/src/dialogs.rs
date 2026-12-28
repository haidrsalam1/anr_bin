//! Questions and results.
use crate::app::{App, Msg, Operation};
use anr_core::Error;
use anr_core::engine::{LaunchSetup, Outcome};
use anr_core::model::{Game, LauncherKind};
use anr_core::optiscaler::PROXIES;
use anr_core::package::Kind;
use anr_core::platform::DLL_OVERRIDES;
use relm4::adw::prelude::*;
use relm4::{ComponentSender, adw, gtk};

fn dialog(heading: &str, body: &str) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.set_prefer_wide_layout(true);
    dialog
}

/// Shows a message with one button.
pub fn inform(window: &adw::ApplicationWindow, heading: &str, body: &str) {
    let dialog = dialog(heading, body);
    dialog.add_response("close", "Close");
    dialog.present(Some(window));
}

/// Asks before `operation` starts.
pub fn confirm(
    window: &adw::ApplicationWindow,
    sender: &ComponentSender<App>,
    heading: &str,
    body: &str,
    accept: (&str, adw::ResponseAppearance),
    operation: Operation,
) {
    let dialog = dialog(heading, body);
    dialog.add_responses(&[("cancel", "Cancel"), ("accept", accept.0)]);
    dialog.set_response_appearance("accept", accept.1);
    dialog.set_close_response("cancel");
    let sender = sender.clone();
    dialog.connect_response(Some("accept"), move |_, _| sender.input(Msg::Run(operation.clone())));
    dialog.present(Some(window));
}

/// Asks before installing, with the name OptiScaler is loaded as.
pub fn install(
    window: &adw::ApplicationWindow,
    sender: &ComponentSender<App>,
    game: &Game,
    kind: Kind,
    version: &str,
    limitations: &[String],
) {
    let about = match kind {
        Kind::Full if DLL_OVERRIDES => {
            "The Full package brings its own OptiScaler and adds a launch option to the game."
        }
        Kind::Full => "The Full package brings its own OptiScaler.",
        Kind::Addon => "The Addon package adds ANR to the OptiScaler you already have, which is kept.",
    };
    let folder = game.exe_dir().unwrap_or_default();
    let mut body = format!("{about} A recovery point is made first.\n\nFolder: {}", folder.display());
    for limitation in limitations {
        body += &format!("\n\n• {limitation}");
    }
    let dialog = dialog(&format!("Install ANR FG {version} in {}?", game.name), &body);
    let names = gtk::DropDown::from_strings(&["Automatic", PROXIES[0], PROXIES[1], PROXIES[2]]);
    if kind == Kind::Full {
        dialog.set_extra_child(Some(&load_as(&names)));
    }
    dialog.add_responses(&[("cancel", "Cancel"), ("accept", "Install")]);
    dialog.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    let (sender, id) = (sender.clone(), game.id.clone());
    dialog.connect_response(Some("accept"), move |_, _| {
        let proxy = (names.selected() as usize).checked_sub(1).map(|i| PROXIES[i].to_owned());
        sender.input(Msg::Run(Operation::Install { game: id.clone(), launch: LaunchSetup::Automatic, proxy }));
    });
    dialog.present(Some(window));
}

/// Asks before updating or reinstalling. `proxy` is the name OptiScaler is loaded as now, for the Full package.
pub fn update(
    window: &adw::ApplicationWindow,
    sender: &ComponentSender<App>,
    game: &Game,
    newer: bool,
    (old, new): (&str, &str),
    proxy: Option<&str>,
) {
    let mut body = if newer { format!("From {old} to {new}.") } else { format!("Installs {new} again.") };
    body += " A recovery point is made first.";
    if proxy.is_some() {
        body += " The Full package replaces OptiScaler.ini with its own; your copy stays in the recovery point.\n\n\
                 If the game no longer starts, choose another name under \"Load as\".";
    }
    let verb = if newer { "Update" } else { "Reinstall" };
    let dialog = dialog(&format!("{verb} ANR in {}?", game.name), &body);
    let others: Vec<_> = PROXIES.into_iter().filter(|p| Some(*p) != proxy).collect();
    let keep = format!("Keep {}", proxy.unwrap_or_default());
    let mut labels = vec![keep.as_str()];
    labels.extend(&others);
    let names = gtk::DropDown::from_strings(&labels);
    if proxy.is_some() {
        dialog.set_extra_child(Some(&load_as(&names)));
    }
    dialog.add_responses(&[("cancel", "Cancel"), ("accept", verb)]);
    dialog.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    let (sender, id) = (sender.clone(), game.id.clone());
    dialog.connect_response(Some("accept"), move |_, _| {
        let proxy = (names.selected() as usize).checked_sub(1).and_then(|i| others.get(i)).map(|p| (*p).to_owned());
        sender.input(Msg::Run(Operation::Install { game: id.clone(), launch: LaunchSetup::Automatic, proxy }));
    });
    dialog.present(Some(window));
}

fn load_as(names: &gtk::DropDown) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    line.set_halign(gtk::Align::Center);
    let label = gtk::Label::with_mnemonic("_Load as");
    label.set_mnemonic_widget(Some(names));
    label.set_tooltip_text(Some("Choose another name if a mod already uses this one, or if the game does not start"));
    line.append(&label);
    line.append(names);
    line
}

/// Shows the result of a finished operation.
pub fn success(window: &adw::ApplicationWindow, game: &str, outcome: &Outcome) {
    let notes: Vec<_> = outcome.notes.iter().map(|n| format!("• {n}")).collect();
    let dialog = dialog(&outcome.summary, &format!("{game}\n\n{}", notes.join("\n\n")));
    dialog.add_response("close", "Close");
    if let Some(line) = outcome.notes.iter().find_map(|n| n.split_once(", set: ").map(|(_, line)| line.to_owned())) {
        dialog.add_response("copy", "Copy launch setting");
        let window = window.clone();
        dialog.connect_response(Some("copy"), move |_, _| window.clipboard().set_text(&line));
    }
    dialog.present(Some(window));
}

/// Shows a failure. If a launcher is in the way, offers to go on.
pub fn failure(window: &adw::ApplicationWindow, sender: &ComponentSender<App>, operation: &Operation, error: &Error) {
    let heading = format!("{} failed", operation.name());
    let undone = match error {
        Error::Installer { .. } | Error::Verification(_) => "\n\nEverything was put back as it was before.",
        _ => "",
    };
    let dialog = dialog(&heading, &format!("{error}{undone}"));
    dialog.add_response("close", "Close");
    if let (Error::LauncherRunning(LauncherKind::Steam), Operation::Proton { .. }) = (error, operation) {
        dialog.set_heading(Some("Steam has to be closed first"));
        dialog.set_body(
            "Steam is running and would overwrite its settings, so nothing was changed yet. Closing it stops downloads.",
        );
        dialog.set_response_label("close", "Cancel");
        dialog.add_response("go-on", "Close Steam and continue");
        dialog.set_response_appearance("go-on", adw::ResponseAppearance::Suggested);
        let (sender, operation) = (sender.clone(), operation.clone());
        dialog.connect_response(Some("go-on"), move |_, _| {
            sender.input(Msg::CloseSteamAndRun(operation.clone()));
        });
    } else if let (Error::CrashingProton { replacement: Some(name), .. }, Operation::Play { game }) = (error, operation)
    {
        dialog.add_response("proton", &format!("Use {name}"));
        dialog.set_response_appearance("proton", adw::ResponseAppearance::Suggested);
        let (sender, operation) = (sender.clone(), Operation::Proton { game: game.clone(), name: Some(name.clone()) });
        dialog.connect_response(Some("proton"), move |_, _| sender.input(Msg::Run(operation.clone())));
    } else if let (Error::LauncherRunning(_) | Error::ConfigUnsupported(_), Some(by_hand)) =
        (error, operation.by_hand())
    {
        dialog.set_heading(Some("The launcher's settings cannot be changed now"));
        let steam = matches!(error, Error::LauncherRunning(LauncherKind::Steam));
        // Files can be removed at any time: a launch setting without them does nothing.
        let removal = matches!(operation, Operation::Remove { .. });
        if steam {
            dialog.set_body(&format!(
                "Steam is running and would overwrite its settings, so nothing was changed yet.\n\n\
                 Close Steam and continue: closes Steam properly and goes on. Downloads stop; start Steam again \
                 afterwards.\n\n{}",
                if removal {
                    "Remove only the files: Steam stays open. The launch option stays too, but does no harm."
                } else {
                    "Set it by hand: Steam stays open and you enter the launch option yourself."
                }
            ));
        }
        dialog.set_response_label("close", "Cancel");
        dialog.add_response("by-hand", if removal { "Remove only the files" } else { "Set it by hand" });
        let sender_hand = sender.clone();
        dialog.connect_response(Some("by-hand"), move |_, _| sender_hand.input(Msg::Run(by_hand.clone())));
        dialog.add_response("go-on", if steam { "Close Steam and continue" } else { "Try again" });
        dialog.set_response_appearance("go-on", adw::ResponseAppearance::Suggested);
        let (sender, operation) = (sender.clone(), operation.clone());
        dialog.connect_response(Some("go-on"), move |_, _| {
            let operation = operation.clone();
            sender.input(if steam { Msg::CloseSteamAndRun(operation) } else { Msg::Run(operation) });
        });
    } else {
        dialog.add_response("logs", "Show activity");
        let sender = sender.clone();
        dialog.connect_response(Some("logs"), move |_, _| sender.input(Msg::ShowLogs(None)));
    }
    dialog.present(Some(window));
}

/// Lets the user pick a folder.
pub fn choose(window: &adw::ApplicationWindow, title: &str, done: impl FnOnce(std::path::PathBuf) + 'static) {
    let dialog = gtk::FileDialog::builder().title(title).build();
    dialog.select_folder(Some(window), gtk::gio::Cancellable::NONE, move |result| match result {
        Ok(file) => {
            if let Some(path) = file.path() {
                done(path);
            }
        }
        // Closing the dialog is reported as an error, too.
        Err(e) => tracing::debug!("no folder chosen: {e}"),
    });
}
