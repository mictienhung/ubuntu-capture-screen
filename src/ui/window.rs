//! Main window: header bar, tool bar, shortcuts, and the capture and save flows.

use super::canvas::{Canvas, Image, Tool, new_image};
use super::history::{History, modified};
use super::picker;
use crate::capture::{self, Failure, Mode};
use crate::export::{self, ImageFormat};
use crate::render::draw_arrow;
use crate::settings::Settings;
use crate::shapes::{Color, Kind, Point, Style};
use gtk4::cairo::{self, Context};
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use gtk4::{gio, pango};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// Tool, shortcut letter and tooltip, in tool bar order.
const TOOLS: [(Tool, char, &str); 11] = [
    (Tool::Select, 'v', "Select, move, resize"),
    (
        Tool::Shape(Kind::Rect),
        'r',
        "Rectangle (hold Shift: square)",
    ),
    (
        Tool::Shape(Kind::Ellipse),
        'e',
        "Ellipse (hold Shift: circle)",
    ),
    (Tool::Shape(Kind::Line), 'l', "Line (hold Shift: 45° steps)"),
    (
        Tool::Shape(Kind::Arrow),
        'a',
        "Arrow (hold Shift: 45° steps)",
    ),
    (Tool::Pen, 'p', "Freehand pen"),
    (Tool::Shape(Kind::Highlight), 'h', "Highlighter"),
    (Tool::Text, 't', "Text"),
    (Tool::Number, 'n', "Numbered step"),
    (Tool::Shape(Kind::Pixelate), 'b', "Pixelate"),
    (Tool::Crop, 'c', "Crop"),
];

const DEFAULT_STYLE: Style = Style {
    color: Color {
        r: 0.9,
        g: 0.1,
        b: 0.14,
        a: 1.0,
    },
    width: 4.0,
    font_size: 24.0,
    filled: false,
};

/// Time for the compositor to take our window off the screen.
const HIDE_DELAY: Duration = Duration::from_millis(350);
/// How many images keep their undo history while others are shown.
const MAX_SESSIONS: usize = 8;

