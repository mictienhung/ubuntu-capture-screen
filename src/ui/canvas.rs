//! The drawing area: view transform, mouse handling and text entry.

use super::frame::{self, Action};
use super::style_bar::{INK, MARKER};
use crate::document::Document;
use crate::export::{self, ImageFormat};
use crate::render;
use crate::shapes::{Color, Item, Kind, Point, Rect, Shape, Style, constrain};
use gtk4::cairo::{self, Context, ImageSurface};
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const DEFAULT_STYLE: Style = Style {
    color: INK[0].1,
    width: 4.0,
    font_size: 24.0,
    filled: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Shape(Kind),
    Pen,
    Text,
    Number,
    Crop,
}

enum Drag {
    Create {
        kind: Kind,
        start: Point,
    },
    Pen,
    Move {
        start: Point,
        original: Item,
    },
    Resize {
        handle: usize,
        original: Item,
    },
    /// The crop frame, in widget coordinates.
    Frame {
        action: Action,
        start: Point,
        /// What to go back to when this was only a click.
        before: Option<Rect>,
    },
    /// Text entry opens on release, so that the click does not close it again.
    Text {
        at: Point,
    },
}

struct Inner {
    image: Option<Image>,
    tool: Tool,
    /// Where cropping goes back to.
    previous_tool: Tool,
    /// The part of the image that cropping will keep once it is confirmed.
    crop_frame: Option<Rect>,
    style: Style,
    /// The marker has a color of its own; red marker is rarely wanted.
    marker_color: Color,
    /// Screen pixels per image pixel; `None` fits the window.
    zoom: Option<f64>,
    drag: Option<Drag>,
}

impl Inner {
    fn selected(&self) -> Option<&Item> {
        let (_, doc) = self.image.as_ref()?;
        doc.state.items.get(doc.selected?)
    }

    /// The look of whatever the tool draws next.
    fn next_style(&self) -> Style {
        let color = match self.tool {
            Tool::Shape(Kind::Highlight) => self.marker_color,
            _ => self.style.color,
        };
        Style {
            color,
            ..self.style
        }
    }
}

/// Maps image coordinates to widget coordinates.
#[derive(Clone, Copy)]
struct View {
    scale: f64,
    dx: f64,
    dy: f64,
}

impl View {
    fn to_widget(self, p: Point) -> Point {
        Point::new(p.x * self.scale + self.dx, p.y * self.scale + self.dy)
    }

    fn to_image(self, p: Point) -> Point {
        Point::new((p.x - self.dx) / self.scale, (p.y - self.dy) / self.scale)
    }

    fn rect_to_widget(self, r: Rect) -> Rect {
        let end = Point::new(r.x + r.w, r.y + r.h);
        Rect::from_points(self.to_widget(Point::new(r.x, r.y)), self.to_widget(end))
    }

    fn rect_to_image(self, r: Rect) -> Rect {
        let end = Point::new(r.x + r.w, r.y + r.h);
        Rect::from_points(self.to_image(Point::new(r.x, r.y)), self.to_image(end))
    }
}

const HANDLE: f64 = 5.0;
/// How close a click has to be, in widget pixels.
const GRAB: f64 = 8.0;

/// A screenshot and everything drawn on it.
pub type Image = (ImageSurface, Document);

pub fn new_image(pixbuf: &Pixbuf) -> Result<Image, String> {
    let surface = render::surface_from_pixbuf(pixbuf).map_err(|e| e.to_string())?;
    let doc = Document::new(pixbuf.width() as f64, pixbuf.height() as f64);
    Ok((surface, doc))
}

