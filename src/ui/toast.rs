//! A short message that floats over the image.

use gtk4::prelude::*;
use gtk4::{glib, pango};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const STYLE: &str = "
.toast { background: rgba(30, 30, 34, 0.95); color: white; border-radius: 10px; padding: 8px 14px; }
.toast.failure { background: #c01c28; padding: 10px 8px 10px 14px; }
.toast.failure .message { font-weight: bold; }
.toast button { color: white; min-width: 24px; min-height: 24px; padding: 0; }
";

pub struct Toast {
    pub root: gtk4::Revealer,
    plate: gtk4::Box,
    message: gtk4::Label,
    detail: gtk4::Label,
    close: gtk4::Button,
    /// Counts the messages, so that a timer only hides its own.
    serial: Cell<u32>,
}

impl Toast {
    pub fn new() -> Rc<Self> {
        super::add_css(STYLE);
        let label = || {
            gtk4::Label::builder()
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .max_width_chars(60)
                .xalign(0.0)
                .build()
        };
        let (message, detail) = (label(), label());
        message.add_css_class("message");
        let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        // Keeps the button in the corner.
        texts.set_hexpand(true);
        texts.append(&message);
        texts.append(&detail);
        let close = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Close")
            .valign(gtk4::Align::Start)
            .focus_on_click(false)
            .build();
        close.add_css_class("flat");
        let plate = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        plate.add_css_class("toast");
        plate.append(&texts);
        plate.append(&close);
        let root = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::Crossfade)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::End)
            .margin_start(18)
            .margin_end(18)
            .margin_bottom(18)
            .can_target(false)
            .child(&plate)
            .build();
        let this = Rc::new(Self {
            root,
            plate,
            message,
            detail,
            close,
            serial: Cell::new(0),
        });
        let weak = Rc::downgrade(&this);
        this.close.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.hide();
            }
        });
        this
    }

    /// Goes away by itself; longer messages stay longer.
    pub fn info(self: &Rc<Self>, message: &str) {
        self.show(message, "", false);
        let (weak, serial) = (Rc::downgrade(self), self.serial.get());
        let time = Duration::from_millis(2500 + 50 * message.chars().count() as u64);
        glib::timeout_add_local_once(time, move || {
            if let Some(this) = weak.upgrade()
                && this.serial.get() == serial
            {
                this.hide();
            }
        });
    }

    /// Stays until it is closed or another message replaces it.
    pub fn error(&self, message: &str, detail: &str) {
        self.show(message, detail, true);
    }

    pub fn hide(&self) {
        self.root.set_can_target(false);
        self.root.set_reveal_child(false);
    }

    fn show(&self, message: &str, detail: &str, failure: bool) {
        self.serial.set(self.serial.get().wrapping_add(1));
        self.message.set_text(message);
        self.detail.set_text(detail);
        self.detail.set_visible(!detail.is_empty());
        self.close.set_visible(failure);
        if failure {
            self.plate.add_css_class("failure");
        } else {
            self.plate.remove_css_class("failure");
        }
        // Without a button to press, clicks belong to the image below.
        self.root.set_can_target(failure);
        self.root.set_reveal_child(true);
        let spoken = format!("{message} {detail}");
        self.root
            .announce(&spoken, gtk4::AccessibleAnnouncementPriority::Medium);
    }
}
