//! Full screen area picker: shows the frozen screenshot, lets the user drag an
//! area and adjust it, and only captures after a confirmation.

use super::frame::{self, Action};
use crate::shapes::{Point, Rect};
use gtk4::gdk::{self, Key};
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Space between the area and its buttons.
const GAP: f64 = 10.0;

type Done = Box<dyn FnOnce(Option<Pixbuf>)>;

/// The selected area in widget coordinates, and the screen it is on.
type Selection = Option<(usize, Rect)>;

/// The overlay on one monitor.
struct Screen {
    window: gtk4::Window,
    shade: gtk4::DrawingArea,
    buttons: gtk4::Box,
    shot: Pixbuf,
}

impl Screen {
    fn size(&self) -> (f64, f64) {
        (self.shade.width() as f64, self.shade.height() as f64)
    }

    fn to_pixels(&self, r: Rect) -> Rect {
        let image = (self.shot.width() as f64, self.shot.height() as f64);
        to_image(r, self.size(), image)
    }

    /// Below the area at its right end, or inside it when there is no room.
    fn place_buttons(&self, r: Rect) {
        self.buttons.set_margin_start(0);
        self.buttons.set_margin_top(0);
        self.buttons.set_visible(true);
        let natural = |o| self.buttons.measure(o, -1).1 as f64;
        let w = natural(gtk4::Orientation::Horizontal);
        let h = natural(gtk4::Orientation::Vertical);
        let (x, y) = button_position(r, (w, h), self.size());
        self.buttons.set_margin_start(x as i32);
        self.buttons.set_margin_top(y as i32);
    }
}

struct Picker {
    screens: RefCell<Vec<Screen>>,
    selection: Cell<Selection>,
    /// The drag in progress and the selection to go back to if it fails.
    drag: Cell<Option<(Action, Selection)>>,
    done: RefCell<Option<Done>>,
}

impl Picker {
    /// Close every overlay and report the result, once.
    fn finish(self: &Rc<Self>, result: Option<Pixbuf>) {
        let Some(done) = self.done.borrow_mut().take() else {
            return;
        };
        let this = self.clone();
        // The overlays are still handling the event that ended the selection.
        glib::idle_add_local_once(move || {
            for screen in this.screens.take() {
                screen.window.destroy();
            }
            done(result);
        });
    }

    /// Capture the selected area, if there is one.
    fn confirm(self: &Rc<Self>) {
        let area = self.selection.get().and_then(|(index, r)| {
            let screens = self.screens.borrow();
            let screen = screens.get(index)?;
            let part = screen.to_pixels(r);
            (part.w >= 2.0 && part.h >= 2.0).then(|| crop(&screen.shot, part))
        });
        if area.is_some() {
            self.finish(area);
        }
    }

    fn selection_on(&self, index: usize) -> Option<Rect> {
        self.selection.get().filter(|s| s.0 == index).map(|s| s.1)
    }

    fn press(&self, index: usize, at: Point) {
        let action = Action::new(self.selection_on(index), at);
        self.drag.set(Some((action, self.selection.get())));
        self.refresh();
    }

    fn motion(&self, index: usize, dx: f64, dy: f64) {
        let Some((action, _)) = self.drag.get() else {
            return;
        };
        let Some((w, h)) = self.screens.borrow().get(index).map(Screen::size) else {
            return;
        };
        let area = action.apply(dx, dy, Rect::new(0.0, 0.0, w, h));
        self.selection.set(Some((index, area)));
        self.refresh();
    }

    fn release(&self) {
        let Some((_, before)) = self.drag.take() else {
            return;
        };
        let usable = |(_, r)| frame::is_usable(r);
        if !self.selection.get().is_some_and(usable) {
            self.selection.set(before);
        }
        self.refresh();
    }

    /// Redraw, and show the buttons beside a finished selection.
    fn refresh(&self) {
        for (index, screen) in self.screens.borrow().iter().enumerate() {
            screen.shade.queue_draw();
            match self.selection_on(index) {
                Some(r) if self.drag.get().is_none() => screen.place_buttons(r),
                _ => screen.buttons.set_visible(false),
            }
        }
    }
}

