//! Questions and results.
use crate::app::{App, Msg, Operation};
use anr_core::Error;
use anr_core::engine::{LaunchSetup, Outcome};
use anr_core::model::Game;
use anr_core::optiscaler::PROXIES;
use anr_core::package::Kind;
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
        Kind::Full => "The Full package brings its own OptiScaler and adds a launch option to the game.",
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
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.set_halign(gtk::Align::Center);
        let label = gtk::Label::with_mnemonic("_Load as");
        label.set_mnemonic_widget(Some(&names));
        label.set_tooltip_text(Some("Choose another name if a mod already uses the automatic one"));
        line.append(&label);
        line.append(&names);
        dialog.set_extra_child(Some(&line));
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
    if let (Error::LauncherRunning(_) | Error::ConfigUnsupported(_), Some(by_hand)) = (error, operation.by_hand()) {
        dialog.set_heading(Some("The launcher's settings cannot be changed now"));
        dialog.add_response("by-hand", "Set it by hand");
        let sender_hand = sender.clone();
        dialog.connect_response(Some("by-hand"), move |_, _| sender_hand.input(Msg::Run(by_hand.clone())));
        dialog.add_response("retry", "Try again");
        dialog.set_response_appearance("retry", adw::ResponseAppearance::Suggested);
        let (sender, operation) = (sender.clone(), operation.clone());
        dialog.connect_response(Some("retry"), move |_, _| sender.input(Msg::Run(operation.clone())));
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