pub struct Canvas {
    pub root: gtk4::ScrolledWindow,
    area: gtk4::DrawingArea,
    inner: RefCell<Inner>,
    editing_text: Cell<bool>,
    /// Where the mouse is, and the name of the cursor it shows.
    pointer: Cell<Point>,
    cursor: Cell<&'static str>,
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Canvas {
    /// With [`Tool::Select`] and nothing drawn, it just shows an image.
    pub fn new(tool: Tool) -> Rc<Self> {
        let area = gtk4::DrawingArea::builder()
            .focusable(true)
            .hexpand(true)
            .vexpand(true)
            .build();
        let root = gtk4::ScrolledWindow::builder().child(&area).build();
        let canvas = Rc::new(Self {
            root,
            area,
            inner: RefCell::new(Inner {
                image: None,
                tool,
                previous_tool: Tool::Select,
                crop_frame: None,
                style: DEFAULT_STYLE,
                marker_color: MARKER[0].1,
                zoom: None,
                drag: None,
            }),
            editing_text: Cell::new(false),
            pointer: Cell::new(Point::new(0.0, 0.0)),
            cursor: Cell::new(""),
            changed: RefCell::new(None),
        });
        canvas.connect_events();
        canvas
    }

    fn connect_events(self: &Rc<Self>) {
        let this = self.clone();
        self.area.set_draw_func(move |_, cr, w, h| {
            if let Err(e) = this.draw(cr, w as f64, h as f64) {
                eprintln!("capture-screen: draw failed: {e}");
            }
        });

        // The zoom of a fitted image follows the size of the window. Labels must
        // not change while widgets are being laid out, hence the idle call.
        let this = self.clone();
        self.area.connect_resize(move |_, _, _| {
            let this = this.clone();
            glib::idle_add_local_once(move || this.refresh());
        });

        let drag = gtk4::GestureDrag::new();
        let this = self.clone();
        drag.connect_drag_begin(move |_, x, y| this.press(Point::new(x, y)));
        let this = self.clone();
        drag.connect_drag_update(move |g, dx, dy| {
            if let Some((x, y)) = g.start_point() {
                let shift = g.current_event_state().contains(ModifierType::SHIFT_MASK);
                this.motion(Point::new(x + dx, y + dy), shift);
            }
        });
        let this = self.clone();
        drag.connect_drag_end(move |_, _, _| this.release());
        self.area.add_controller(drag);

        let click = gtk4::GestureClick::new();
        let this = self.clone();
        click.connect_released(move |_, presses, x, y| {
            if presses == 2 {
                this.double_click(Point::new(x, y));
            }
        });
        self.area.add_controller(click);

        let hover = gtk4::EventControllerMotion::new();
        let this = self.clone();
        hover.connect_motion(move |_, x, y| {
            this.pointer.set(Point::new(x, y));
            this.update_cursor();
        });
        self.area.add_controller(hover);

        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let this = self.clone();
        scroll.connect_scroll(move |c, _, dy| {
            if !c.current_event_state().contains(ModifierType::CONTROL_MASK) {
                return Propagation::Proceed;
            }
            this.zoom_by(if dy < 0.0 { 1.1 } else { 1.0 / 1.1 });
            Propagation::Stop
        });
        self.root.add_controller(scroll);
    }

    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.changed.borrow_mut() = Some(Rc::new(f));
    }

    /// Take the keyboard focus.
    pub fn focus(&self) {
        self.area.grab_focus();
    }

    /// Redraw and tell the window. Must not be called while `inner` is borrowed.
    fn refresh(&self) {
        self.area.queue_draw();
        self.update_cursor();
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }

    // --- Document level operations -------------------------------------