/// Let the user select an area of `shot`, a picture of all monitors.
/// `done` gets `None` when the user cancels.
pub fn pick(app: &gtk4::Application, shot: &Pixbuf, done: impl FnOnce(Option<Pixbuf>) + 'static) {
    let picker = Rc::new(Picker {
        screens: RefCell::default(),
        selection: Cell::new(None),
        drag: Cell::new(None),
        done: RefCell::new(Some(Box::new(done))),
    });
    let monitors: Vec<gdk::Monitor> = gdk::Display::default()
        .map(|d| d.monitors().iter().flatten().collect())
        .unwrap_or_default();
    let places: Vec<Rect> = monitors.iter().map(|m| to_rect(m.geometry())).collect();
    let size = (shot.width() as f64, shot.height() as f64);
    for (monitor, place) in monitors.iter().zip(&places) {
        let part = image_part(*place, &places, size);
        if part.w >= 1.0 && part.h >= 1.0 {
            let index = picker.screens.borrow().len();
            let screen = overlay(app, &picker, index, crop(shot, part));
            let window = screen.window.clone();
            picker.screens.borrow_mut().push(screen);
            window.fullscreen_on_monitor(monitor);
            window.present();
        }
    }
    if picker.screens.borrow().is_empty() {
        picker.finish(None);
    }
}

fn overlay(app: &gtk4::Application, picker: &Rc<Picker>, index: usize, shot: Pixbuf) -> Screen {
    let picture = gtk4::Picture::for_paintable(&gdk::Texture::for_pixbuf(&shot));
    picture.set_content_fit(gtk4::ContentFit::Fill);
    let shade = gtk4::DrawingArea::new();
    shade.set_cursor_from_name(Some("crosshair"));
    let buttons = action_buttons(picker);
    let layers = gtk4::Overlay::builder().child(&picture).build();
    layers.add_overlay(&shade);
    layers.add_overlay(&buttons);
    let window = gtk4::Window::builder()
        .application(app)
        .title("Select area")
        .decorated(false)
        .child(&layers)
        .build();

    let this = picker.clone();
    shade.set_draw_func(move |_, cr, w, h| {
        let selection = this.selection_on(index).and_then(|r| {
            let pixels = this.screens.borrow().get(index)?.to_pixels(r);
            Some((r, pixels))
        });
        let size = (w as f64, h as f64);
        let drawn = match selection {
            Some((r, pixels)) => frame::draw(cr, size, r, (pixels.w, pixels.h)),
            None => frame::draw_shade(cr, size, None).and_then(|()| {
                let hint = "Drag to select an area   ·   Enter: capture   ·   Esc: cancel";
                frame::draw_label(cr, hint, size.0 / 2.0, 60.0, 18.0)
            }),
        };
        if let Err(e) = drawn {
            eprintln!("capture-screen: draw failed: {e}");
        }
    });

    let drag = gtk4::GestureDrag::new();
    let this = picker.clone();
    drag.connect_drag_begin(move |_, x, y| this.press(index, Point::new(x, y)));
    let this = picker.clone();
    drag.connect_drag_update(move |_, dx, dy| this.motion(index, dx, dy));
    let this = picker.clone();
    drag.connect_drag_end(move |_, _, _| this.release());
    shade.add_controller(drag);

    let hover = gtk4::EventControllerMotion::new();
    let this = picker.clone();
    // Reach the shade through its controller: a clone held in here would keep
    // the shade alive after the picker closes.
    hover.connect_motion(move |hover, x, y| {
        if let (None, Some(shade)) = (this.drag.get(), hover.widget()) {
            let cursor = frame::cursor(this.selection_on(index), Point::new(x, y));
            shade.set_cursor_from_name(Some(cursor));
        }
    });
    shade.add_controller(hover);

    let double = gtk4::GestureClick::new();
    let this = picker.clone();
    double.connect_released(move |_, presses, x, y| {
        let inside = |r: Rect| r.contains(Point::new(x, y));
        if presses == 2 && this.selection_on(index).is_some_and(inside) {
            this.confirm();
        }
    });
    shade.add_controller(double);

    let right = gtk4::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    let this = picker.clone();
    right.connect_pressed(move |_, _, _, _| this.finish(None));
    shade.add_controller(right);

    let keys = gtk4::EventControllerKey::new();
    let this = picker.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        match key {
            Key::Escape => this.finish(None),
            Key::Return | Key::KP_Enter => this.confirm(),
            _ => return Propagation::Proceed,
        }
        Propagation::Stop
    });
    window.add_controller(keys);

    let this = picker.clone();
    window.connect_close_request(move |_| {
        this.finish(None);
        Propagation::Stop
    });
    Screen {
        window,
        shade,
        buttons,
        shot,
    }
}

