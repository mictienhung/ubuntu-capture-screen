//! The part of the tool bar that sets the look of shapes. It only shows what
//! matters for the selected object, or else for the tool in use.

use super::canvas::{Canvas, Tool};
use crate::shapes::{Color, Kind};
use gtk4::cairo::{self, Context};
use gtk4::gdk::{self, EventType, Key, ModifierType};
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use std::cell::Cell;
use std::f64::consts::TAU;
use std::rc::Rc;

/// The first color of each palette is the one to start with.
pub const INK: [(&str, Color); 8] = [
    ("Red", rgb(230, 26, 36)),
    ("Orange", rgb(255, 120, 0)),
    ("Yellow", rgb(246, 211, 45)),
    ("Green", rgb(38, 162, 105)),
    ("Blue", rgb(28, 113, 216)),
    ("Purple", rgb(145, 65, 172)),
    ("Black", rgb(0, 0, 0)),
    ("White", rgb(255, 255, 255)),
];
/// Text has to stay readable below the marker.
pub const MARKER: [(&str, Color); 6] = [
    ("Yellow", rgb(255, 235, 51)),
    ("Green", rgb(143, 240, 164)),
    ("Blue", rgb(153, 193, 241)),
    ("Pink", rgb(255, 170, 210)),
    ("Orange", rgb(255, 190, 111)),
    ("Purple", rgb(225, 180, 240)),
];

/// With these, the whole tool bar fits into half of a 1920 pixels wide screen.
const STYLE: &str = "
button.tool { min-width: 20px; padding-left: 6px; padding-right: 6px; }
button.swatch { min-width: 0; min-height: 0; padding: 0; }
spinbutton.number > button { min-width: 16px; padding-left: 5px; padding-right: 5px; }
";
const SWATCH: f64 = 24.0;

pub struct StyleBar {
    pub root: gtk4::Box,
    canvas: Rc<Canvas>,
    ink: gtk4::Box,
    marker: gtk4::Box,
    custom: gtk4::Button,
    swatches: Vec<gtk4::DrawingArea>,
    width: Number,
    size: Number,
    fill: gtk4::ToggleButton,
    crop_hint: gtk4::Label,
    crop_buttons: gtk4::Box,
    /// The color in use, whose swatch gets a ring.
    color: Rc<Cell<Color>>,
    /// Set while the controls follow the canvas instead of changing it.
    following: Rc<Cell<bool>>,
}

/// A number with its name.
struct Number {
    root: gtk4::Box,
    label: gtk4::Label,
    spin: gtk4::SpinButton,
}

