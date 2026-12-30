//! Main window: shows screenshots, takes new ones and copies them. Drawing is
//! up to the editor, which has a window of its own.

use super::canvas::{Canvas, Tool, new_image};
use super::editor::{Editor, Job};
use super::history::{History, modified};
use super::status_bar::{StatusBar, zoom_key};
use super::toast::Toast;
use super::{
    LOCAL_ONLY, ask_save_path, file_name, hide, icon_button, picker, shortcut, show_menu,
    text_button,
};
use crate::capture::{self, Failure, Mode};
use crate::export::{self, ImageFormat};
use crate::settings::Settings;
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::gio;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// Time for the compositor to take our window off the screen.
const HIDE_DELAY: Duration = Duration::from_millis(350);
pub struct Window {
    pub win: gtk4::ApplicationWindow,
    /// Shows the image. Nothing is ever drawn on it here.
    canvas: Rc<Canvas>,
    pages: gtk4::Stack,
    toast: Rc<Toast>,
    status: StatusBar,
    editor: Rc<Editor>,
    delay: gtk4::SpinButton,
    force_close: Cell<bool>,
    settings: RefCell<Settings>,
    /// Where the image comes from, if there is a file.
    source: RefCell<Option<PathBuf>>,
    /// The file that edits are saved over, with its time when it was read.
    /// None for images opened by the user.
    file: RefCell<Option<(PathBuf, Option<SystemTime>)>>,
    capturing: Cell<bool>,
    history: Rc<History>,
    /// Whether the window was open before the current capture.
    was_visible: Cell<bool>,
}

impl Window {
    pub fn new(app: &gtk4::Application) -> Rc<Self> {
        let win = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("Capture Screen")
            .icon_name("capture-screen")
            .default_width(1100)
            .default_height(720)
            .build();
        let canvas = Canvas::new(Tool::Select);
        let this = Rc::new(Self {
            win,
            status: StatusBar::new(&canvas),
            canvas,
            pages: gtk4::Stack::new(),
            toast: Toast::new(),
            editor: Editor::new(app),
            delay: gtk4::SpinButton::with_range(0.0, 60.0, 1.0),
            force_close: Cell::new(false),
            settings: RefCell::new(Settings::load(&Settings::path())),
            source: RefCell::default(),
            file: RefCell::default(),
            capturing: Cell::new(false),
            history: History::new(),
            was_visible: Cell::new(false),
        });
        this.build();
        this
    }

    fn build(self: &Rc<Self>) {
        let header = gtk4::HeaderBar::new();
        for (mode, label, tip) in [
            (Mode::Area, "Area", "Drag to select an area"),
            (
                Mode::Window,
                "Window",
                "Pick a window with GNOME's own selector",
            ),
            (Mode::Full, "Full screen", "Capture all monitors"),
        ] {
            let button = text_button(label, tip);
            let this = self.clone();
            button.connect_clicked(move |_| this.recapture(mode));
            header.pack_start(&button);
        }
        self.delay.set_tooltip_text(Some("Delay in seconds"));
        header.pack_start(&self.delay);
        header.pack_start(&gtk4::Label::new(Some("s")));

        let edit = text_button("Edit", "Draw, write and crop in a new window (E)");
        edit.add_css_class("suggested-action");
        self.on_click(&edit, |w| w.edit());
        let copy = icon_button("edit-copy-symbolic", "Copy image (Ctrl+C)");
        self.on_click(&copy, |w| w.copy());
        let open = icon_button("document-open-symbolic", "Open image (Ctrl+O)");
        self.on_click(&open, |w| w.open());
        header.pack_end(&self.menu_button());
        header.pack_end(&edit);
        header.pack_end(&copy);
        header.pack_end(&open);
        self.win.set_titlebar(Some(&header));

        self.pages.add_named(&placeholder(), Some("empty"));
        self.pages.add_named(&self.canvas.root, Some("image"));
        self.pages.set_vexpand(true);
        let overlay = gtk4::Overlay::builder().child(&self.pages).build();
        overlay.add_overlay(&self.toast.root);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content.append(&overlay);
        content.append(&self.history.root);
        content.append(&self.status.root);
        self.win.set_child(Some(&content));

        let update = {
            let this = Rc::downgrade(self);
            move || {
                let Some(this) = this.upgrade() else { return };
                let open = this.canvas.has_image();
                edit.set_sensitive(open);
                copy.set_sensitive(open);
                this.status.follow();
            }
        };
        update();
        self.canvas.connect_changed(update);
        self.connect_shortcuts();
        self.connect_history();
        self.connect_editor();

        let this = self.clone();
        self.win.connect_close_request(move |_| {
            if this.editor.is_open() {
                let main = this.clone();
                this.editor.leave(move || {
                    // Closing again from inside this signal would be ignored.
                    glib::idle_add_local_once(move || main.win.close());
                });
                return Propagation::Stop;
            }
            if this.force_close.get() || !this.canvas.is_dirty() {
                return Propagation::Proceed;
            }
            this.ask_discard(|this| {
                this.force_close.set(true);
                this.win.close();
            });
            Propagation::Stop
        });
    }