pub struct Window {
    pub win: gtk4::ApplicationWindow,
    canvas: Rc<Canvas>,
    pages: gtk4::Stack,
    status: gtk4::Label,
    info: gtk4::Label,
    delay: gtk4::SpinButton,
    color: gtk4::ColorDialogButton,
    tools: RefCell<Vec<(char, gtk4::ToggleButton)>>,
    force_close: Cell<bool>,
    settings: RefCell<Settings>,
    /// The file that edits are saved over. None for images opened by the user.
    file: RefCell<Option<PathBuf>>,
    capturing: Cell<bool>,
    history: Rc<History>,
    /// Images shown earlier, still editable, with the state of their file.
    sessions: RefCell<Vec<(PathBuf, Option<SystemTime>, Image)>>,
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
        let label = || {
            gtk4::Label::builder()
                .ellipsize(pango::EllipsizeMode::End)
                .build()
        };
        let this = Rc::new(Self {
            win,
            canvas: Canvas::new(DEFAULT_STYLE),
            pages: gtk4::Stack::new(),
            status: label(),
            info: label(),
            delay: gtk4::SpinButton::with_range(0.0, 60.0, 1.0),
            color: gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new())),
            tools: RefCell::default(),
            force_close: Cell::new(false),
            settings: RefCell::new(Settings::load(&Settings::path())),
            file: RefCell::default(),
            capturing: Cell::new(false),
            history: History::new(),
            sessions: RefCell::default(),
            was_visible: Cell::new(false),
        });
        this.build();
        this
    }

    fn build(self: &Rc<Self>) {
        let header = gtk4::HeaderBar::new();
        let button = |label: &str, tip: &str, f: fn(&Rc<Self>)| {
            let b = gtk4::Button::builder()
                .label(label)
                .tooltip_text(tip)
                .build();
            self.on_click(&b, f);
            b
        };
        let icon = |name: &str, tip: &str, f: fn(&Rc<Self>)| {
            let b = gtk4::Button::builder()
                .icon_name(name)
                .tooltip_text(tip)
                .build();
            b.set_focus_on_click(false);
            self.on_click(&b, f);
            b
        };

        header.pack_start(&button("Area", "Drag to select an area", |w| {
            w.recapture(Mode::Area)
        }));
        header.pack_start(&button(
            "Window",
            "Pick a window with GNOME's own selector",
            |w| w.recapture(Mode::Window),
        ));
        header.pack_start(&button("Full screen", "Capture all monitors", |w| {
            w.recapture(Mode::Full)
        }));
        self.delay.set_tooltip_text(Some("Delay in seconds"));
        header.pack_start(&self.delay);
        header.pack_start(&gtk4::Label::new(Some("s")));

        let save = button("Save", "Save over the current file (Ctrl+S)", |w| w.save());
        save.add_css_class("suggested-action");
        let copy = icon("edit-copy-symbolic", "Copy image (Ctrl+C)", |w| w.copy());
        header.pack_end(&self.menu_button());
        header.pack_end(&save);
        header.pack_end(&copy);
        header.pack_end(&icon(
            "document-open-symbolic",
            "Open image (Ctrl+O)",
            |w| w.open(),
        ));
        self.win.set_titlebar(Some(&header));

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        for set in [
            gtk4::Widget::set_margin_top,
            gtk4::Widget::set_margin_bottom,
        ] {
            set(bar.upcast_ref(), 6);
        }
        bar.set_margin_start(8);
        bar.set_margin_end(8);
        self.add_tools(&bar);
        bar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
        self.add_style_controls(&bar);
        bar.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
        let undo = icon("edit-undo-symbolic", "Undo (Ctrl+Z)", |w| w.canvas.undo());
        let redo = icon("edit-redo-symbolic", "Redo (Ctrl+Shift+Z)", |w| {
            w.canvas.redo()
        });
        bar.append(&undo);
        bar.append(&redo);
        let spacer = gtk4::Box::builder().hexpand(true).build();
        bar.append(&spacer);
        bar.append(&icon("zoom-out-symbolic", "Zoom out (-)", |w| {
            w.canvas.zoom_by(0.8)
        }));
        bar.append(&icon("zoom-fit-best-symbolic", "Fit to window (0)", |w| {
            w.canvas.set_zoom(None)
        }));
        bar.append(&icon("zoom-in-symbolic", "Zoom in (+)", |w| {
            w.canvas.zoom_by(1.25)
        }));

        let editor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        // Scrolling lets the window get narrower than the tool bar.
        let bar_scroller = gtk4::ScrolledWindow::builder()
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .child(&bar)
            .build();
        editor.append(&bar_scroller);
        editor.append(&self.canvas.root);
        self.pages.add_named(&placeholder(), Some("empty"));
        self.pages.add_named(&editor, Some("editor"));
        self.pages.set_vexpand(true);

        let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        footer.set_margin_start(10);
        footer.set_margin_end(10);
        footer.set_margin_top(4);
        footer.set_margin_bottom(4);
        self.status.set_hexpand(true);
        self.status.set_xalign(0.0);
        footer.append(&self.status);
        footer.append(&self.info);

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content.append(&self.pages);
        content.append(&self.history.root);
        content.append(&footer);
        self.win.set_child(Some(&content));

        let update = {
            let this = Rc::downgrade(self);
            move || {
                let Some(this) = this.upgrade() else { return };
                let canvas = &this.canvas;
                undo.set_sensitive(canvas.can_undo());
                redo.set_sensitive(canvas.can_redo());
                save.set_sensitive(canvas.has_image());
                copy.set_sensitive(canvas.has_image());
                if canvas.has_image() {
                    let (w, h) = canvas.image_size();
                    let zoom = canvas.zoom() * 100.0;
                    this.info.set_text(&format!("{w} × {h} px   {zoom:.0}%"));
                }
            }
        };
        update();
        self.canvas.connect_changed(update);
        self.connect_shortcuts();
        self.connect_history();

        let this = self.clone();
        self.win.connect_close_request(move |_| {
            if this.force_close.get() || this.save_pending() {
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

    fn add_tools(self: &Rc<Self>, bar: &gtk4::Box) {
        let mut group: Option<gtk4::ToggleButton> = None;
        for (tool, key, tip) in TOOLS {
            let image = gtk4::DrawingArea::builder()
                .content_width(20)
                .content_height(20)
                .build();
            image.set_draw_func(move |area, cr, _, _| {
                let c = area.color();
                cr.set_source_rgba(
                    c.red() as f64,
                    c.green() as f64,
                    c.blue() as f64,
                    c.alpha() as f64,
                );
                let _ = draw_icon(cr, tool);
            });
            let button = gtk4::ToggleButton::builder()
                .child(&image)
                .tooltip_text(format!("{tip} ({})", key.to_uppercase()))
                .focus_on_click(false)
                .build();
            button.set_group(group.as_ref());
            group.get_or_insert_with(|| button.clone());
            let this = self.clone();
            button.connect_toggled(move |b| {
                if b.is_active() {
                    this.canvas.set_tool(tool);
                    this.color.set_rgba(&to_rgba(this.canvas.color()));
                }
            });
            bar.append(&button);
            self.tools.borrow_mut().push((key, button));
        }
        self.activate_tool('r');
    }

    fn activate_tool(&self, key: char) -> bool {
        let tools = self.tools.borrow();
        let found = tools
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, b)| b.clone());
        drop(tools);
        found.inspect(|b| b.set_active(true)).is_some()
    }

    fn add_style_controls(self: &Rc<Self>, bar: &gtk4::Box) {
        self.color.set_tooltip_text(Some("Color"));
        self.color.set_rgba(&to_rgba(DEFAULT_STYLE.color));
        let canvas = self.canvas.clone();
        self.color.connect_rgba_notify(move |b| {
            let c = b.rgba();
            canvas.set_color(Color {
                r: c.red() as f64,
                g: c.green() as f64,
                b: c.blue() as f64,
                a: c.alpha() as f64,
            });
        });
        bar.append(&self.color);

        let spin = |label: &str, range: (f64, f64), value: f64, set: fn(&Canvas, f64)| {
            let spin = gtk4::SpinButton::with_range(range.0, range.1, 1.0);
            spin.set_value(value);
            let canvas = self.canvas.clone();
            spin.connect_value_changed(move |s| set(&canvas, s.value()));
            bar.append(&gtk4::Label::new(Some(label)));
            bar.append(&spin);
        };
        spin("Width", (1.0, 40.0), DEFAULT_STYLE.width, Canvas::set_width);
        spin(
            "Text",
            (8.0, 200.0),
            DEFAULT_STYLE.font_size,
            Canvas::set_font_size,
        );

        let fill = gtk4::ToggleButton::builder()
            .label("Fill")
            .tooltip_text("Fill rectangles and ellipses. Use it to fully hide sensitive content.")
            .focus_on_click(false)
            .build();
        let canvas = self.canvas.clone();
        fill.connect_toggled(move |b| canvas.set_filled(b.is_active()));
        bar.append(&fill);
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

    /// Update the strip and mark the open image in it.
    fn sync_history(&self) {
        self.history.refresh();
        self.history.select(self.file.borrow().as_deref());
    }

    fn shortcut(self: &Rc<Self>, key: Key, state: ModifierType) -> bool {
        let letter = key.to_lower();
        if state.contains(ModifierType::CONTROL_MASK) {
            match letter {
                Key::z if state.contains(ModifierType::SHIFT_MASK) => self.canvas.redo(),
                Key::z => self.canvas.undo(),
                Key::y => self.canvas.redo(),
                Key::s if state.contains(ModifierType::SHIFT_MASK) => self.save_as(),
                Key::s => self.save(),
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
        match key {
            Key::Delete | Key::BackSpace => self.canvas.delete_selected(),
            Key::Escape => return self.activate_tool('v'),
            Key::plus | Key::equal | Key::KP_Add => self.canvas.zoom_by(1.25),
            Key::minus | Key::KP_Subtract => self.canvas.zoom_by(0.8),
            Key::_0 | Key::KP_0 => self.canvas.set_zoom(None),
            Key::_1 | Key::KP_1 => self.canvas.set_zoom(Some(1.0)),
            _ => return letter.to_unicode().is_some_and(|c| self.activate_tool(c)),
        }
        true
    }

    fn say(&self, message: &str) {
        self.status.set_text(message);
    }

    // --- Capture and open -------------------------------------------------

    fn recapture(self: &Rc<Self>, mode: Mode) {
        self.capture(mode, Duration::from_secs(self.delay.value() as u64));
    }

    /// Save what is open, take a screenshot after `delay` and show it.
    /// The window is hidden meanwhile.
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
        let target = export::new_file(&self.settings.borrow().folder, &export::default_name());
        let target = match target {
            Ok(target) => target,
            Err(e) => return self.capture_failed(&format!("Cannot save to the folder: {e}")),
        };
        // Selecting takes longer than our window needs to disappear.
        self.win.set_visible(false);
        let this = self.clone();
        glib::timeout_add_local_once(delay, move || {
            capture::area(&target, move |outcome| match outcome {
                Ok(Some(path)) => {
                    this.capturing.set(false);
                    if this.load(&path) {
                        this.finish_capture(path);
                    }
                    this.win.present();
                }
                Ok(None) => this.capture_cancelled(),
                Err(e) => this.capture_failed(&e.to_string()),
            });
        });
    }

    /// Hide the window and take the picture. With `may_ask`, a missing
    /// permission is asked for once.
    fn shoot(self: &Rc<Self>, mode: Mode, delay: Duration, may_ask: bool) {
        let mut wait = delay;
        if self.win.is_visible() {
            self.win.set_visible(false);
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
            Err(e) => return self.capture_failed(&e.to_string()),
        };
        let shot = Pixbuf::from_file(&path);
        let temporary = capture::is_temporary(&path);
        if temporary {
            let _ = std::fs::remove_file(&path);
        }
        let shot = match shot {
            Ok(shot) => shot,
            Err(e) => {
                return self.capture_failed(&format!("Cannot open {}: {e}", path.display()));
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
        self.capturing.set(false);
        if self.show(shot) {
            let saved = export::new_file(&self.settings.borrow().folder, &export::default_name())
                .and_then(|path| export::save(shot, &path, ImageFormat::Png).map(|()| path));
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
                    self.say(&format!("Not saved yet: {e}"));
                }
            }
        }
        self.win.present();
    }

    /// The new screenshot is on show and saved as `path`.
    fn finish_capture(self: &Rc<Self>, path: PathBuf) {
        self.say(&format!("Saved {}", path.display()));
        *self.file.borrow_mut() = Some(path.clone());
        self.sync_history();
        if self.settings.borrow().auto_copy {
            self.when_active(move |this| {
                if this.file.borrow().as_ref() == Some(&path) && this.copy_current() {
                    this.say(&format!("Copied and saved {}", path.display()));
                }
            });
        }
    }

    fn discard_original(&self, path: &Path) {
        if !self.settings.borrow().keep_original
            && let Err(e) = std::fs::remove_file(path)
        {
            eprintln!("capture-screen: cannot remove {}: {e}", path.display());
        }
    }

    fn capture_failed(&self, message: &str) {
        self.capturing.set(false);
        self.say(message);
        self.win.present();
    }

    fn capture_cancelled(&self) {
        self.capturing.set(false);
        if self.was_visible.get() {
            self.say("Capture cancelled");
            self.win.present();
        } else {
            // Started only for this capture: there is nothing to go back to.
            self.win.destroy();
        }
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
        if self.capturing.get() || self.file.borrow().as_ref() == Some(&path) {
            return;
        }
        self.settle(move |this| {
            let shown = match this.take_session(&path) {
                Some(image) => {
                    this.display(image);
                    true
                }
                None => this.load(&path),
            };
            if shown {
                this.say(&path.display().to_string());
                *this.file.borrow_mut() = Some(path);
            }
            this.sync_history();
        });
        // While the user is being asked, the old image is still the open one.
        self.sync_history();
    }

    /// The image as it was left, unless its file was changed by something else.
    fn take_session(&self, path: &Path) -> Option<Image> {
        let mut sessions = self.sessions.borrow_mut();
        let index = sessions.iter().position(|(p, ..)| p == path)?;
        let (_, time, image) = sessions.remove(index);
        (time.is_some() && time == modified(path)).then_some(image)
    }

    /// Open an existing image. It is never overwritten without asking.
    fn load(&self, path: &Path) -> bool {
        match Pixbuf::from_file(path) {
            Ok(pixbuf) => {
                let shown = self.show(&pixbuf);
                if shown {
                    self.say(&path.display().to_string());
                }
                shown
            }
            Err(e) => {
                self.say(&format!("Cannot open {}: {e}", path.display()));
                false
            }
        }
    }

    fn show(&self, pixbuf: &Pixbuf) -> bool {
        match new_image(pixbuf) {
            Ok(image) => {
                self.display(image);
                true
            }
            Err(e) => {
                self.say(&format!("Cannot show the image: {e}"));
                false
            }
        }
    }

    /// Replace the image on show, which stays editable for a later visit.
    fn display(&self, image: Image) {
        let old = self.canvas.take();
        if let (Some(path), Some(old)) = (self.file.take(), old) {
            let mut sessions = self.sessions.borrow_mut();
            sessions.retain(|(p, ..)| *p != path);
            if sessions.len() >= MAX_SESSIONS {
                sessions.remove(0);
            }
            let time = modified(&path);
            sessions.push((path, time, old));
        }
        self.canvas.put(image);
        self.pages.set_visible_child_name("editor");
        self.history.select(None);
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

    /// Run `then` once no edits can get lost: they are saved over the current
    /// file, or the user agreed to drop them.
    fn settle(self: &Rc<Self>, then: impl FnOnce(&Rc<Self>) + 'static) {
        if self.save_pending() {
            then(self);
        } else {
            self.ask_discard(then);
        }
    }

    /// Save edits over the current file. False when unsaved edits remain.
    fn save_pending(&self) -> bool {
        if !self.canvas.is_dirty() {
            return true;
        }
        let file = self.file.borrow().clone();
        let Some(path) = file else { return false };
        match self.write(&path) {
            Ok(_) => true,
            Err(e) => {
                self.say(&format!("Saving failed: {e}"));
                false
            }
        }
    }

    fn ask_discard(self: &Rc<Self>, then: impl FnOnce(&Rc<Self>) + 'static) {
        let this = self.clone();
        self.win.present();
        glib::spawn_future_local(async move {
            let dialog = gtk4::AlertDialog::builder()
                .modal(true)
                .message("Discard unsaved image?")
                .detail("Unsaved changes to this image will be lost.")
                .buttons(["Go back", "Discard"])
                .cancel_button(0)
                .default_button(0)
                .build();
            if dialog.choose_future(Some(&this.win)).await == Ok(1) {
                // Do not bring the dropped edits back later.
                this.file.take();
                then(&this);
            }
        });
    }

    // --- Save and copy ----------------------------------------------------

    /// Save over the current file, or ask for a place when there is none.
    fn save(self: &Rc<Self>) {
        if !self.canvas.has_image() {
            return;
        }
        let file = self.file.borrow().clone();
        match file.map(|path| self.write(&path)) {
            Some(Ok(path)) => self.say(&format!("Saved over {}", path.display())),
            Some(Err(e)) => self.say(&format!("Saving failed: {e}")),
            None => self.save_as(),
        }
    }

    fn save_as(self: &Rc<Self>) {
        if !self.canvas.has_image() {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk4::FileDialog::builder()
                .title("Save as")
                .initial_name(export::default_name())
                .build();
            let folder = this.settings.borrow().folder.clone();
            if folder.is_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
            }
            let Ok(file) = dialog.save_future(Some(&this.win)).await else {
                return;
            };
            let Some(path) = file.path() else {
                return this.say("Images can only be saved to a folder on this computer");
            };
            match this.write(&path) {
                Ok(saved) => {
                    this.say(&format!("Saved {}", saved.display()));
                    *this.file.borrow_mut() = Some(saved);
                    this.sync_history();
                }
                Err(e) => this.say(&format!("Saving failed: {e}")),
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
                None => this.say("Images can only be saved to a folder on this computer"),
            }
        });
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings), message: &str) {
        change(&mut self.settings.borrow_mut());
        match self.settings.borrow().save(&Settings::path()) {
            Ok(()) => self.say(message),
            Err(e) => self.say(&format!("Cannot save the settings: {e}")),
        }
    }

    fn show_folder(self: &Rc<Self>) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let folder = this.settings.borrow().folder.clone();
            if !folder.is_dir() {
                return this.say(&format!(
                    "The folder {} does not exist yet",
                    folder.display()
                ));
            }
            let launcher = gtk4::FileLauncher::new(Some(&gio::File::for_path(folder)));
            if let Err(e) = launcher.launch_future(Some(&this.win)).await {
                this.say(&format!("Cannot open the folder: {e}"));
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
        menu.append_section(None, &options);
        gtk4::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text("Menu")
            .menu_model(&menu)
            .build()
    }

    fn write(&self, path: &Path) -> Result<PathBuf, String> {
        let (path, format) = export::target(path)?;
        let pixbuf = self.canvas.render(format == ImageFormat::Jpeg)?;
        export::save(&pixbuf, &path, format)?;
        self.canvas.set_dirty(false);
        self.history.refresh();
        Ok(path)
    }

    fn copy(&self) {
        if self.canvas.has_image() && self.copy_current() {
            self.say("Image copied to the clipboard");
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
                self.say(&format!("Copying failed: {e}"));
                false
            }
        }
    }

    /// Copy a screenshot from the history without opening it.
    fn copy_saved(&self, path: &Path) {
        if self.file.borrow().as_deref() == Some(path) {
            // The file may lack the latest edits.
            return self.copy();
        }
        match Pixbuf::from_file(path) {
            Ok(pixbuf) => {
                self.set_clipboard(&pixbuf);
                self.say(&format!("Copied {}", path.display()));
            }
            Err(e) => self.say(&format!("Copying failed: {e}")),
        }
    }

    fn set_clipboard(&self, pixbuf: &Pixbuf) {
        let texture = gdk::Texture::for_pixbuf(pixbuf);
        self.win.clipboard().set_texture(&texture);
    }
}

