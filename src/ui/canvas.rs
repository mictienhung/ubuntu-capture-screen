//! The drawing area: view transform, mouse handling and text entry.

use crate::document::Document;
use crate::export;
use crate::render;
use crate::shapes::{Color, Item, Kind, Point, Rect, Shape, Style, constrain};
use gtk4::cairo::{self, Context, ImageSurface};
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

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
    Crop {
        start: Point,
        to: Point,
    },
    /// Text entry opens on release, so that the click does not close it again.
    Text {
        at: Point,
    },
}

struct Inner {
    image: Option<Image>,
    tool: Tool,
    style: Style,
    /// The marker has a color of its own; red marker is rarely wanted.
    marker_color: Color,
    /// Screen pixels per image pixel; `None` fits the window.
    zoom: Option<f64>,
    drag: Option<Drag>,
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
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Canvas {
    pub fn new(style: Style) -> Rc<Self> {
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
                tool: Tool::Shape(Kind::Rect),
                style,
                marker_color: Color {
                    r: 1.0,
                    g: 0.92,
                    b: 0.2,
                    a: 1.0,
                },
                zoom: None,
                drag: None,
            }),
            editing_text: Cell::new(false),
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

    /// Redraw and tell the window. Must not be called while `inner` is borrowed.
    fn refresh(&self) {
        self.area.queue_draw();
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
        }
        self.set_zoom(None);
        self.area.grab_focus();
    }

    /// Hand out the current image with its undo history.
    pub fn take(&self) -> Option<Image> {
        let mut inner = self.inner.borrow_mut();
        inner.drag = None;
        let mut image = inner.image.take()?;
        image.1.commit();
        image.1.selected = None;
        Some(image)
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
        self.with_doc(Document::undo);
    }

    pub fn redo(&self) {
        self.with_doc(Document::redo);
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
        self.query(Document::can_undo)
    }

    pub fn can_redo(&self) -> bool {
        self.query(Document::can_redo)
    }

    /// Size of the exported image.
    pub fn image_size(&self) -> (i32, i32) {
        self.query(|d| (d.state.crop.w as i32, d.state.crop.h as i32))
    }

    // --- Tool and style -------------------------------------------------

    pub fn set_tool(&self, tool: Tool) {
        self.inner.borrow_mut().tool = tool;
        self.with_doc(|doc| doc.selected = None);
        let cursor = if tool == Tool::Select {
            "default"
        } else {
            "crosshair"
        };
        self.area.set_cursor_from_name(Some(cursor));
    }

    /// Color that the current tool draws with.
    pub fn color(&self) -> Color {
        let inner = self.inner.borrow();
        match inner.tool {
            Tool::Shape(Kind::Highlight) => inner.marker_color,
            _ => inner.style.color,
        }
    }

    pub fn set_color(&self, color: Color) {
        {
            let mut inner = self.inner.borrow_mut();
            match inner.tool {
                Tool::Shape(Kind::Highlight) => inner.marker_color = color,
                _ => inner.style.color = color,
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

        if let Some(item) = doc.selected.and_then(|i| doc.state.items.get(i)) {
            draw_selection(cr, view, item)?;
        }
        if let Some(Drag::Crop { start, to }) = &inner.drag {
            let (a, b) = (view.to_widget(*start), view.to_widget(*to));
            let r = Rect::from_points(a, b);
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            cr.rectangle(0.0, 0.0, w, h);
            cr.rectangle(r.x, r.y, r.w, r.h);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
            cr.fill()?;
            cr.rectangle(r.x, r.y, r.w, r.h);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(1.0);
            cr.stroke()?;
        }
        Ok(())
    }

    // --- Mouse ----------------------------------------------------------------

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
            let (tool, mut style) = (inner.tool, inner.style);
            if tool == Tool::Shape(Kind::Highlight) {
                style.color = inner.marker_color;
            }
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            // Finish a drag that lost its release event.
            doc.commit();
            let drag = match tool {
                Tool::Select => select(doc, view, at),
                Tool::Crop => Some(Drag::Crop { start: p, to: p }),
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
            let p = self.view(inner, crop).to_image(at);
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
                Some(Drag::Crop { to, .. }) => *to = p,
                Some(Drag::Text { .. }) | None => return,
            }
        }
        self.area.queue_draw();
    }

    fn release(self: &Rc<Self>) {
        let mut text_at = None;
        {
            let mut inner = self.inner.borrow_mut();
            let Some(drag) = inner.drag.take() else {
                return;
            };
            let keep_selection = inner.tool == Tool::Select;
            let Some((_, doc)) = &mut inner.image else {
                return;
            };
            match drag {
                Drag::Create { .. } => {
                    let bounds = doc.state.items.last().map(Item::bounds);
                    // A plain click is not a shape.
                    if bounds.is_none_or(|b| b.w.hypot(b.h) < 3.0) {
                        doc.cancel();
                    }
                }
                Drag::Crop { start, to } => {
                    doc.crop(Rect::from_points(start, to));
                }
                Drag::Text { at } => text_at = Some(at),
                Drag::Pen | Drag::Move { .. } | Drag::Resize { .. } => {}
            }
            doc.commit();
            if !keep_selection {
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
        if self.inner.borrow().tool != Tool::Select {
            return;
        }
        self.release();
        let crop = self.query(|d| Some(d.state.crop));
        if let Some(crop) = crop {
            let p = self.view(&self.inner.borrow(), crop).to_image(at);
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
        keys.connect_key_pressed(move |_, key, _, state| {
            let done = matches!(key, Key::Return | Key::KP_Enter)
                && state.contains(ModifierType::CONTROL_MASK);
            if key != Key::Escape && !done {
                return Propagation::Proceed;
            }
            flag.set(key == Key::Escape);
            if let Some(popover) = target.upgrade() {
                popover.popdown();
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
            let keep_selection = inner.tool == Tool::Select;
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
            if !keep_selection {
                doc.selected = None;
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

/// Pick a handle of the selected item, or else the item below the pointer.
fn select(doc: &mut Document, view: View, at: Point) -> Option<Drag> {
    if let Some(item) = doc.selected.and_then(|i| doc.state.items.get(i)) {
        let near = |h: &Point| view.to_widget(*h).distance(at) <= GRAB;
        if let Some(handle) = item.handles().iter().position(near) {
            let original = item.clone();
            doc.begin();
            return Some(Drag::Resize { handle, original });
        }
    }
    let p = view.to_image(at);
    doc.selected = doc.hit_test(p, GRAB / view.scale / 2.0);
    let original = doc.state.items[doc.selected?].clone();
    doc.begin();
    Some(Drag::Move { start: p, original })
}

fn draw_selection(cr: &Context, view: View, item: &Item) -> Result<(), cairo::Error> {
    let blue = |cr: &Context| cr.set_source_rgb(0.2, 0.52, 0.89);
    let b = item.bounds();
    let a = view.to_widget(Point::new(b.x, b.y));
    let c = view.to_widget(Point::new(b.x + b.w, b.y + b.h));
    let frame = Rect::from_points(a, c).expand(3.0);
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