    fn on_click(self: &Rc<Self>, button: &gtk4::Button, f: fn(&Rc<Self>)) {
        let this = self.clone();
        button.connect_clicked(move |_| f(&this));
    }

    fn connect_shortcuts(self: &Rc<Self>) {
        let keys = gtk4::EventControllerKey::new();
        let this = self.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            if this.shortcut(key, state) {
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
        self.win.add_controller(keys);
    }

    fn connect_history(self: &Rc<Self>) {
        let (open, copy) = (self.clone(), self.clone());
        self.history.connect(
            move |path| open.open_saved(path),
            move |path| copy.copy_saved(&path),
        );
        self.history.set_folder(&self.settings.borrow().folder);
        // Files may have changed while another app was in use.
        let this = self.clone();
        self.win.connect_is_active_notify(move |win| {
            if win.is_active() {
                this.sync_history();
            }
        });
    }

    fn connect_editor(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        self.editor.connect_saved(move |path| {
            if let Some(this) = this.upgrade() {
                this.edited(path);
            }
        });
        // Even hidden, the editor would keep the app running.
        if let Some(app) = self.win.application() {
            let (main, editor) = (self.win.clone(), self.editor.win.clone());
            app.connect_window_removed(move |_, closed| {
                if *closed == main {
                    editor.destroy();
                }
            });
        }

        // On the image only, not on the scrollbars around it.
        if let Some(image) = self.canvas.root.child() {
            let click = gtk4::GestureClick::new();
            let this = self.clone();
            click.connect_released(move |_, presses, _, _| {
                if presses == 2 {
                    this.edit();
                }
            });
            image.add_controller(click);

            let menu = gtk4::GestureClick::builder()
                .button(gdk::BUTTON_SECONDARY)
                .build();
            let this = self.clone();
            menu.connect_pressed(move |gesture, _, x, y| {
                if let Some(image) = gesture.widget() {
                    this.show_image_menu(&image, x, y);
                }
            });
            image.add_controller(menu);
        }
    }

    fn show_image_menu(self: &Rc<Self>, image: &gtk4::Widget, x: f64, y: f64) {
        let entry = |f: fn(&Rc<Self>)| -> Box<dyn Fn()> {
            let this = self.clone();
            Box::new(move || f(&this))
        };
        let entries = vec![
            ("Copy", entry(|w| w.copy())),
            ("Edit", entry(|w| w.edit())),
            ("Save as…", entry(|w| w.save_as())),
        ];
        show_menu(image, x, y, entries);
    }

    /// Update the strip and mark the open image in it.
    fn sync_history(&self) {
        self.history.refresh();
        self.history.select(self.file().as_deref());
    }

    /// The file that edits are saved over.
    fn file(&self) -> Option<PathBuf> {
        self.file.borrow().as_ref().map(|(path, _)| path.clone())
    }

    fn shortcut(self: &Rc<Self>, key: Key, state: ModifierType) -> bool {
        let letter = key.to_lower();
        if state.contains(ModifierType::CONTROL_MASK) {
            match letter {
                Key::s => self.save_as(),
                Key::e => self.edit(),
                Key::c => self.copy(),
                Key::o => self.open(),
                _ => return false,
            }
            return true;
        }
        match key {
            Key::Left => {
                self.history.step(-1);
                return true;
            }
            Key::Right => {
                self.history.step(1);
                return true;
            }
            _ => {}
        }
        if state.contains(ModifierType::ALT_MASK) || !self.canvas.has_image() {
            return false;
        }
        if letter == Key::e {
            self.edit();
            return true;
        }
        zoom_key(&self.canvas, key)
    }

    fn say(&self, message: &str) {
        self.toast.info(message);
    }

    fn fail(&self, what: &str, why: &str) {
        self.toast.error(what, why);
    }

    fn not_saved(&self, why: &str, place: &Path) {
        self.fail(&format!("Not saved: {why}"), &place.display().to_string());
    }

    /// Show where the image comes from.
    fn set_source(&self, path: Option<&Path>) {
        self.status.show_name(path);
        *self.source.borrow_mut() = path.map(Path::to_owned);
    }

    /// Save edits over this file, which holds the image on show.
    fn set_file(&self, path: PathBuf) {
        self.set_source(Some(&path));
        let time = modified(&path);
        *self.file.borrow_mut() = Some((path, time));
    }

    // --- Capture and open -------------------------------------------------

    fn recapture(self: &Rc<Self>, mode: Mode) {
        self.capture(mode, Duration::from_secs(self.delay.value() as u64));
    }

    /// Take a screenshot after `delay` and show it. Our windows are hidden
    /// meanwhile, and the editor comes back with whatever was drawn in it.
    pub fn capture(self: &Rc<Self>, mode: Mode, delay: Duration) {
        if self.capturing.get() {
            return;
        }
        self.settle(move |this| {
            this.capturing.set(true);
            this.was_visible.set(this.win.is_visible());
            let quick = this.settings.borrow().quick_area;
            if mode == Mode::Area && quick && capture::has_tool() {
                this.shoot_area(delay);
            } else {
                this.shoot(mode, delay, true);
            }
        });
    }

    /// Select on the live screen and capture only that area, straight into the
    /// user's folder.
    fn shoot_area(self: &Rc<Self>, delay: Duration) {
        let folder = self.settings.borrow().folder.clone();
        let target = match export::new_file(&folder, &export::default_name()) {
            Ok(target) => target,
            Err(e) => {
                self.capture_failed();
                return self.not_saved(&e, &folder);
            }
        };
        // Selecting takes longer than our windows need to disappear.
        self.conceal();
        let this = self.clone();
        glib::timeout_add_local_once(delay, move || {
            capture::area(&target, move |outcome| match outcome {
                Ok(Some(path)) => {
                    this.capture_ended();
                    if this.load(&path) {
                        this.finish_capture(path);
                    }
                    this.win.present();
                }
                Ok(None) => this.capture_cancelled(),
                Err(e) => {
                    let (what, why) = e.explain();
                    this.capture_failed();
                    this.fail(what, why);
                }
            });
        });
    }

    /// Take our windows off the screen. False when there were none.
    fn conceal(&self) -> bool {
        let windows = [&self.editor.win, &self.win];
        let visible = windows.iter().any(|w| w.is_visible());
        windows.into_iter().for_each(hide);
        visible
    }

    /// Bring the editor back if it is in use. The caller takes care of the
    /// main window.
    fn capture_ended(&self) {
        self.capturing.set(false);
        self.editor.win.set_visible(self.editor.is_open());
    }

    /// Hide the windows and take the picture. With `may_ask`, a missing
    /// permission is asked for once.
    fn shoot(self: &Rc<Self>, mode: Mode, delay: Duration, may_ask: bool) {
        let mut wait = delay;
        if self.conceal() {
            wait += HIDE_DELAY;
        }
        let this = self.clone();
        glib::timeout_add_local_once(wait, move || {
            capture::screenshot(mode, move |outcome| match outcome {
                Err(Failure::Refused) if may_ask => this.ask_permission(mode, delay),
                outcome => this.captured(mode, outcome),
            });
        });
    }

    /// GNOME only shows its permission dialog to the focused app, but our
    /// window is hidden while capturing. So bring it up and try from there.
    fn ask_permission(self: &Rc<Self>, mode: Mode, delay: Duration) {
        self.say("GNOME will ask for permission to take screenshots, please allow it");
        self.win.present();
        self.when_active(move |this| {
            let this = this.clone();
            capture::screenshot(Mode::Full, move |outcome| match outcome {
                Ok(Some(path)) => {
                    // Only taken to get the permission; it shows our own window.
                    let _ = std::fs::remove_file(path);
                    this.shoot(mode, delay, false);
                }
                outcome => this.captured(mode, outcome),
            });
        });
    }

    /// Run `f` once the window has the focus, which Wayland requires for the
    /// clipboard and GNOME for its permission dialog.
    fn when_active(self: &Rc<Self>, f: impl FnOnce(&Rc<Self>) + 'static) {
        let pending = Cell::new(Some(f));
        let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
        let (this, id) = (self.clone(), handler.clone());
        let run = move |win: &gtk4::ApplicationWindow| {
            if win.is_active()
                && let Some(f) = pending.take()
            {
                if let Some(id) = id.take() {
                    win.disconnect(id);
                }
                let this = this.clone();
                // The shell notices the new focus a moment after we do.
                glib::timeout_add_local_once(HIDE_DELAY, move || f(&this));
            }
        };
        handler.set(Some(self.win.connect_is_active_notify(run)));
        self.win.notify("is-active");
    }

    fn captured(self: &Rc<Self>, mode: Mode, outcome: capture::Outcome) {
        let path = match outcome {
            Ok(Some(path)) => path,
            Ok(None) => return self.capture_cancelled(),
            Err(e) => {
                let (what, why) = e.explain();
                self.capture_failed();
                return self.fail(what, why);
            }
        };
        let shot = Pixbuf::from_file(&path);
        let temporary = capture::is_temporary(&path);
        if temporary {
            let _ = std::fs::remove_file(&path);
        }
        let shot = match shot {
            Ok(shot) => shot,
            Err(e) => {
                self.capture_failed();
                return self.fail("Cannot open the screenshot", e.message());
            }
        };
        if mode != Mode::Area {
            return self.keep(&shot, (!temporary).then_some(&path));
        }
        // The user asked for an area, so no picture of the whole screen may
        // stay on the disk while they are still choosing it.
        if !temporary {
            self.discard_original(&path);
        }
        let Some(app) = self.win.application() else {
            return;
        };
        let this = self.clone();
        picker::pick(&app, &shot, move |area| match area {
            Some(area) => this.keep(&area, None),
            None => this.capture_cancelled(),
        });
    }

    /// Show a new screenshot and save it right away. `original` is GNOME's
    /// file with the same picture, if it is still there.
    fn keep(self: &Rc<Self>, shot: &Pixbuf, original: Option<&Path>) {
        self.capture_ended();
        if self.show(shot) {
            let folder = self.settings.borrow().folder.clone();
            let saved = export::new_file(&folder, &export::default_name()).and_then(|path| {
                export::save(shot, &path, ImageFormat::Png)?;
                Ok(path)
            });
            match saved {
                Ok(path) => {
                    self.finish_capture(path);
                    if let Some(original) = original {
                        self.discard_original(original);
                    }
                }
                Err(e) => {
                    // Closing the window now has to ask first.
                    self.canvas.set_dirty(true);
                    self.not_saved(&e, &folder);
                }
            }
        }
        self.win.present();
    }

    /// The new screenshot is on show and saved as `path`.
    fn finish_capture(self: &Rc<Self>, path: PathBuf) {
        self.set_file(path.clone());
        self.sync_history();
        if !self.settings.borrow().auto_copy {
            return self.say("Saved");
        }
        self.when_active(move |this| {
            if this.file().as_ref() == Some(&path) && this.copy_current() {
                this.say("Copied and saved");
            }
        });
    }

    fn discard_original(&self, path: &Path) {
        if !self.settings.borrow().keep_original
            && let Err(e) = std::fs::remove_file(path)
        {
            eprintln!("capture-screen: cannot remove {}: {e}", path.display());
        }
    }

    fn capture_failed(&self) {
        self.capture_ended();
        self.win.present();
    }

    fn capture_cancelled(&self) {
        if self.was_visible.get() {
            self.say("Capture cancelled");
            self.win.present();
        } else {
            // Started only for this capture: there is nothing to go back to.
            self.win.destroy();
        }
        // Comes last, so that an editor in use is in front again.
        self.capture_ended();
    }

    /// Bring the window up, unless that would put it into a screenshot.
    pub fn raise(&self) {
        if !self.capturing.get() {
            self.win.present();
        }
    }

    pub fn is_closed(&self) -> bool {
        self.win.application().is_none()
    }

    pub fn open_path(self: &Rc<Self>, path: PathBuf) {
        if !self.capturing.get() {
            self.settle(move |this| {
                this.load(&path);
                this.win.present();
            });
        }
    }

    /// Open a screenshot from the history. Edits are saved over it.
    fn open_saved(self: &Rc<Self>, path: PathBuf) {
        if self.capturing.get() || self.file().as_ref() == Some(&path) {
            return;
        }
        self.settle(move |this| {
            if this.load(&path) {
                this.set_file(path);
            }
            this.sync_history();
        });
        // While the user is being asked, the old image is still the open one.
        self.sync_history();
    }

    /// Open an existing image. It is never overwritten without asking.
    fn load(&self, path: &Path) -> bool {
        match Pixbuf::from_file(path) {
            Ok(pixbuf) => {
                let shown = self.show(&pixbuf);
                if shown {
                    self.set_source(Some(path));
                }
                shown
            }
            Err(e) => {
                self.fail(&format!("Cannot open {}", file_name(path)), e.message());
                false
            }
        }
    }

    fn show(&self, pixbuf: &Pixbuf) -> bool {
        match new_image(pixbuf) {
            Ok(image) => {
                // Whatever went wrong before was about another image.
                self.toast.hide();
                self.set_source(None);
                self.file.take();
                self.canvas.put(image);
                self.pages.set_visible_child_name("image");
                self.history.select(None);
                true
            }
            Err(e) => {
                self.fail("Cannot show the image", &e);
                false
            }
        }
    }

    fn open(self: &Rc<Self>) {
        self.settle(|this| {
            let this = this.clone();
            glib::spawn_future_local(async move {
                let filter = gtk4::FileFilter::new();
                filter.set_name(Some("Images"));
                filter.add_pixbuf_formats();
                let filters = gio::ListStore::new::<gtk4::FileFilter>();
                filters.append(&filter);
                let dialog = gtk4::FileDialog::builder()
                    .title("Open image")
                    .filters(&filters)
                    .build();
                // An error here only means that the dialog was closed.
                if let Ok(file) = dialog.open_future(Some(&this.win)).await
                    && let Some(path) = file.path()
                {
                    this.load(&path);
                }
            });
        });
    }

    /// Run `then` once a screenshot that could not be saved can no longer get
    /// lost, or the user agreed to drop it.
    fn settle(self: &Rc<Self>, then: impl FnOnce(&Rc<Self>) + 'static) {
        if self.canvas.is_dirty() {
            self.ask_discard(then);
        } else {
            then(self);
        }
    }

    fn ask_discard(self: &Rc<Self>, then: impl FnOnce(&Rc<Self>) + 'static) {
        let this = self.clone();
        self.win.present();
        glib::spawn_future_local(async move {
            let dialog = gtk4::AlertDialog::builder()
                .modal(true)
                .message("Discard unsaved image?")
                .detail("This screenshot has not been saved and will be lost.")
                .buttons(["Go back", "Discard"])
                .cancel_button(0)
                .default_button(0)
                .build();
            if dialog.choose_future(Some(&this.win)).await == Ok(1) {
                then(&this);
            }
        });
    }

    // --- Edit, save and copy ----------------------------------------------

    /// Open the image in the editor.
    fn edit(&self) {
        let file = self.file.borrow().clone();
        if let Some((path, time)) = file {
            // Another app may have saved it since. Do not undo its work.
            let now = modified(&path);
            if now.is_some() && now != time {
                if !self.load(&path) {
                    return;
                }
                self.set_file(path);
                self.sync_history();
            }
        }
        if self.canvas.has_image() {
            let source = self.source.borrow().clone();
            self.editor.edit(Job {
                viewer: &self.canvas,
                name: source.as_deref(),
                file: self.file(),
                folder: self.settings.borrow().folder.clone(),
            });
        }
    }

    /// The editor saved its image as `path`: show the result.
    fn edited(&self, path: PathBuf) {
        // A screenshot taken meanwhile may not be saved yet. Do not drop it.
        if !self.canvas.is_dirty() || self.editor.is_editing(&self.canvas) {
            if self.load(&path) {
                self.say(&format!("Saved {}", file_name(&path)));
                self.set_file(path);
            }
            self.win.present();
        }
        self.sync_history();
    }

    fn save_as(self: &Rc<Self>) {
        if !self.canvas.has_image() {
            return;
        }
        let this = self.clone();
        let folder = self.settings.borrow().folder.clone();
        glib::spawn_future_local(async move {
            let path = match ask_save_path(&this.win, &folder).await {
                Some(Ok(path)) => path,
                Some(Err(e)) => return this.fail(e, ""),
                None => return,
            };
            match this.canvas.save(&path) {
                Ok(saved) => {
                    this.say(&format!("Saved as {}", file_name(&saved)));
                    this.set_file(saved);
                    this.sync_history();
                }
                Err(e) => this.not_saved(&e, &path),
            }
        });
    }

    fn choose_folder(self: &Rc<Self>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk4::FileDialog::builder()
                .title("Choose the save folder")
                .build();
            let folder = this.settings.borrow().folder.clone();
            if folder.is_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
            }
            let Ok(file) = dialog.select_folder_future(Some(&this.win)).await else {
                return;
            };
            match file.path() {
                Some(path) => {
                    let message = format!("New screenshots will be saved to {}", path.display());
                    this.change_settings(|s| s.folder = path, &message);
                    this.history.set_folder(&this.settings.borrow().folder);
                    this.sync_history();
                }
                None => this.fail(LOCAL_ONLY, ""),
            }
        });
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings), message: &str) {
        change(&mut self.settings.borrow_mut());
        match self.settings.borrow().save(&Settings::path()) {
            Ok(()) => self.say(message),
            Err(e) => self.fail("Cannot save the settings", &e),
        }
    }

    fn show_folder(self: &Rc<Self>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let folder = this.settings.borrow().folder.clone();
            if !folder.is_dir() {
                let place = folder.display().to_string();
                return this.fail("The save folder does not exist yet", &place);
            }
            let launcher = gtk4::FileLauncher::new(Some(&gio::File::for_path(folder)));
            if let Err(e) = launcher.launch_future(Some(&this.win)).await {
                this.fail("Cannot open the folder", e.message());
            }
        });
    }

    fn choose_shortcut(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        shortcut::choose(&self.win, move |outcome| {
            let Some(this) = this.upgrade() else { return };
            match outcome {
                Ok(message) => this.say(&message),
                Err(e) => this.fail("The shortcut was not changed", &e),
            }
        });
    }

    /// A menu entry with a check mark. `messages` are shown when it is
    /// switched off and on.
    fn add_option(
        self: &Rc<Self>,
        menu: &gio::Menu,
        label: &str,
        name: &str,
        field: fn(&mut Settings) -> &mut bool,
        messages: [&'static str; 2],
    ) {
        let on = *field(&mut self.settings.borrow_mut());
        let action = gio::SimpleAction::new_stateful(name, None, &on.to_variant());
        let this = self.clone();
        action.connect_activate(move |action, _| {
            let on = !*field(&mut this.settings.borrow_mut());
            action.set_state(&on.to_variant());
            this.change_settings(|s| *field(s) = on, messages[on as usize]);
        });
        self.win.add_action(&action);
        menu.append(Some(label), Some(&format!("win.{name}")));
    }

    fn menu_button(self: &Rc<Self>) -> gtk4::MenuButton {
        let menu = gio::Menu::new();
        let add = |section: &gio::Menu, label: &str, name: &str, f: fn(&Rc<Self>)| {
            let action = gio::SimpleAction::new(name, None);
            let this = self.clone();
            action.connect_activate(move |_, _| f(&this));
            self.win.add_action(&action);
            section.append(Some(label), Some(&format!("win.{name}")));
        };
        let files = gio::Menu::new();
        add(&files, "Save as…  (Ctrl+Shift+S)", "save-as", |w| {
            w.save_as()
        });
        menu.append_section(None, &files);
        let folder = gio::Menu::new();
        add(&folder, "Choose save folder…", "choose-folder", |w| {
            w.choose_folder()
        });
        add(&folder, "Open save folder", "show-folder", |w| {
            w.show_folder()
        });

        menu.append_section(None, &folder);

        let options = gio::Menu::new();
        self.add_option(
            &options,
            "Copy new screenshots automatically",
            "auto-copy",
            |s| &mut s.auto_copy,
            [
                "New screenshots are no longer copied automatically",
                "New screenshots are copied, ready to paste",
            ],
        );
        self.add_option(
            &options,
            "Capture area on mouse release",
            "quick-area",
            |s| &mut s.quick_area,
            [
                "Area: adjust the frame, then press Enter to capture",
                "Area: captured as soon as the mouse is released",
            ],
        );
        self.add_option(
            &options,
            "Keep GNOME's own copy in Pictures",
            "keep-original",
            |s| &mut s.keep_original,
            [
                "GNOME's own copies are no longer kept",
                "GNOME's own copies stay in Pictures",
            ],
        );
        add(&options, "Capture shortcut…", "shortcut", |w| {
            w.choose_shortcut()
        });
        menu.append_section(None, &options);
        gtk4::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Menu")
            .menu_model(&menu)
            .build()
    }

    fn copy(&self) {
        if self.canvas.has_image() && self.copy_current() {
            self.say("Copied");
        }
    }

    fn copy_current(&self) -> bool {
        match self.canvas.render(false) {
            Ok(pixbuf) => {
                self.set_clipboard(&pixbuf);
                // An image without a file is safe once it was copied.
                if self.file.borrow().is_none() {
                    self.canvas.set_dirty(false);
                }
                true
            }
            Err(e) => {
                self.fail("Not copied", &e);
                false
            }
        }
    }

    /// Copy a screenshot from the history without opening it.
    fn copy_saved(&self, path: &Path) {
        match Pixbuf::from_file(path) {
            Ok(pixbuf) => {
                self.set_clipboard(&pixbuf);
                self.say(&format!("Copied {}", file_name(path)));
            }
            Err(e) => self.fail("Not copied", e.message()),
        }
    }

    fn set_clipboard(&self, pixbuf: &Pixbuf) {
        let texture = gdk::Texture::for_pixbuf(pixbuf);
        self.win.clipboard().set_texture(&texture);
    }
}

fn placeholder() -> gtk4::Box {
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_valign(gtk4::Align::Center);
    let icon = gtk4::Image::builder()
        .icon_name("camera-photo-symbolic")
        .pixel_size(96)
        .build();
    icon.add_css_class("dim-label");
    let label = gtk4::Label::new(Some("Take a screenshot or open an image to get started"));
    label.add_css_class("title-2");
    content.append(&icon);
    content.append(&label);
    content
}