fn to_rgba(c: Color) -> gdk::RGBA {
    gdk::RGBA::new(c.r as f32, c.g as f32, c.b as f32, c.a as f32)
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

/// Tool icons on a 20 × 20 grid, drawn here because icon themes lack most of them.
fn draw_icon(cr: &Context, tool: Tool) -> Result<(), cairo::Error> {
    cr.set_line_width(2.0);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let path = |points: &[(f64, f64)]| {
        for (x, y) in points {
            cr.line_to(*x, *y);
        }
    };
    let glyph = |text: &str, size: f64| -> Result<(), cairo::Error> {
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(size);
        let e = cr.text_extents(text)?;
        cr.move_to(
            10.0 - e.width() / 2.0 - e.x_bearing(),
            10.0 - e.height() / 2.0 - e.y_bearing(),
        );
        cr.show_text(text)
    };
    match tool {
        Tool::Select => {
            path(&[
                (5.0, 2.0),
                (5.0, 16.0),
                (8.5, 12.5),
                (11.0, 18.0),
                (13.0, 17.0),
                (10.5, 11.8),
                (15.0, 11.5),
            ]);
            cr.close_path();
            cr.fill()
        }
        Tool::Shape(Kind::Rect) => {
            cr.rectangle(3.0, 4.0, 14.0, 12.0);
            cr.stroke()
        }
        Tool::Shape(Kind::Ellipse) => {
            cr.arc(10.0, 10.0, 7.0, 0.0, std::f64::consts::TAU);
            cr.stroke()
        }
        Tool::Shape(Kind::Line) => {
            path(&[(3.0, 17.0), (17.0, 3.0)]);
            cr.stroke()
        }
        Tool::Shape(Kind::Arrow) => {
            draw_arrow(cr, Point::new(3.0, 17.0), Point::new(18.0, 2.0), 2.0)
        }
        Tool::Pen => {
            cr.move_to(2.0, 14.0);
            cr.curve_to(6.0, 0.0, 9.0, 4.0, 9.0, 10.0);
            cr.curve_to(9.0, 18.0, 14.0, 18.0, 18.0, 6.0);
            cr.stroke()
        }
        Tool::Shape(Kind::Highlight) => {
            cr.set_line_width(7.0);
            cr.set_line_cap(cairo::LineCap::Butt);
            path(&[(3.0, 8.0), (17.0, 8.0)]);
            cr.stroke()?;
            cr.set_line_width(2.0);
            path(&[(3.0, 16.0), (17.0, 16.0)]);
            cr.stroke()
        }
        Tool::Text => glyph("T", 18.0),
        Tool::Number => {
            cr.arc(10.0, 10.0, 8.0, 0.0, std::f64::consts::TAU);
            cr.stroke()?;
            glyph("1", 11.0)
        }
        Tool::Shape(Kind::Pixelate) => {
            for i in 0..16 {
                if (i / 4 + i % 4) % 2 == 0 {
                    cr.rectangle(
                        2.0 + (i % 4) as f64 * 4.0,
                        2.0 + (i / 4) as f64 * 4.0,
                        4.0,
                        4.0,
                    );
                }
            }
            cr.fill()
        }
        Tool::Crop => {
            path(&[(5.0, 1.0), (5.0, 15.0), (19.0, 15.0)]);
            cr.stroke()?;
            path(&[(1.0, 5.0), (15.0, 5.0), (15.0, 19.0)]);
            cr.stroke()
        }
    }
}
