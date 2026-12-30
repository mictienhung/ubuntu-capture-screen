pub mod canvas;
mod editor;
mod frame;
pub mod history;
pub mod picker;
mod shortcut;
mod status_bar;
mod style_bar;
mod toast;
pub mod window;

use crate::export;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use std::path::{Path, PathBuf};

const LOCAL_ONLY: &str = "Images can only be saved to a folder on this computer";

/// Add rules for our own widgets on top of the theme.
fn add_css(css: &str) {
    if let Some(display) = gtk4::gdk::Display::default() {
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(css);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn text_button(label: &str, tip: &str) -> gtk4::Button {
    gtk4::Button::builder()
        .label(label)
        .tooltip_text(tip)
        .build()
}

fn icon_button(name: &str, tip: &str) -> gtk4::Button {
    gtk4::Button::builder()
        .icon_name(name)
        .tooltip_text(tip)
        .focus_on_click(false)
        .build()
}

/// A line of controls with some room around it.
fn bar(spacing: i32, above: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .spacing(spacing)
        .margin_top(above)
        .margin_bottom(above)
        .margin_start(8)
        .margin_end(8)
        .build()
}

/// An entry of a menu and what it does.
type Entry<'a> = (&'a str, Box<dyn Fn()>);

/// Open a menu at a point of `parent`, as after a right click there.
fn show_menu(parent: &impl IsA<gtk4::Widget>, x: f64, y: f64, entries: Vec<Entry>) {
    let menu = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    for (i, (label, run)) in entries.into_iter().enumerate() {
        let action = gio::SimpleAction::new(&i.to_string(), None);
        action.connect_activate(move |_, _| run());
        actions.add_action(&action);
        menu.append(Some(label), Some(&format!("menu.{i}")));
    }
    let popover = gtk4::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("menu", Some(&actions));
    popover.set_has_arrow(false);
    popover.set_halign(gtk4::Align::Start);
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.connect_closed(|popover| {
        // It is still in use during this signal, and its action comes after it.
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}

/// Hide a window so that it can be shown again. GTK never forgets a press of
/// the minimize button and would minimize the window whenever it comes back.
fn hide(window: &gtk4::ApplicationWindow) {
    window.set_visible(false);
    window.unminimize();
}

/// For messages, where a whole path would hide what matters.
fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into()
}

/// Ask where to save an image, starting in `folder`. None when the dialog was
/// closed.
async fn ask_save_path(
    parent: &gtk4::ApplicationWindow,
    folder: &Path,
) -> Option<Result<PathBuf, &'static str>> {
    let dialog = gtk4::FileDialog::builder()
        .title("Save as")
        .initial_name(export::default_name())
        .build();
    if folder.is_dir() {
        dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
    }
    let file = dialog.save_future(Some(parent)).await.ok()?;
    Some(file.path().ok_or(LOCAL_ONLY))
}
