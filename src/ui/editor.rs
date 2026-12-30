//! The window for drawing on a screenshot. The main window only shows images;
//! this one opens on request and closes once the result is saved.

use super::canvas::{Canvas, Tool};
use super::status_bar::{StatusBar, zoom_key};
use super::style_bar::StyleBar;
use super::toast::Toast;
use super::{ask_save_path, bar, hide, icon_button, text_button};
use crate::render::draw_arrow;
use crate::shapes::{Kind, Point};
use gtk4::cairo::{self, Context};
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::glib::{self, ControlFlow, Propagation};
use gtk4::prelude::*;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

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

/// What to edit.
pub struct Job<'a> {
    /// Shows the image.
    pub viewer: &'a Canvas,
    /// Where the image comes from, for display.
    pub name: Option<&'a Path>,
    /// The file to save over. Without one, the user is asked for a place.
    pub file: Option<PathBuf>,
    /// Where "Save as" starts.
    pub folder: PathBuf,
}

/// There is one editor, which is hidden while nothing is being edited. That
/// way it keeps the tool and the colors from one image to the next.
pub struct Editor {
    pub win: gtk4::ApplicationWindow,
    canvas: Rc<Canvas>,
    toast: Rc<Toast>,
    style: StyleBar,
    status: StatusBar,
    tools: RefCell<Vec<(Tool, gtk4::ToggleButton)>>,
    file: RefCell<Option<PathBuf>>,
    folder: RefCell<PathBuf>,
    /// Whether the user is being asked what to do with unsaved edits.
    asking: Cell<bool>,
    saved: OnceCell<Box<dyn Fn(PathBuf)>>,
}

impl Editor {
    pub fn new(app: &gtk4::Application) -> Rc<Self> {
        let win = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("Edit image")
            .icon_name("capture-screen")
            .default_width(1100)
            .default_height(720)
            .build();
        let canvas = Canvas::new(Tool::Shape(Kind::Rect));
        let this = Rc::new(Self {
            win,
            toast: Toast::new(),
            style: StyleBar::new(&canvas),
            status: StatusBar::new(&canvas),
            canvas,
            tools: RefCell::default(),
            file: RefCell::default(),
            folder: RefCell::default(),
            asking: Cell::new(false),
            saved: OnceCell::new(),
        });
        this.build();
        this
    }

    /// `saved` runs with the new file, while the editor still has its image.
    pub fn connect_saved(&self, saved: impl Fn(PathBuf) + 'static) {
        let _ = self.saved.set(Box::new(saved));
    }

    fn build(self: &Rc<Self>) {
        let on_click = |button: &gtk4::Button, f: fn(&Rc<Self>)| {
            let this = self.clone();
            button.connect_clicked(move |_| f(&this));
        };
        let undo = icon_button("edit-undo-symbolic", "Undo (Ctrl+Z)");
        on_click(&undo, |e| e.canvas.undo());
        let redo = icon_button("edit-redo-symbolic", "Redo (Ctrl+Shift+Z)");
        on_click(&redo, |e| e.canvas.redo());
        let save = text_button("Save", "Save over the file and close (Ctrl+S)");
        save.add_css_class("suggested-action");
        on_click(&save, |e| e.save(|| {}));
        let save_as = text_button("Save as…", "Keep the original file (Ctrl+Shift+S)");
        on_click(&save_as, |e| e.save_as(|| {}));
        let copy = icon_button("edit-copy-symbolic", "Copy image (Ctrl+C)");
        on_click(&copy, |e| e.copy());
        let header = gtk4::HeaderBar::new();
        header.pack_start(&undo);
        header.pack_start(&redo);
        header.pack_end(&save);
        header.pack_end(&save_as);
        header.pack_end(&copy);
        self.win.set_titlebar(Some(&header));

        let tools = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        tools.append(&self.tool_buttons());
        tools.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
        tools.append(&self.style.root);
        // Scrolling lets the window get narrower than the tools.
        let scroller = gtk4::ScrolledWindow::builder()
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .hexpand(true)
            .child(&tools)
            .build();
        let row = bar(0, 6);
        row.append(&scroller);

        let overlay = gtk4::Overlay::builder()
            .child(&self.canvas.root)
            .vexpand(true)
            .build();
        overlay.add_overlay(&self.toast.root);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content.append(&row);
        content.append(&overlay);
        content.append(&self.status.root);
        self.win.set_child(Some(&content));

        let update = {
            let this = Rc::downgrade(self);
            move || {
                let Some(this) = this.upgrade() else { return };
                undo.set_sensitive(this.canvas.can_undo());
                redo.set_sensitive(this.canvas.can_redo());
                this.show_tool(this.canvas.tool());
                this.style.follow();
                this.status.follow();
            }
        };
        update();
        self.canvas.connect_changed(update);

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

        let this = self.clone();
        self.win.connect_close_request(move |_| {
            this.leave(|| {});
            Propagation::Stop
        });
    }