impl StyleBar {
    pub fn new(canvas: &Rc<Canvas>) -> Self {
        super::add_css(STYLE);
        let color = Rc::new(Cell::new(INK[0].1));
        let following = Rc::new(Cell::new(false));
        let mut swatches = Vec::new();
        let mut palette = |colors: &[(&str, Color)]| {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            for (name, own) in colors {
                let (button, area) = swatch(name, &color, Some(*own));
                let (canvas, own) = (canvas.clone(), *own);
                button.connect_clicked(move |_| canvas.set_color(own));
                row.append(&button);
                swatches.push(area);
            }
            row
        };
        let (ink, marker) = (palette(&INK), palette(&MARKER));
        let (custom, area) = swatch("Other color…", &color, None);
        swatches.push(area);
        let target = canvas.clone();
        custom.connect_clicked(move |button| choose_color(button, &target));

        let number = |label: &str, range: (f64, f64), set: fn(&Canvas, f64)| {
            let spin = gtk4::SpinButton::with_range(range.0, range.1, 1.0);
            spin.set_width_chars(2);
            spin.add_css_class("number");
            // Whatever is no number leaves the old one in place.
            spin.connect_input(|spin| Some(Ok(spin.text().parse().unwrap_or(spin.value()))));
            hand_back_focus(&spin, canvas);
            let (canvas, following) = (canvas.clone(), following.clone());
            spin.connect_value_changed(move |spin| {
                if !following.get() {
                    set(&canvas, spin.value());
                }
            });
            let label = gtk4::Label::new(Some(label));
            let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            root.append(&label);
            root.append(&spin);
            Number { root, label, spin }
        };
        let width = number("Width", (1.0, 40.0), Canvas::set_width);
        let size = number("Size", (8.0, 200.0), Canvas::set_font_size);
        size.spin.set_tooltip_text(Some("Text size"));

        let fill = gtk4::ToggleButton::builder()
            .label("Fill")
            .tooltip_text("Fill rectangles and ellipses. Use it to fully hide sensitive content.")
            .focus_on_click(false)
            .build();
        let (target, guard) = (canvas.clone(), following.clone());
        fill.connect_toggled(move |button| {
            if !guard.get() {
                target.set_filled(button.is_active());
            }
        });

        let crop_hint = gtk4::Label::new(Some("Drag over the part to keep"));
        crop_hint.add_css_class("dim-label");
        let button = |label: &str, tip: &str| {
            gtk4::Button::builder()
                .label(label)
                .tooltip_text(tip)
                .focus_on_click(false)
                .build()
        };
        let cancel = button("Cancel", "Drop the frame (Esc)");
        let target = canvas.clone();
        cancel.connect_clicked(move |_| {
            target.step_back();
        });
        let crop = button("Crop", "Keep only what is inside the frame (Enter)");
        crop.add_css_class("suggested-action");
        let target = canvas.clone();
        crop.connect_clicked(move |_| target.apply_crop());
        let crop_buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        crop_buttons.append(&cancel);
        crop_buttons.append(&crop);

        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let colors = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        for row in [ink.upcast_ref::<gtk4::Widget>(), marker.upcast_ref()] {
            colors.append(row);
        }
        colors.append(&custom);
        root.append(&colors);
        root.append(&width.root);
        root.append(&size.root);
        root.append(&fill);
        root.append(&crop_hint);
        root.append(&crop_buttons);
        let this = Self {
            root,
            canvas: canvas.clone(),
            ink,
            marker,
            custom,
            swatches,
            width,
            size,
            fill,
            crop_hint,
            crop_buttons,
            color,
            following,
        };
        this.follow();
        this
    }