    /// Show `image` in place of the current one.
    pub fn put(&self, image: Image) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.image = Some(image);
            inner.drag = None;
            inner.crop_frame = None;
        }
        self.set_zoom(None);
        self.area.grab_focus();
    }

    /// Let go of the image and everything drawn on it.
    pub fn clear(&self) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.image = None;
            inner.drag = None;
            inner.crop_frame = None;
        }
        self.refresh();
    }

    /// The image without anything drawn on it, to be edited elsewhere. The
    /// pixels are shared, as drawing never changes them.
    pub fn original(&self) -> Option<Image> {
        let inner = self.inner.borrow();
        let (surface, _) = inner.image.as_ref()?;
        let doc = Document::new(surface.width() as f64, surface.height() as f64);
        Some((surface.clone(), doc))
    }

    /// Whether this canvas works on an image from the `original` of the other.
    pub fn shares_image(&self, other: &Canvas) -> bool {
        let pixels = |canvas: &Canvas| {
            let inner = canvas.inner.borrow();
            inner.image.as_ref().map(|(s, _)| s.to_raw_none())
        };
        self.has_image() && pixels(self) == pixels(other)
    }

    /// End what is still in progress: a drag, or the writing of a text.
    pub fn settle(self: &Rc<Self>) {
        self.release();
        let mut next = self.area.first_child();
        while let Some(child) = next {
            next = child.next_sibling();
            if let Some(entry) = child.downcast_ref::<gtk4::Popover>() {
                entry.popdown();
            }
        }
    }

    /// Write the image with everything drawn on it. Returns the file, whose
    /// name may have got an extension.
    pub fn save(&self, path: &Path) -> Result<PathBuf, String> {
        let (path, format) = export::target(path)?;
        let pixbuf = self.render(format == ImageFormat::Jpeg)?;
        export::save(&pixbuf, &path, format)?;
        self.set_dirty(false);
        Ok(path)
    }

    pub fn render(&self, white: bool) -> Result<Pixbuf, String> {
        let inner = self.inner.borrow();
        let (base, doc) = inner.image.as_ref().ok_or("No image yet")?;
        let surface = render::flatten(base, &doc.state, white).map_err(|e| e.to_string())?;
        export::to_pixbuf(surface)
    }

    /// Run `f` on the document unless a drag or text entry is in progress.
    fn with_doc(&self, f: impl FnOnce(&mut Document)) {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.drag.is_some() || self.editing_text.get() {
                return;
            }
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            f(doc);
        }
        self.update_size();
        self.refresh();
    }

    fn query<T: Default>(&self, f: impl FnOnce(&Document) -> T) -> T {
        self.inner
            .borrow()
            .image
            .as_ref()
            .map(|(_, doc)| f(doc))
            .unwrap_or_default()
    }

    pub fn undo(&self) {
        // A crop frame is newer than any edit.
        if !self.drop_frame() {
            self.with_doc(Document::undo);
        }
    }

    pub fn redo(&self) {
        self.drop_frame();
        self.with_doc(Document::redo);
    }

    // --- Crop -------------------------------------------------------------

    /// Whether a crop frame waits for its confirmation.
    pub fn has_frame(&self) -> bool {
        self.inner.borrow().crop_frame.is_some()
    }

    fn drop_frame(&self) -> bool {
        let dropped = self.inner.borrow_mut().crop_frame.take().is_some();
        if dropped {
            self.refresh();
        }
        dropped
    }

    /// Crop to the frame and go back to the tool used before. Does nothing
    /// without a frame.
    pub fn apply_crop(self: &Rc<Self>) {
        if self.has_frame() {
            // It may still be dragged when this comes from the keyboard.
            self.release();
        }
        let frame = {
            let mut inner = self.inner.borrow_mut();
            let Some(frame) = inner.crop_frame.take() else {
                return;
            };
            inner.tool = inner.previous_tool;
            frame
        };
        self.with_doc(|doc| {
            doc.crop(frame);
        });
    }

    /// Give up the crop frame, or else the selection. False without either.
    pub fn step_back(&self) -> bool {
        if self.drop_frame() {
            return true;
        }
        let selected = self.inner.borrow().selected().is_some();
        if selected {
            self.with_doc(|doc| doc.selected = None);
        }
        selected
    }

    pub fn delete_selected(&self) {
        self.with_doc(Document::delete_selected);
    }

    pub fn set_dirty(&self, dirty: bool) {
        self.with_doc(|doc| doc.dirty = dirty);
    }

    pub fn has_image(&self) -> bool {
        self.inner.borrow().image.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.query(|d| d.dirty)
    }

    pub fn can_undo(&self) -> bool {
        self.has_frame() || self.query(Document::can_undo)
    }

    pub fn can_redo(&self) -> bool {
        self.query(Document::can_redo)
    }

    /// Size of the exported image.
    pub fn image_size(&self) -> (i32, i32) {
        self.query(|d| (d.state.crop.w as i32, d.state.crop.h as i32))
    }

    // --- Tool and style -------------------------------------------------

    pub fn tool(&self) -> Tool {
        self.inner.borrow().tool
    }

    pub fn set_tool(&self, tool: Tool) {
        {
            let mut inner = self.inner.borrow_mut();
            if tool == Tool::Crop && inner.tool != Tool::Crop {
                inner.previous_tool = inner.tool;
            }
            inner.tool = tool;
            inner.crop_frame = None;
            if matches!(inner.drag, Some(Drag::Frame { .. })) {
                inner.drag = None;
            }
        }
        self.with_doc(|doc| doc.selected = None);
    }

    /// What a change of style is for: the selected object, given as the tool
    /// that draws such objects, or else whatever the current tool draws next.
    pub fn subject(&self) -> (Tool, Style) {
        let inner = self.inner.borrow();
        match inner.selected() {
            Some(item) => (tool_for(&item.shape), item.style),
            None => (inner.tool, inner.next_style()),
        }
    }

    pub fn set_color(&self, color: Color) {
        let marker = self.subject().0 == Tool::Shape(Kind::Highlight);
        {
            let mut inner = self.inner.borrow_mut();
            if marker {
                inner.marker_color = color;
            } else {
                inner.style.color = color;
            }
        }
        self.restyle_selected(|s| s.color = color);
    }

    pub fn set_width(&self, width: f64) {
        self.inner.borrow_mut().style.width = width;
        self.restyle_selected(|s| s.width = width);
    }

    pub fn set_font_size(&self, size: f64) {
        self.inner.borrow_mut().style.font_size = size;
        self.restyle_selected(|s| s.font_size = size);
    }

    pub fn set_filled(&self, filled: bool) {
        self.inner.borrow_mut().style.filled = filled;
        self.restyle_selected(|s| s.filled = filled);
    }

    fn restyle_selected(&self, f: impl FnOnce(&mut Style)) {
        self.with_doc(|doc| {
            if let Some(i) = doc.selected {
                doc.begin();
                f(&mut doc.state.items[i].style);
                render::measure_text(&mut doc.state.items[i]);
                doc.commit();
            }
        });
    }

    // --- Zoom -------------------------------------------------------------

    pub fn set_zoom(&self, zoom: Option<f64>) {
        self.inner.borrow_mut().zoom = zoom.map(|z| z.clamp(0.1, 8.0));
        self.update_size();
        self.refresh();
    }

    pub fn zoom_by(&self, factor: f64) {
        if self.has_image() {
            self.set_zoom(Some(self.zoom() * factor));
        }
    }

    /// Current zoom, where 1.0 shows every image pixel as one screen pixel.
    pub fn zoom(&self) -> f64 {
        let crop = self.query(|d| Some(d.state.crop));
        crop.map_or(1.0, |c| {
            self.view(&self.inner.borrow(), c).scale * self.device_scale()
        })
    }

    fn device_scale(&self) -> f64 {
        self.area.scale_factor() as f64
    }

    fn view(&self, inner: &Inner, crop: Rect) -> View {
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        let native = 1.0 / self.device_scale();
        let scale = match inner.zoom {
            Some(zoom) => zoom * native,
            None => (w / crop.w).min(h / crop.h).min(native).max(0.01),
        };
        let margin = |outer: f64, size: f64| ((outer - size * scale) / 2.0).max(0.0).floor();
        View {
            scale,
            dx: margin(w, crop.w) - crop.x * scale,
            dy: margin(h, crop.h) - crop.y * scale,
        }
    }

    /// Ask for scrollbars when a fixed zoom does not fit.
    fn update_size(&self) {
        let zoom = self.inner.borrow().zoom;
        let crop = self.query(|d| Some(d.state.crop));
        let (w, h) = match (zoom, crop) {
            (Some(zoom), Some(crop)) => {
                let scale = zoom / self.device_scale();
                (
                    (crop.w * scale).ceil() as i32,
                    (crop.h * scale).ceil() as i32,
                )
            }
            _ => (0, 0),
        };
        self.area.set_content_width(w);
        self.area.set_content_height(h);
    }

    // --- Drawing ------------------------------------------------------------

    fn draw(&self, cr: &Context, w: f64, h: f64) -> Result<(), cairo::Error> {
        cr.set_source_rgb(0.18, 0.18, 0.2);
        cr.paint()?;
        let inner = self.inner.borrow();
        let Some((base, doc)) = &inner.image else {
            return Ok(());
        };
        let crop = doc.state.crop;
        let view = self.view(&inner, crop);

        cr.save()?;
        cr.translate(view.dx, view.dy);
        cr.scale(view.scale, view.scale);
        cr.rectangle(crop.x, crop.y, crop.w, crop.h);
        cr.clip();
        render::paint(cr, base, &doc.state)?;
        cr.restore()?;

        if let Some(item) = inner.selected() {
            draw_selection(cr, view, item)?;
        }
        if let Some(r) = inner.crop_frame {
            frame::draw(cr, (w, h), view.rect_to_widget(r), (r.w, r.h))?;
        }
        Ok(())
    }

    // --- Mouse ----------------------------------------------------------------

    fn update_cursor(&self) {
        let name = {
            let inner = self.inner.borrow();
            if inner.drag.is_some() {
                return;
            }
            self.cursor_at(&inner, self.pointer.get())
        };
        if self.cursor.replace(name) != name {
            self.area.set_cursor_from_name(Some(name));
        }
    }

    /// The cursor that announces what a drag from `at` would do.
    fn cursor_at(&self, inner: &Inner, at: Point) -> &'static str {
        let nothing = match inner.tool {
            Tool::Select => "default",
            _ => "crosshair",
        };
        let Some((_, doc)) = &inner.image else {
            return nothing;
        };
        let view = self.view(inner, doc.state.crop);
        if inner.tool == Tool::Crop {
            let frame = inner.crop_frame.map(|r| view.rect_to_widget(r));
            return frame::cursor(frame, at);
        }
        let Some(item) = inner.selected() else {
            return nothing;
        };
        if let Some(i) = handle_at(item, view, at) {
            let (handle, b) = (item.handles()[i], item.bounds());
            let (dx, dy) = (handle.x - b.x - b.w / 2.0, handle.y - b.y - b.h / 2.0);
            return if dx * dy < 0.0 {
                "nesw-resize"
            } else {
                "nwse-resize"
            };
        }
        if item.hit(view.to_image(at), GRAB / view.scale / 2.0) {
            "move"
        } else {
            nothing
        }
    }

    fn press(&self, at: Point) {
        self.area.grab_focus();
        if self.editing_text.get() {
            return;
        }
        {
            let mut inner = self.inner.borrow_mut();
            let Some(crop) = inner.image.as_ref().map(|(_, d)| d.state.crop) else {
                return;
            };
            let view = self.view(&inner, crop);
            let p = view.to_image(at);
            let (tool, style, before) = (inner.tool, inner.next_style(), inner.crop_frame);
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            // Finish a drag that lost its release event.
            doc.commit();
            // What was just drawn can be adjusted without changing the tool.
            let adjusted = match tool {
                Tool::Select | Tool::Crop => None,
                _ => adjust(doc, view, at),
            };
            let drag = match tool {
                _ if adjusted.is_some() => adjusted,
                Tool::Select => select(doc, view, at),
                Tool::Crop => Some(Drag::Frame {
                    action: Action::new(before.map(|r| view.rect_to_widget(r)), at),
                    start: at,
                    before,
                }),
                Tool::Text => Some(Drag::Text { at: p }),
                Tool::Shape(kind) => {
                    let shape = Shape::TwoPoint { kind, a: p, b: p };
                    add(doc, shape, style);
                    Some(Drag::Create { kind, start: p })
                }
                Tool::Pen => {
                    add(doc, Shape::Pen(vec![p]), style);
                    Some(Drag::Pen)
                }
                Tool::Number => {
                    let n = doc.next_number();
                    add(doc, Shape::Number { center: p, n }, style);
                    let original = doc.state.items[doc.state.items.len() - 1].clone();
                    doc.selected = Some(doc.state.items.len() - 1);
                    Some(Drag::Move { start: p, original })
                }
            };
            inner.drag = drag;
        }
        self.refresh();
    }

    fn motion(&self, at: Point, shift: bool) {
        {
            let mut guard = self.inner.borrow_mut();
            let inner = &mut *guard;
            let Some(crop) = inner.image.as_ref().map(|(_, d)| d.state.crop) else {
                return;
            };
            let view = self.view(inner, crop);
            let p = view.to_image(at);
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            let selected = doc.selected;
            match &mut inner.drag {
                Some(Drag::Create { kind, start }) => {
                    let to = if shift {
                        constrain(*kind, *start, p)
                    } else {
                        p
                    };
                    if let Some(Shape::TwoPoint { b, .. }) =
                        doc.state.items.last_mut().map(|i| &mut i.shape)
                    {
                        *b = to;
                    }
                }
                Some(Drag::Pen) => {
                    if let Some(Shape::Pen(points)) =
                        doc.state.items.last_mut().map(|i| &mut i.shape)
                    {
                        points.push(p);
                    }
                }
                Some(Drag::Move { start, original }) => {
                    if let Some(i) = selected {
                        let mut item = original.clone();
                        item.translate(p.x - start.x, p.y - start.y);
                        doc.state.items[i] = item;
                    }
                }
                Some(Drag::Resize { handle, original }) => {
                    if let Some(i) = selected {
                        let mut item = original.clone();
                        item.drag_handle(*handle, p);
                        doc.state.items[i] = item;
                    }
                }
                Some(Drag::Frame { action, start, .. }) => {
                    let bounds = view.rect_to_widget(crop);
                    let frame = action.apply(at.x - start.x, at.y - start.y, bounds);
                    inner.crop_frame = Some(view.rect_to_image(frame).round());
                }
                Some(Drag::Text { .. }) | None => return,
            }
        }
        self.area.queue_draw();
    }

    fn release(self: &Rc<Self>) {
        let mut text_at = None;
        {
            let mut guard = self.inner.borrow_mut();
            let inner = &mut *guard;
            let Some(drag) = inner.drag.take() else {
                return;
            };
            let Some(crop) = inner.image.as_ref().map(|(_, d)| d.state.crop) else {
                return;
            };
            let view = self.view(inner, crop);
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            match drag {
                Drag::Create { .. } => {
                    let bounds = doc.state.items.last().map(Item::bounds);
                    // A plain click is not a shape.
                    if bounds.is_none_or(|b| b.w.hypot(b.h) < 3.0) {
                        doc.cancel();
                    } else {
                        doc.selected = doc.state.items.len().checked_sub(1);
                    }
                }
                Drag::Move { start, original } => {
                    let item = doc.selected.and_then(|i| doc.state.items.get(i));
                    // A click on the text that was just written edits it.
                    if inner.tool == Tool::Text && item == Some(&original) {
                        text_at = Some(start);
                    }
                }
                Drag::Frame { before, .. } => {
                    let usable = |r| frame::is_usable(view.rect_to_widget(r));
                    if !inner.crop_frame.is_some_and(usable) {
                        inner.crop_frame = before;
                    }
                }
                Drag::Text { at } => text_at = Some(at),
                Drag::Pen | Drag::Resize { .. } => {}
            }
            doc.commit();
            // The next stroke often starts right beside the last one, where the
            // handles of a selection would get in its way.
            if matches!(inner.tool, Tool::Pen | Tool::Shape(Kind::Highlight)) {
                doc.selected = None;
            }
        }
        self.update_size();
        self.refresh();
        if let Some(at) = text_at {
            self.edit_text(at, true);
        }
    }

    fn double_click(self: &Rc<Self>, at: Point) {
        let tool = self.tool();
        if !matches!(tool, Tool::Select | Tool::Crop) {
            return;
        }
        self.release();
        let Some(crop) = self.query(|d| Some(d.state.crop)) else {
            return;
        };
        let (p, in_frame) = {
            let inner = self.inner.borrow();
            let p = self.view(&inner, crop).to_image(at);
            (p, inner.crop_frame.is_some_and(|r| r.contains(p)))
        };
        if in_frame {
            self.apply_crop();
        } else if tool == Tool::Select {
            self.edit_text(p, false);
        }
    }

    // --- Text entry -------------------------------------------------------------

    /// Edit the text item at `at`, or start a new one there. The entry is a real
    /// text view, so that input methods such as Unikey work as everywhere else.
    fn edit_text(self: &Rc<Self>, at: Point, create: bool) {
        if self.editing_text.get() {
            return;
        }
        let (index, initial, anchor) = {
            let mut inner = self.inner.borrow_mut();
            let style = inner.style;
            let Some(crop) = inner.image.as_ref().map(|(_, d)| d.state.crop) else {
                return;
            };
            let view = self.view(&inner, crop);
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            let existing = doc
                .hit_test(at, GRAB / view.scale)
                .filter(|i| matches!(doc.state.items[*i].shape, Shape::Text { .. }));
            let index = match existing {
                Some(i) => {
                    doc.begin();
                    i
                }
                None if create => {
                    let shape = Shape::Text {
                        pos: at,
                        text: String::new(),
                        size: (0.0, 0.0),
                    };
                    add(doc, shape, style);
                    let i = doc.state.items.len() - 1;
                    render::measure_text(&mut doc.state.items[i]);
                    i
                }
                None => return,
            };
            doc.selected = Some(index);
            let item = &doc.state.items[index];
            let Shape::Text { text, .. } = &item.shape else {
                return;
            };
            let b = item.bounds();
            let anchor = view.to_widget(Point::new(b.x, b.y + b.h));
            (index, text.clone(), anchor)
        };
        self.editing_text.set(true);

        let entry = gtk4::TextView::builder()
            .left_margin(6)
            .right_margin(6)
            .top_margin(6)
            .bottom_margin(6)
            .build();
        entry.buffer().set_text(&initial);
        let scroller = gtk4::ScrolledWindow::builder()
            .min_content_width(280)
            .min_content_height(80)
            .has_frame(true)
            .child(&entry)
            .build();
        let hint = gtk4::Label::new(Some("Ctrl+Enter: done   ·   Esc: cancel"));
        hint.add_css_class("dim-label");
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        content.append(&scroller);
        content.append(&hint);
        let popover = gtk4::Popover::builder().child(&content).build();
        popover.set_parent(&self.area);
        popover.set_position(gtk4::PositionType::Bottom);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(
            anchor.x as i32,
            anchor.y as i32,
            1,
            1,
        )));

        let this = self.clone();
        entry.buffer().connect_changed(move |buffer| {
            let (start, end) = buffer.bounds();
            let new = buffer.text(&start, &end, false).to_string();
            if let Some((_, doc)) = &mut this.inner.borrow_mut().image
                && let Some(item) = doc.state.items.get_mut(index)
            {
                if let Shape::Text { text, .. } = &mut item.shape {
                    *text = new;
                }
                render::measure_text(item);
            }
            this.area.queue_draw();
        });

        let cancelled = Rc::new(Cell::new(false));
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let (flag, target) = (cancelled.clone(), popover.downgrade());
        let area = self.area.clone();
        keys.connect_key_pressed(move |keys, key, _, state| {
            let control = state.contains(ModifierType::CONTROL_MASK);
            let done = control && matches!(key, Key::Return | Key::KP_Enter);
            let save = control && key.to_lower() == Key::s;
            if key != Key::Escape && !done && !save {
                return Propagation::Proceed;
            }
            flag.set(key == Key::Escape);
            if let Some(popover) = target.upgrade() {
                popover.popdown();
            }
            // The window does not get keys pressed in here by itself.
            if save && let Some(window) = area.root() {
                keys.forward(&window);
            }
            Propagation::Stop
        });
        entry.add_controller(keys);

        let this = self.clone();
        popover.connect_closed(move |popover| {
            this.finish_text(index, cancelled.get());
            // The popover is still in use during this signal.
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
        entry.grab_focus();
        self.refresh();
    }

    fn finish_text(&self, index: usize, cancelled: bool) {
        if !self.editing_text.replace(false) {
            return;
        }
        {
            let mut inner = self.inner.borrow_mut();
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            if cancelled {
                doc.cancel();
            } else {
                let empty = matches!(
                    doc.state.items.get(index).map(|i| &i.shape),
                    Some(Shape::Text { text, .. }) if text.trim().is_empty()
                );
                if empty {
                    doc.state.items.remove(index);
                    doc.selected = None;
                }
                doc.commit();
            }
        }
        self.area.grab_focus();
        self.refresh();
    }
}