    fn tool_buttons(self: &Rc<Self>) -> gtk4::Box {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
        let mut group: Option<gtk4::ToggleButton> = None;
        for (tool, key, tip) in TOOLS {
            let image = gtk4::DrawingArea::builder()
                .content_width(20)
                .content_height(20)
                .halign(gtk4::Align::Center)
                .valign(gtk4::Align::Center)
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
            button.add_css_class("tool");
            button.set_group(group.as_ref());
            group.get_or_insert_with(|| button.clone());
            let this = self.clone();
            button.connect_toggled(move |b| {
                if b.is_active() {
                    this.canvas.set_tool(tool);
                }
            });
            row.append(&button);
            self.tools.borrow_mut().push((tool, button));
        }
        self.show_tool(self.canvas.tool());
        row
    }

    fn activate_tool(&self, key: char) -> bool {
        let tool = TOOLS.iter().find(|(_, k, _)| *k == key);
        tool.inspect(|(tool, ..)| self.show_tool(*tool)).is_some()
    }

    /// Press the button of `tool`, which switches to it.
    fn show_tool(&self, tool: Tool) {
        let tools = self.tools.borrow();
        let button = tools.iter().find(|(t, _)| *t == tool);
        let button = button.map(|(_, b)| b.clone());
        drop(tools);
        if let Some(button) = button {
            button.set_active(true);
        }
    }

    fn shortcut(self: &Rc<Self>, key: Key, state: ModifierType) -> bool {
        let letter = key.to_lower();
        if state.contains(ModifierType::CONTROL_MASK) {
            match letter {
                Key::z if state.contains(ModifierType::SHIFT_MASK) => self.canvas.redo(),
                Key::z => self.canvas.undo(),
                Key::y => self.canvas.redo(),
                Key::s if state.contains(ModifierType::SHIFT_MASK) => self.save_as(|| {}),
                Key::s => self.save(|| {}),
                Key::c => self.copy(),
                _ => return false,
            }
            return true;
        }
        if state.contains(ModifierType::ALT_MASK) {
            return false;
        }
        match key {
            Key::Delete | Key::BackSpace => self.canvas.delete_selected(),
            Key::Return | Key::KP_Enter if self.canvas.has_frame() => self.canvas.apply_crop(),
            Key::Escape => return self.canvas.step_back() || self.activate_tool('v'),
            _ if zoom_key(&self.canvas, key) => {}
            _ => return letter.to_unicode().is_some_and(|c| self.activate_tool(c)),
        }
        true
    }

    // --- Opening and closing ------------------------------------------------

    pub fn is_open(&self) -> bool {
        self.canvas.has_image()
    }

    /// Whether the image being edited is the one on `viewer`.
    pub fn is_editing(&self, viewer: &Canvas) -> bool {
        self.canvas.shares_image(viewer)
    }