    /// Show the controls and values of whatever a change would apply to.
    pub fn follow(&self) {
        let (tool, style) = self.canvas.subject();
        let framed = self.canvas.has_frame();
        let closed = matches!(tool, Tool::Shape(Kind::Rect | Kind::Ellipse));
        let stroke = matches!(tool, Tool::Pen | Tool::Shape(Kind::Line | Kind::Arrow));
        let marker = tool == Tool::Shape(Kind::Highlight);
        let pixelate = tool == Tool::Shape(Kind::Pixelate);
        let text = matches!(tool, Tool::Text | Tool::Number);

        self.ink.set_visible(closed || stroke || text);
        self.marker.set_visible(marker);
        self.custom.set_visible(closed || stroke || text || marker);
        self.width.root.set_visible(closed || stroke || pixelate);
        self.size.root.set_visible(text);
        self.fill.set_visible(closed);
        self.crop_hint.set_visible(tool == Tool::Crop && !framed);
        self.crop_buttons.set_visible(framed);

        let (label, tip) = if pixelate {
            ("Strength", "Size of the blocks")
        } else {
            ("Width", "Line width")
        };
        self.width.label.set_text(label);
        self.width.spin.set_tooltip_text(Some(tip));
        // Filled shapes have no outline.
        self.width.root.set_sensitive(!(closed && style.filled));

        self.following.set(true);
        for (number, value) in [(&self.width, style.width), (&self.size, style.font_size)] {
            // Setting the same value would undo what is being typed.
            if number.spin.value() != value {
                number.spin.set_value(value);
            }
        }
        self.fill.set_active(style.filled);
        self.following.set(false);

        if self.color.replace(style.color) != style.color {
            for swatch in &self.swatches {
                swatch.queue_draw();
            }
        }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color {
        r: r as f64 / 255.0,
        g: g as f64 / 255.0,
        b: b as f64 / 255.0,
        a: 1.0,
    }
}

/// Return the focus from a number box to the image, where the shortcuts work:
/// Ctrl+C then copies the image and not the number.
fn hand_back_focus(spin: &gtk4::SpinButton, canvas: &Rc<Canvas>) {
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let target = canvas.clone();
    keys.connect_key_pressed(move |keys, key, _, state| {
        let modifiers = ModifierType::CONTROL_MASK | ModifierType::ALT_MASK;
        let letter = key.to_unicode().is_some_and(char::is_alphabetic);
        if matches!(key, Key::Return | Key::KP_Enter) {
            // Leaving the box applies the number.
            target.focus();
        } else if letter && !state.intersects(modifiers) {
            // Letters switch the tool, also from in here.
            target.focus();
            if let Some(window) = keys.widget().and_then(|w| w.root()) {
                keys.forward(&window);
            }
        } else {
            return Propagation::Proceed;
        }
        Propagation::Stop
    });
    spin.add_controller(keys);

    // Its buttons take the focus while they are pressed.
    let mut next = spin.first_child();
    while let Some(child) = next {
        next = child.next_sibling();
        if !child.is::<gtk4::Button>() {
            continue;
        }
        let events = gtk4::EventControllerLegacy::new();
        events.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let target = canvas.clone();
        events.connect_event(move |_, event| {
            if matches!(
                event.event_type(),
                EventType::ButtonRelease | EventType::TouchEnd
            ) {
                let target = target.clone();
                glib::idle_add_local_once(move || target.focus());
            }
            Propagation::Proceed
        });
        child.add_controller(events);
    }
}

fn in_palettes(color: Color) -> bool {
    INK.iter().chain(&MARKER).any(|(_, c)| *c == color)
}

/// A button for one color, or for all others when it has none of its `own`.
fn swatch(
    name: &str,
    in_use: &Rc<Cell<Color>>,
    own: Option<Color>,
) -> (gtk4::Button, gtk4::DrawingArea) {
    let area = gtk4::DrawingArea::builder()
        .content_width(SWATCH as i32)
        .content_height(SWATCH as i32)
        .valign(gtk4::Align::Center)
        .build();
    let in_use = in_use.clone();
    area.set_draw_func(move |area, cr, _, _| {
        let color = in_use.get();
        let disc = own.or((!in_palettes(color)).then_some(color));
        let c = area.color();
        let foreground = (c.red() as f64, c.green() as f64, c.blue() as f64);
        let _ = draw_swatch(cr, disc, disc == Some(color), foreground);
    });
    let button = gtk4::Button::builder()
        .child(&area)
        .tooltip_text(name)
        .focus_on_click(false)
        .build();
    button.add_css_class("flat");
    button.add_css_class("swatch");
    (button, area)
}

fn draw_swatch(
    cr: &Context,
    disc: Option<Color>,
    in_use: bool,
    (r, g, b): (f64, f64, f64),
) -> Result<(), cairo::Error> {
    let middle = SWATCH / 2.0;
    let Some(c) = disc else {
        cr.set_source_rgb(r, g, b);
        cr.set_line_width(2.0);
        for (x, y) in [(5.0, 0.0), (0.0, 5.0)] {
            cr.move_to(middle - x, middle - y);
            cr.line_to(middle + x, middle + y);
        }
        return cr.stroke();
    };
    cr.arc(middle, middle, 7.0, 0.0, TAU);
    cr.set_source_rgba(c.r, c.g, c.b, c.a);
    cr.fill_preserve()?;
    // Black and white would vanish on a tool bar of the same color.
    cr.set_source_rgba(0.5, 0.5, 0.5, 0.8);
    cr.set_line_width(1.0);
    cr.stroke()?;
    if in_use {
        cr.arc(middle, middle, 10.5, 0.0, TAU);
        cr.set_source_rgb(r, g, b);
        cr.set_line_width(2.0);
        cr.stroke()?;
    }
    Ok(())
}

fn choose_color(button: &gtk4::Button, canvas: &Rc<Canvas>) {
    let parent = button.root().and_downcast::<gtk4::Window>();
    let c = canvas.subject().1.color;
    let initial = gdk::RGBA::new(c.r as f32, c.g as f32, c.b as f32, c.a as f32);
    let canvas = canvas.clone();
    glib::spawn_future_local(async move {
        let dialog = gtk4::ColorDialog::builder().title("Color").build();
        // An error here only means that the dialog was closed.
        if let Ok(c) = dialog
            .choose_rgba_future(parent.as_ref(), Some(&initial))
            .await
        {
            canvas.set_color(Color {
                r: c.red() as f64,
                g: c.green() as f64,
                b: c.blue() as f64,
                a: c.alpha() as f64,
            });
        }
    });
}