fn add(doc: &mut Document, shape: Shape, style: Style) {
    doc.begin();
    doc.selected = None;
    doc.state.items.push(Item { shape, style });
}

/// The tool that draws shapes like this one.
fn tool_for(shape: &Shape) -> Tool {
    match shape {
        Shape::TwoPoint { kind, .. } => Tool::Shape(*kind),
        Shape::Pen(_) => Tool::Pen,
        Shape::Text { .. } => Tool::Text,
        Shape::Number { .. } => Tool::Number,
    }
}

/// The handle of `item` that the pointer grabs at `at`.
fn handle_at(item: &Item, view: View, at: Point) -> Option<usize> {
    let near = |h: &Point| view.to_widget(*h).distance(at) <= GRAB;
    item.handles().iter().position(near)
}

/// Resize the selected item, if `at` is on one of its handles.
fn resize(doc: &mut Document, view: View, at: Point) -> Option<Drag> {
    let original = doc.state.items.get(doc.selected?)?.clone();
    let handle = handle_at(&original, view, at)?;
    doc.begin();
    Some(Drag::Resize { handle, original })
}

/// Resize or move the selected item, if `at` is on its visible part.
fn adjust(doc: &mut Document, view: View, at: Point) -> Option<Drag> {
    resize(doc, view, at).or_else(|| {
        let original = doc.state.items.get(doc.selected?)?.clone();
        let start = view.to_image(at);
        if !original.hit(start, GRAB / view.scale / 2.0) {
            return None;
        }
        doc.begin();
        Some(Drag::Move { start, original })
    })
}