    /// Open the editor. Unsaved edits to another image have to be dealt with
    /// first, so the user is taken to them instead.
    pub fn edit(&self, job: Job) {
        let same_file = job.file.is_some() && job.file == *self.file.borrow();
        if self.canvas.is_dirty() && !same_file && !self.is_editing(job.viewer) {
            self.toast.info("Save or close this image first");
        } else if !self.canvas.is_dirty()
            && !self.is_editing(job.viewer)
            && let Some(image) = job.viewer.original()
        {
            self.toast.hide();
            self.status.show_name(job.name);
            *self.file.borrow_mut() = job.file;
            *self.folder.borrow_mut() = job.folder;
            self.canvas.put(image);
        }
        if !self.win.is_visible() {
            // Makes GNOME open it right over the main window. Once there, it
            // becomes independent, so that it can be maximized. The third
            // frame only comes after GNOME has shown the first one.
            let main = job.viewer.root.root().and_downcast::<gtk4::Window>();
            self.win.set_transient_for(main.as_ref());
            let frames = Cell::new(0);
            self.win.add_tick_callback(move |win, _| {
                frames.set(frames.get() + 1);
                if frames.get() < 3 {
                    return ControlFlow::Continue;
                }
                win.set_transient_for(None::<&gtk4::Window>);
                ControlFlow::Break
            });
        }
        self.win.present();
    }

    /// Close the editor and run `then`, unless the user wants to go back to
    /// unsaved edits.
    pub fn leave(self: &Rc<Self>, then: impl FnOnce() + 'static) {
        self.canvas.settle();
        if !self.canvas.is_dirty() {
            self.close();
            return then();
        }
        self.win.present();
        if self.asking.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let dialog = gtk4::AlertDialog::builder()
                .modal(true)
                .message("Save the changes to this image?")
                .detail("They will be lost if you don't save them.")
                .buttons(["Go back", "Don't save", "Save"])
                .cancel_button(0)
                .default_button(2)
                .build();
            let answer = dialog.choose_future(Some(&this.win)).await;
            this.asking.set(false);
            match answer {
                Ok(1) => {
                    this.close();
                    then();
                }
                Ok(2) => this.save(then),
                _ => {}
            }
        });
    }

    fn close(&self) {
        hide(&self.win);
        self.toast.hide();
        self.file.take();
        self.canvas.clear();
    }

    // --- Save and copy --------------------------------------------------------

    /// Save over the file, or ask for a place when there is none. Then close
    /// the editor and run `then`. When saving fails, the editor stays open.
    fn save(self: &Rc<Self>, then: impl FnOnce() + 'static) {
        self.finish_edits();
        let file = self.file.borrow().clone();
        match file {
            None => self.save_as(then),
            // Saving again could only make a JPEG worse.
            Some(path) if !self.canvas.is_dirty() && path.exists() => {
                self.close();
                then();
            }
            Some(path) => self.write(&path, then),
        }
    }

    fn save_as(self: &Rc<Self>, then: impl FnOnce() + 'static) {
        self.finish_edits();
        let this = self.clone();
        let folder = self.folder.borrow().clone();
        glib::spawn_future_local(async move {
            match ask_save_path(&this.win, &folder).await {
                Some(Ok(path)) if this.is_open() => this.write(&path, then),
                Some(Err(e)) => this.toast.error(e, ""),
                _ => {}
            }
        });
    }

    /// Whoever sees a crop frame expects only its inside in the file.
    fn finish_edits(&self) {
        self.canvas.settle();
        self.canvas.apply_crop();
    }

    fn write(&self, path: &Path, then: impl FnOnce()) {
        match self.canvas.save(path) {
            Ok(path) => {
                if let Some(saved) = self.saved.get() {
                    saved(path);
                }
                self.close();
                then();
            }
            Err(e) => {
                let place = path.display().to_string();
                self.toast.error(&format!("Not saved: {e}"), &place);
            }
        }
    }

    fn copy(&self) {
        self.finish_edits();
        match self.canvas.render(false) {
            Ok(pixbuf) => {
                let texture = gdk::Texture::for_pixbuf(&pixbuf);
                self.win.clipboard().set_texture(&texture);
                // An image without a file is safe once it was copied.
                if self.file.borrow().is_none() {
                    self.canvas.set_dirty(false);
                }
                self.toast.info("Copied");
            }
            Err(e) => self.toast.error("Not copied", &e),
        }
    }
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
