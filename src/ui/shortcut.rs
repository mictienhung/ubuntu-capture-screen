//! A key of its own for capturing an area, which works in every app. GNOME
//! keeps it among the custom shortcuts in Settings → Keyboard.

use gtk4::gdk::{Key, ModifierType};
use gtk4::gio;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const LIST: &str = "custom-keybindings";
/// Our entry in that list.
const OURS: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/capture-screen/";
const SUGGESTION: &str = "<Shift><Super>s";

/// Where GNOME and Ubuntu keep the shortcuts that ours must not collide with.
const TAKEN: [&str; 7] = [
    MEDIA_KEYS,
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.shell.extensions.dash-to-dock",
    "org.gnome.shell.extensions.tiling-assistant",
];

type Combination = (Key, ModifierType);

/// Let the user choose the keys. `done` gets a message once they are changed,
/// or what went wrong.
pub fn choose(
    parent: &impl IsA<gtk4::Window>,
    done: impl Fn(Result<String, String>) + Clone + 'static,
) {
    let window = gtk4::Window::builder()
        .title("Capture shortcut")
        .transient_for(parent)
        .modal(true)
        .resizable(false)
        .build();
    let old = current();

    let text = gtk4::Label::new(Some(
        "Press the keys that should capture an area in any app",
    ));
    let shortcut = gtk4::ShortcutLabel::new("");
    shortcut.set_halign(gtk4::Align::Center);
    let note = gtk4::Label::builder()
        .wrap(true)
        .max_width_chars(44)
        .justify(gtk4::Justification::Center)
        .build();
    let remove = gtk4::Button::with_label("Remove");
    remove.set_visible(old.is_some());
    let cancel = gtk4::Button::builder()
        .label("Cancel")
        .hexpand(true)
        .halign(gtk4::Align::End)
        .build();
    let set = gtk4::Button::with_label("Set shortcut");
    set.add_css_class("suggested-action");
    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.append(&remove);
    buttons.append(&cancel);
    buttons.append(&set);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 18);
    content.set_margin_top(24);
    content.set_margin_bottom(18);
    content.set_margin_start(24);
    content.set_margin_end(24);
    content.append(&text);
    content.append(&shortcut);
    content.append(&note);
    content.append(&buttons);
    window.set_child(Some(&content));

    let chosen: Rc<RefCell<String>> = Rc::default();
    let show = {
        let (chosen, set, old) = (chosen.clone(), set.clone(), old.clone());
        move |keys: Combination| {
            let name = gtk4::accelerator_name(keys.0, keys.1);
            shortcut.set_accelerator(&name);
            let problem = if !is_usable(keys) {
                Some("Add Ctrl, Alt or Super".to_owned())
            } else {
                taken_by(keys).map(|owner| format!("Already used: {owner}"))
            };
            set.set_sensitive(problem.is_none());
            note.set_text(match &problem {
                Some(problem) => problem,
                None if old.as_deref().and_then(parse) == Some(keys) => "This is the current one",
                None => "These keys are free",
            });
            *chosen.borrow_mut() = name.into();
        }
    };
    if let Some(keys) = parse(old.as_deref().unwrap_or(SUGGESTION)) {
        show(keys);
    }

    let keys = gtk4::EventControllerKey::new();
    // Before the buttons, which would take Space and Enter for a click.
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let target = window.downgrade();
    keys.connect_key_pressed(move |controller, key, code, state| {
        let state = state & gtk4::accelerator_get_default_mod_mask();
        let plain = (state - ModifierType::SHIFT_MASK).is_empty();
        match key {
            Key::Escape if plain => {
                if let Some(window) = target.upgrade() {
                    window.close();
                }
                return Propagation::Stop;
            }
            Key::Tab | Key::ISO_Left_Tab | Key::Return | Key::KP_Enter | Key::space if plain => {
                return Propagation::Proceed;
            }
            _ => {}
        }
        // The key itself, not what Shift makes of it: Shift+1 instead of "!".
        let own = controller
            .widget()
            .and_then(|w| w.display().translate_key(code, ModifierType::empty(), 0))
            .map_or(key, |(own, ..)| own);
        // Not for Shift, Super and so on while they are held.
        if gtk4::accelerator_valid(own, state) {
            show((own.to_lower(), state));
        }
        Propagation::Stop
    });
    window.add_controller(keys);

    let target = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(window) = target.upgrade() {
            window.close();
        }
    });
    let finish = {
        let target = window.downgrade();
        move |binding: Option<&str>| {
            let message = match binding.and_then(parse) {
                Some((key, state)) => {
                    let label = gtk4::accelerator_get_label(key, state);
                    format!("{label} now captures an area, in any app")
                }
                None => "The capture shortcut was removed".into(),
            };
            if let Some(window) = target.upgrade() {
                window.close();
            }
            done(store(binding).map(|()| message));
        }
    };
    let action = finish.clone();
    remove.connect_clicked(move |_| action(None));
    set.connect_clicked(move |_| finish(Some(&chosen.borrow())));
    window.present();
    set.grab_focus();
}