/// Resize the selected item, or else pick the item below the pointer.
fn select(doc: &mut Document, view: View, at: Point) -> Option<Drag> {
    resize(doc, view, at).or_else(|| {
        let start = view.to_image(at);
        doc.selected = doc.hit_test(start, GRAB / view.scale / 2.0);
        let original = doc.state.items[doc.selected?].clone();
        doc.begin();
        Some(Drag::Move { start, original })
    })
}

fn draw_selection(cr: &Context, view: View, item: &Item) -> Result<(), cairo::Error> {
    let blue = |cr: &Context| cr.set_source_rgb(0.2, 0.52, 0.89);
    let frame = view.rect_to_widget(item.bounds()).expand(3.0);
    cr.set_line_width(1.0);
    cr.set_dash(&[4.0, 3.0], 0.0);
    cr.rectangle(frame.x, frame.y, frame.w, frame.h);
    blue(cr);
    cr.stroke()?;
    cr.set_dash(&[], 0.0);
    for h in item.handles() {
        let h = view.to_widget(h);
        cr.new_sub_path();
        cr.arc(h.x, h.y, HANDLE, 0.0, std::f64::consts::TAU);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.fill_preserve()?;
        blue(cr);
        cr.set_line_width(2.0);
        cr.stroke()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::tests::two_point;

    /// A picture shown at half its size, away from the corner of the widget.
    const VIEW: View = View {
        scale: 0.5,
        dx: 10.0,
        dy: 20.0,
    };

    fn at(x: f64, y: f64) -> Point {
        VIEW.to_widget(Point::new(x, y))
    }

    fn selected(kind: Kind) -> Document {
        let mut doc = Document::new(800.0, 600.0);
        doc.state.items = vec![two_point(kind, (100.0, 100.0), (300.0, 200.0))];
        doc.selected = Some(0);
        doc
    }

    #[test]
    fn a_shape_is_adjusted_where_it_is_visible() {
        let mut doc = selected(Kind::Rect);
        let corner = adjust(&mut doc, VIEW, at(300.0, 200.0));
        assert!(matches!(corner, Some(Drag::Resize { handle: 2, .. })));
        let border = adjust(&mut doc, VIEW, at(200.0, 100.0));
        assert!(matches!(border, Some(Drag::Move { .. })));
        // Its empty inside and everything else are free for the next shape.
        for free in [at(200.0, 150.0), at(500.0, 400.0)] {
            assert!(adjust(&mut doc, VIEW, free).is_none());
        }
        doc.selected = None;
        assert!(adjust(&mut doc, VIEW, at(300.0, 200.0)).is_none());
    }

    #[test]
    fn selecting_prefers_the_topmost_object_over_moving() {
        let mut doc = selected(Kind::Pixelate);
        let line = two_point(Kind::Line, (100.0, 150.0), (300.0, 150.0));
        doc.state.items.push(line);
        assert!(select(&mut doc, VIEW, at(200.0, 150.0)).is_some());
        assert_eq!(doc.selected, Some(1));
        assert!(select(&mut doc, VIEW, at(500.0, 400.0)).is_none());
        assert_eq!(doc.selected, None);
    }

    #[test]
    fn views_map_rectangles_both_ways() {
        let r = Rect::new(100.0, 40.0, 60.0, 80.0);
        assert_eq!(VIEW.rect_to_widget(r), Rect::new(60.0, 40.0, 30.0, 40.0));
        assert_eq!(VIEW.rect_to_image(VIEW.rect_to_widget(r)), r);
    }
}
