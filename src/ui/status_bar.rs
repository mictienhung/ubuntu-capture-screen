//! The line below an image: its size, its name and how large it is shown.

use super::canvas::Canvas;
use super::{bar, file_name, icon_button};
use gtk4::gdk::Key;
use gtk4::pango;
use gtk4::prelude::*;
use std::path::Path;
use std::rc::Rc;

pub struct StatusBar {
    pub root: gtk4::Box,
    canvas: Rc<Canvas>,
    size: gtk4::Label,
    name: gtk4::Label,
    zoom: gtk4::Label,
}

impl StatusBar {
    pub fn new(canvas: &Rc<Canvas>) -> Self {
        let size = gtk4::Label::new(None);
        let name = gtk4::Label::builder()
            .ellipsize(pango::EllipsizeMode::Middle)
            .xalign(0.0)
            .hexpand(true)
            .build();
        let zoom = gtk4::Label::builder().width_chars(5).build();
        let fit = gtk4::Button::builder()
            .child(&zoom)
            .tooltip_text("Fit to window (0)")
            .focus_on_click(false)
            .build();
        type Action = fn(&Canvas);
        let buttons: [(gtk4::Button, Action); 3] = [
            (icon_button("zoom-out-symbolic", "Zoom out (-)"), |c| {
                c.zoom_by(0.8)
            }),
            (fit, |c| c.set_zoom(None)),
            (icon_button("zoom-in-symbolic", "Zoom in (+)"), |c| {
                c.zoom_by(1.25)
            }),
        ];
        let group = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        for (button, action) in buttons {
            let canvas = canvas.clone();
            button.connect_clicked(move |_| action(&canvas));
            button.add_css_class("flat");
            group.append(&button);
        }
        let root = bar(16, 2);
        root.append(&size);
        root.append(&name);
        root.append(&group);
        let this = Self {
            root,
            canvas: canvas.clone(),
            size,
            name,
            zoom,
        };
        this.follow();
        this
    }

    /// Show the state of the canvas.
    pub fn follow(&self) {
        let open = self.canvas.has_image();
        // It keeps its place, or whatever is above would jump when the first
        // image is opened.
        self.root.set_sensitive(open);
        self.root.set_opacity(if open { 1.0 } else { 0.0 });
        if open {
            let (w, h) = self.canvas.image_size();
            self.size.set_text(&format!("{w} × {h}"));
            let zoom = self.canvas.zoom() * 100.0;
            self.zoom.set_text(&format!("{zoom:.0}%"));
        }
    }

    pub fn show_name(&self, path: Option<&Path>) {
        let text = path.map_or_else(|| "Not saved yet".into(), file_name);
        self.name.set_text(&text);
        let place = path.map(|p| p.display().to_string());
        self.name.set_tooltip_text(place.as_deref());
    }
}

/// Zoom with the keyboard. False when `key` is for something else.
pub fn zoom_key(canvas: &Canvas, key: Key) -> bool {
    match key {
        Key::plus | Key::equal | Key::KP_Add => canvas.zoom_by(1.25),
        Key::minus | Key::KP_Subtract => canvas.zoom_by(0.8),
        Key::_0 | Key::KP_0 => canvas.set_zoom(None),
        Key::_1 | Key::KP_1 => canvas.set_zoom(Some(1.0)),
        _ => return false,
    }
    true
}