fn action_buttons(picker: &Rc<Picker>) -> gtk4::Box {
    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    buttons.set_halign(gtk4::Align::Start);
    buttons.set_valign(gtk4::Align::Start);
    buttons.set_visible(false);
    let add = |label: &str, tip: &str, f: fn(&Rc<Picker>)| {
        // Without focus, Enter always reaches the window.
        let button = gtk4::Button::builder()
            .label(label)
            .tooltip_text(tip)
            .can_focus(false)
            .build();
        let this = picker.clone();
        button.connect_clicked(move |_| f(&this));
        buttons.append(&button);
        button
    };
    add("Cancel", "Esc", |p| p.finish(None));
    add("Capture", "Enter", |p| p.confirm()).add_css_class("suggested-action");
    buttons
}

fn button_position(r: Rect, (bw, bh): (f64, f64), (w, h): (f64, f64)) -> (f64, f64) {
    let x = (r.x + r.w - bw).clamp(0.0, (w - bw).max(0.0));
    let below = r.y + r.h + GAP;
    let y = if below + bh <= h {
        below
    } else {
        (r.y + r.h - bh - GAP).max(0.0)
    };
    (x, y)
}

fn to_rect(r: gdk::Rectangle) -> Rect {
    Rect::new(
        r.x() as f64,
        r.y() as f64,
        r.width() as f64,
        r.height() as f64,
    )
}

fn crop(image: &Pixbuf, r: Rect) -> Pixbuf {
    image.new_subpixbuf(r.x as i32, r.y as i32, r.w as i32, r.h as i32)
}

/// The part of the screenshot that `monitor` shows. The screenshot spans the
/// bounding box of all monitors, possibly at a higher resolution.
fn image_part(monitor: Rect, all: &[Rect], image: (f64, f64)) -> Rect {
    let left = all.iter().map(|m| m.x).fold(f64::INFINITY, f64::min);
    let top = all.iter().map(|m| m.y).fold(f64::INFINITY, f64::min);
    let right = all
        .iter()
        .map(|m| m.x + m.w)
        .fold(f64::NEG_INFINITY, f64::max);
    let bottom = all
        .iter()
        .map(|m| m.y + m.h)
        .fold(f64::NEG_INFINITY, f64::max);
    let local = Rect::new(monitor.x - left, monitor.y - top, monitor.w, monitor.h);
    to_image(local, (right - left, bottom - top), image)
}

/// Scale `r` from a widget of size `from` to whole pixels of an image of size `to`.
fn to_image(r: Rect, from: (f64, f64), to: (f64, f64)) -> Rect {
    let (sx, sy) = (to.0 / from.0.max(1.0), to.1 / from.1.max(1.0));
    let (left, top) = ((r.x * sx).round(), (r.y * sy).round());
    let (right, bottom) = (((r.x + r.w) * sx).round(), ((r.y + r.h) * sy).round());
    Rect::new(left, top, right - left, bottom - top).intersect(Rect::new(0.0, 0.0, to.0, to.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_maps_to_whole_image_pixels_inside_the_image() {
        let map = |r| to_image(r, (1000.0, 500.0), (2000.0, 1000.0));
        assert_eq!(
            map(Rect::new(10.0, 20.0, 30.2, 40.0)),
            Rect::new(20.0, 40.0, 60.0, 80.0)
        );
        // Dragging can leave the monitor.
        assert_eq!(
            map(Rect::new(-50.0, 450.0, 100.0, 90.0)),
            Rect::new(0.0, 900.0, 100.0, 100.0)
        );
        assert_eq!(map(Rect::new(1200.0, 0.0, 50.0, 50.0)).w, 0.0);
    }

    #[test]
    fn each_monitor_gets_its_own_part() {
        let single = [Rect::new(0.0, 0.0, 1280.0, 720.0)];
        let whole = image_part(single[0], &single, (2560.0, 1440.0));
        assert_eq!(whole, Rect::new(0.0, 0.0, 2560.0, 1440.0));

        let two = [
            Rect::new(0.0, 0.0, 1920.0, 1080.0),
            Rect::new(1920.0, 200.0, 1280.0, 720.0),
        ];
        let second = image_part(two[1], &two, (3200.0, 1080.0));
        assert_eq!(second, two[1]);
    }

    #[test]
    fn buttons_stay_on_the_screen() {
        let (size, screen) = ((120.0, 34.0), (400.0, 300.0));
        let place = |r| button_position(r, size, screen);
        assert_eq!(place(Rect::new(100.0, 50.0, 200.0, 100.0)), (180.0, 160.0));
        assert_eq!(place(Rect::new(0.0, 0.0, 400.0, 300.0)), (280.0, 256.0));
        assert_eq!(place(Rect::new(0.0, 50.0, 20.0, 20.0)), (0.0, 80.0));
    }
}