/// Settings of GNOME, or nothing where they are not installed.
fn settings(schema: &str, path: Option<&str>) -> Option<(gio::SettingsSchema, gio::Settings)> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    let settings = gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, path);
    Some((schema, settings))
}

fn listed() -> Vec<String> {
    let list = settings(MEDIA_KEYS, None).map(|(_, s)| s.strv(LIST));
    list.map_or_else(Vec::new, |l| l.iter().map(|p| p.to_string()).collect())
}

/// The keys that capture an area now, in GTK's notation.
fn current() -> Option<String> {
    let (_, ours) = settings(CUSTOM, Some(OURS))?;
    let binding = ours.string("binding").to_string();
    (!binding.is_empty() && listed().iter().any(|p| p == OURS)).then_some(binding)
}

/// Hand the shortcut over to GNOME, or take it back.
fn store(binding: Option<&str>) -> Result<(), String> {
    let missing = "GNOME's keyboard settings are missing";
    let (_, list) = settings(MEDIA_KEYS, None).ok_or(missing)?;
    let (_, ours) = settings(CUSTOM, Some(OURS)).ok_or(missing)?;
    let mut paths = listed();
    paths.retain(|p| p != OURS);
    if let Some(binding) = binding {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_str().ok_or("Unsupported folder name")?;
        // The entry has to be complete before GNOME finds it in the list.
        for (key, value) in [
            ("name", "Capture area"),
            ("command", &command(exe)),
            ("binding", binding),
        ] {
            ours.set_string(key, value).map_err(|e| e.to_string())?;
        }
        paths.push(OURS.into());
    }
    list.set_strv(LIST, paths).map_err(|e| e.to_string())?;
    if binding.is_none() {
        for key in ["name", "command", "binding"] {
            ours.reset(key);
        }
    }
    gio::Settings::sync();
    Ok(())
}

/// What GNOME runs for the program at `exe`.
fn command(exe: &str) -> String {
    // Linux says so when the app was updated while it is running.
    let exe = exe.strip_suffix(" (deleted)").unwrap_or(exe);
    let quoted = glib::shell_quote(exe);
    // As in menu entries, a single % would start a placeholder.
    let quoted = quoted.to_string_lossy().replace('%', "%%");
    format!("{quoted} --select")
}

/// Keys in the one form that they can be compared in.
fn parse(binding: &str) -> Option<Combination> {
    let (key, state) = gtk4::accelerator_parse(binding)?;
    let state = state & gtk4::accelerator_get_default_mod_mask();
    Some((key.to_lower(), state))
}

/// Keys for typing need a modifier, or typing them would take a screenshot.
fn is_usable((key, state): Combination) -> bool {
    let modifiers = ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK;
    let function_key = |name: &str| {
        let number = name.strip_prefix('F').map(str::parse::<u8>);
        name == "Print" || matches!(number, Some(Ok(_)))
    };
    state.intersects(modifiers) || key.name().is_some_and(|name| function_key(&name))
}

/// What else the keys are used for already.
fn taken_by(keys: Combination) -> Option<String> {
    for (schema, settings) in TAKEN.iter().filter_map(|name| settings(name, None)) {
        for name in schema.list_keys() {
            // Not every setting is a list of shortcuts.
            let bindings = settings.value(&name).get::<Vec<String>>();
            if bindings.is_some_and(|b| b.iter().any(|b| parse(b) == Some(keys))) {
                let summary = schema.key(&name).summary();
                return Some(summary.map_or_else(|| name.to_string(), |s| s.to_string()));
            }
        }
    }
    listed().iter().filter(|p| *p != OURS).find_map(|path| {
        let (_, entry) = settings(CUSTOM, Some(path))?;
        let same = parse(&entry.string("binding")) == Some(keys);
        same.then(|| entry.string("name").to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_survive_odd_folders() {
        assert_eq!(command("/usr/bin/app"), "'/usr/bin/app' --select");
        assert_eq!(command("/a b/50%/app"), "'/a b/50%%/app' --select");
        assert_eq!(command("/x/app (deleted)"), "'/x/app' --select");
    }
}
