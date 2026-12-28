//! Small helpers for building widgets.
use anr_core::compat::State;
use relm4::adw::prelude::*;
use relm4::{adw, gtk};

/// Style additions.
pub const CSS: &str = "
.pill { border-radius: 99px; padding: 2px 10px; font-size: 0.85em; font-weight: bold; }
.pill.good { background: alpha(@success_color, 0.18); color: @success_color; }
.pill.warn { background: alpha(@warning_color, 0.18); color: @warning_color; }
.pill.bad { background: alpha(@error_color, 0.18); color: @error_color; }
.pill.plain { background: alpha(currentColor, 0.1); }
.number { font-size: 2em; font-weight: 800; }
.cover { border-radius: 8px; background: alpha(currentColor, 0.08); }
.game { padding: 10px; }
";

/// A page with a scrolled, centred column.
pub fn column(children: &[gtk::Widget]) -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
    for (set, value) in [(gtk::Widget::set_margin_top as fn(&_, _), 24), (gtk::Widget::set_margin_bottom, 24)] {
        set(content.upcast_ref(), value);
    }
    content.set_margin_start(18);
    content.set_margin_end(18);
    children.iter().for_each(|c| content.append(c));
    let clamp = adw::Clamp::builder().maximum_size(900).child(&content).build();
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build()
        .upcast()
}

/// A titled group of rows.
pub fn group(title: &str, rows: &[adw::ActionRow]) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(title);
    rows.iter().for_each(|r| group.add(r));
    group
}

/// A row with plain text; nothing in it is treated as markup.
pub fn row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_subtitle_selectable(true);
    row
}

/// A small coloured label.
pub fn pill(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_css_classes(&["pill", class]);
    label.set_valign(gtk::Align::Center);
    label.set_halign(gtk::Align::Start);
    label
}

/// The label of a compatibility state.
pub fn state_pill(state: State) -> gtk::Label {
    let class = match state {
        State::Compatible | State::Installed => "good",
        State::Partial => "warn",
        State::Unsupported => "bad",
        State::Unknown => "plain",
    };
    pill(&state.to_string(), class)
}

/// A button that does something when clicked.
pub fn button(label: &str, class: Option<&str>, action: impl Fn() + 'static) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.set_valign(gtk::Align::Center);
    if let Some(class) = class {
        button.add_css_class(class);
    }
    button.connect_clicked(move |_| action());
    button
}

/// A page that only has a message.
pub fn message(icon: &str, title: &str, text: &str, child: Option<&gtk::Button>) -> gtk::Widget {
    let page = adw::StatusPage::builder().icon_name(icon).title(title).description(text).vexpand(true).build();
    if let Some(child) = child {
        child.set_halign(gtk::Align::Center);
        child.add_css_class("pill-button");
        page.set_child(Some(child));
    }
    page.upcast()
}

/// Local date and time.
pub fn time(time: chrono::DateTime<chrono::Utc>) -> String {
    time.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()
}

/// Bytes in MB.
pub fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}
