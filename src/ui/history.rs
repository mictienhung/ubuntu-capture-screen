//! The strip of earlier screenshots below the image, newest first.

use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use gtk4::{gdk, gio, graphene, pango};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

/// Size of a thumbnail on screen. They are loaded at twice that for sharpness.
const THUMB: (i32, i32) = (128, 72);
const MAX_THUMBS: usize = 300;
/// Theme buttons are too large to sit on a thumbnail.
const STYLE: &str = "button.thumb-copy { min-width: 24px; min-height: 24px; padding: 0; margin: 2px; -gtk-icon-size: 14px; }";

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

type OnFile = Box<dyn Fn(PathBuf)>;

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    modified: Option<SystemTime>,
}

pub struct History {
    pub root: gtk4::ScrolledWindow,
    list: gtk4::ListView,
    names: gtk4::StringList,
    selection: gtk4::SingleSelection,
    folder: RefCell<PathBuf>,
    entries: RefCell<Vec<Entry>>,
    thumbs: RefCell<HashMap<PathBuf, (Option<SystemTime>, gdk::Texture)>>,
    /// Set while the code, not the user, changes the selection.
    updating: Cell<bool>,
    open: OnceCell<OnFile>,
    copy: OnceCell<OnFile>,
}

impl History {
    pub fn new() -> Rc<Self> {
        let names = gtk4::StringList::new(&[]);
        let selection = gtk4::SingleSelection::builder()
            .model(&names)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let factory = gtk4::SignalListItemFactory::new();
        let list = gtk4::ListView::new(Some(selection.clone()), Some(factory.clone()));
        list.set_orientation(gtk4::Orientation::Horizontal);
        let root = gtk4::ScrolledWindow::builder()
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .child(&list)
            .visible(false)
            .build();
        let this = Rc::new(Self {
            root,
            list,
            names,
            selection,
            folder: RefCell::default(),
            entries: RefCell::default(),
            thumbs: RefCell::default(),
            updating: Cell::new(false),
            open: OnceCell::new(),
            copy: OnceCell::new(),
        });

        super::add_css(STYLE);

        let weak = Rc::downgrade(&this);
        factory.connect_setup(move |_, item| {
            if let (Some(this), Some(item)) = (weak.upgrade(), item.downcast_ref()) {
                this.setup(item);
            }
        });
        let weak = Rc::downgrade(&this);
        factory.connect_bind(move |_, item| {
            if let (Some(this), Some(item)) = (weak.upgrade(), item.downcast_ref()) {
                this.bind(item);
            }
        });

        let weak = Rc::downgrade(&this);
        this.selection.connect_selected_notify(move |_| {
            let Some(this) = weak.upgrade().filter(|t| !t.updating.get()) else {
                return;
            };
            // Opening changes the list, which must not happen inside its signal.
            glib::idle_add_local_once(move || {
                if let (Some(path), Some(open)) = (this.selected(), this.open.get()) {
                    open(path);
                }
            });
        });

        // The mouse wheel moves sideways here, as there is nothing to scroll down.
        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let adjustment = this.root.hadjustment();
        scroll.connect_scroll(move |c, _, dy| {
            let wheel = c.unit() == gdk::ScrollUnit::Wheel;
            let step = if wheel { THUMB.0 as f64 } else { 1.0 };
            adjustment.set_value(adjustment.value() + dy * step);
            Propagation::Stop
        });
        this.root.add_controller(scroll);
        this
    }

    /// `open` runs when the user picks a screenshot, `copy` for its copy button.
    pub fn connect(&self, open: impl Fn(PathBuf) + 'static, copy: impl Fn(PathBuf) + 'static) {
        let _ = self.open.set(Box::new(open));
        let _ = self.copy.set(Box::new(copy));
    }

    pub fn set_folder(&self, folder: &Path) {
        *self.folder.borrow_mut() = folder.to_owned();
        self.refresh();
    }

    /// Read the folder again and change only the entries that differ.
    pub fn refresh(&self) {
        let new = scan(&self.folder.borrow());
        let (start, removed, added) = difference(&self.entries.borrow(), &new);
        if removed == 0 && added == 0 {
            return;
        }
        // A file that was saved again is a new entry, which drops its selection.
        let selected = self.selected();
        let names: Vec<&str> = new[start..start + added]
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        self.updating.set(true);
        self.names.splice(start as u32, removed as u32, &names);
        self.updating.set(false);
        self.root.set_visible(!new.is_empty());
        *self.entries.borrow_mut() = new;
        self.select(selected.as_deref());
    }

    /// Mark `path` as the open one, without opening it.
    pub fn select(&self, path: Option<&Path>) {
        let position = path.and_then(|path| {
            let entries = self.entries.borrow();
            let folder = self.folder.borrow();
            entries.iter().position(|e| folder.join(&e.name) == path)
        });
        let position = position.map_or(gtk4::INVALID_LIST_POSITION, |p| p as u32);
        if position == self.selection.selected() {
            return;
        }
        self.updating.set(true);
        self.selection.set_selected(position);
        self.updating.set(false);
        self.reveal();
    }

    /// Open the neighbor of the current screenshot, or the newest one.
    pub fn step(&self, by: i32) {
        let count = self.names.n_items();
        if count == 0 {
            return;
        }
        let next = match self.selection.selected() {
            gtk4::INVALID_LIST_POSITION => 0,
            current => current.saturating_add_signed(by).min(count - 1),
        };
        self.selection.set_selected(next);
        self.reveal();
    }

    fn reveal(&self) {
        let position = self.selection.selected();
        if position != gtk4::INVALID_LIST_POSITION {
            self.list
                .scroll_to(position, gtk4::ListScrollFlags::NONE, None);
        }
    }

    fn selected(&self) -> Option<PathBuf> {
        let name = self.selection.selected_item().and_then(name_of)?;
        Some(self.folder.borrow().join(name))
    }

    fn setup(self: &Rc<Self>, item: &gtk4::ListItem) {
        let picture = gtk4::Picture::new();
        picture.set_content_fit(gtk4::ContentFit::ScaleDown);
        picture.set_size_request(THUMB.0, THUMB.1);
        let copy = gtk4::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text("Copy this image")
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .can_focus(false)
            .css_classes(["osd", "circular", "thumb-copy"])
            .build();
        let (this, target) = (Rc::downgrade(self), item.downgrade());
        copy.connect_clicked(move |_| {
            let name = target.upgrade().and_then(|i| i.item()).and_then(name_of);
            if let (Some(this), Some(name)) = (this.upgrade(), name) {
                this.copy_file(&name);
            }
        });
        let layers = gtk4::Overlay::builder().child(&picture).build();
        layers.add_overlay(&copy);
        let caption = gtk4::Label::builder()
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        let cell = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        cell.append(&layers);
        cell.append(&caption);
        item.set_child(Some(&cell));

        let menu = gtk4::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        let (this, target) = (Rc::downgrade(self), item.downgrade());
        menu.connect_pressed(move |gesture, _, x, y| {
            let name = target.upgrade().and_then(|i| i.item()).and_then(name_of);
            if let (Some(this), Some(name), Some(cell)) = (this.upgrade(), name, gesture.widget()) {
                this.show_file_menu(name, &cell, x, y);
            }
        });
        cell.add_controller(menu);
    }

    fn copy_file(&self, name: &str) {
        if let Some(copy) = self.copy.get() {
            let path = self.folder.borrow().join(name);
            copy(path);
        }
    }

    fn show_file_menu(self: &Rc<Self>, name: String, cell: &gtk4::Widget, x: f64, y: f64) {
        // The list may drop the cell at any time, so the menu belongs to the
        // whole strip.
        let point = graphene::Point::new(x as f32, y as f32);
        let Some(point) = cell.compute_point(&self.root, &point) else {
            return;
        };
        let this = self.clone();
        let copy = Box::new(move || this.copy_file(&name));
        super::show_menu(
            &self.root,
            point.x() as f64,
            point.y() as f64,
            vec![("Copy", copy)],
        );
    }

    fn bind(self: &Rc<Self>, item: &gtk4::ListItem) {
        let Some(name) = item.item().and_then(name_of) else {
            return;
        };
        let Some(cell) = item.child() else { return };
        cell.set_tooltip_text(Some(&name));
        if let Some(caption) = cell.last_child().and_downcast::<gtk4::Label>() {
            caption.set_text(&caption_of(&name).unwrap_or_default());
        }
        let layers = cell.first_child().and_downcast::<gtk4::Overlay>();
        let picture = layers
            .and_then(|l| l.child())
            .and_downcast::<gtk4::Picture>();
        if let Some(picture) = picture {
            self.show_thumb(item, &picture, name);
        }
    }

    fn show_thumb(self: &Rc<Self>, item: &gtk4::ListItem, picture: &gtk4::Picture, name: String) {
        let path = self.folder.borrow().join(&name);
        let modified = modified(&path);
        let cached = self.thumbs.borrow().get(&path).cloned();
        // An outdated thumbnail beats an empty one until the new one is there.
        picture.set_paintable(cached.as_ref().map(|c| &c.1));
        if cached.is_some_and(|c| c.0 == modified) {
            return;
        }
        let this = self.clone();
        let (item, picture) = (item.downgrade(), picture.downgrade());
        glib::spawn_future_local(async move {
            let source = path.clone();
            let Ok(Some(pixels)) = gio::spawn_blocking(move || thumbnail(&source)).await else {
                return;
            };
            let texture = pixels.into_texture();
            let mut thumbs = this.thumbs.borrow_mut();
            if thumbs.len() >= MAX_THUMBS {
                thumbs.clear();
            }
            thumbs.insert(path, (modified, texture.clone()));
            // Scrolling may have given the widget to another entry meanwhile.
            let current = item.upgrade().and_then(|i| i.item()).and_then(name_of);
            if current == Some(name)
                && let Some(picture) = picture.upgrade()
            {
                picture.set_paintable(Some(&texture));
            }
        });
    }
}

fn name_of(item: glib::Object) -> Option<String> {
    let item = item.downcast::<gtk4::StringObject>().ok()?;
    Some(item.string().into())
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// Decoded pixels, which unlike a pixbuf may cross threads.
struct Pixels {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: usize,
    alpha: bool,
}

impl Pixels {
    fn into_texture(self) -> gdk::Texture {
        let format = if self.alpha {
            gdk::MemoryFormat::R8g8b8a8
        } else {
            gdk::MemoryFormat::R8g8b8
        };
        gdk::MemoryTexture::new(self.width, self.height, format, &self.bytes, self.stride).upcast()
    }
}

fn thumbnail(path: &Path) -> Option<Pixels> {
    let (_, w, h) = Pixbuf::file_info(path)?;
    let (w, h) = (w.min(THUMB.0 * 2), h.min(THUMB.1 * 2));
    let pixbuf = Pixbuf::from_file_at_scale(path, w, h, true).ok()?;
    Some(Pixels {
        bytes: pixbuf.read_pixel_bytes(),
        width: pixbuf.width(),
        height: pixbuf.height(),
        stride: pixbuf.rowstride() as usize,
        alpha: pixbuf.has_alpha(),
    })
}

/// This app's screenshots in `folder`, newest first.
fn scan(folder: &Path) -> Vec<Entry> {
    let mut entries: Vec<Entry> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            caption_of(&name)?;
            let modified = file.metadata().and_then(|m| m.modified()).ok();
            Some(Entry { name, modified })
        })
        .collect();
    let stem = |e: &Entry| e.name.rsplit_once('.').map(|(stem, _)| stem.to_owned());
    entries.sort_by_cached_key(|e| std::cmp::Reverse(stem(e)));
    entries
}

/// "29 Dec 18:14" for `Screenshot_2026-12-29_18-14-48.png`. None for files that
/// this app did not name: edits are saved over the files in the history, so
/// pictures from elsewhere must stay out of it.
fn caption_of(name: &str) -> Option<String> {
    let (stem, extension) = name.strip_prefix("Screenshot_")?.rsplit_once('.')?;
    if !matches!(extension, "png" | "jpg" | "jpeg") || !stem.is_ascii() {
        return None;
    }
    let (time, copy) = stem.split_at_checked(19)?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !copy.is_empty() && !copy.strip_prefix('-').is_some_and(digits) {
        return None;
    }
    let shape = |(i, b): (usize, u8)| match i {
        4 | 7 | 13 | 16 => b == b'-',
        10 => b == b'_',
        _ => b.is_ascii_digit(),
    };
    if !time.bytes().enumerate().all(shape) {
        return None;
    }
    let month: usize = time[5..7].parse().ok()?;
    let month = MONTHS.get(month.checked_sub(1)?)?;
    let (day, hour, minute) = (&time[8..10], &time[11..13], &time[14..16]);
    Some(format!("{day} {month} {hour}:{minute}"))
}

/// Where `new` differs from `old`: start, number removed, number added.
fn difference<T: PartialEq>(old: &[T], new: &[T]) -> (usize, usize, usize) {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (start, old.len() - end, new.len() - end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_files_are_recognized() {
        let time = |name| caption_of(name);
        let expected = Some("29 Dec 18:14".to_owned());
        assert_eq!(time("Screenshot_2026-12-29_18-14-48.png"), expected);
        assert_eq!(time("Screenshot_2026-12-29_18-14-48-2.jpg"), expected);
        for other in [
            "Screenshot from 2026-12-29 18-14-48.png",
            "Screenshot_20261229-181448.png",
            "Screenshot_2026-12-29-18-14-48-123_com.app.jpg",
            "Screenshot_2026-12-29_18-14-48-x.png",
            "Screenshot_2026-12-29_18-14-48.gif",
            "Screenshot_2026-13-29_18-14-48.png",
            "Screenshot_2026-00-29_18-14-48.png",
            "Screenshot_ảnh-của-tôi-nghỉ-mát.png",
            ".Screenshot_2026-12-29_18-14-48.png.12.part",
            "holiday.png",
        ] {
            assert_eq!(time(other), None, "{other}");
        }
    }

    #[test]
    fn history_is_sorted_from_new_to_old() {
        let dir = std::env::temp_dir().join(format!("capture-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let names = [
            "Screenshot_2026-12-29_18-14-48-1.png",
            "Screenshot_2026-12-29_18-14-48.png",
            "Screenshot_2026-12-28_09-00-00.png",
        ];
        for name in ["holiday.png", names[1], names[2], names[0]] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let found: Vec<String> = scan(&dir).into_iter().map(|e| e.name).collect();
        assert_eq!(found, names);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(scan(&dir).is_empty());
    }

    #[test]
    fn differences_are_minimal() {
        assert_eq!(difference(&[1, 2, 3], &[1, 2, 3]), (3, 0, 0));
        assert_eq!(difference(&[2, 3], &[1, 2, 3]), (0, 0, 1));
        assert_eq!(difference(&[1, 2, 3], &[1, 9, 3]), (1, 1, 1));
        assert_eq!(difference(&[1, 2, 3], &[1, 3]), (1, 1, 0));
        assert_eq!(difference(&[1, 1], &[1, 1, 1]), (2, 0, 1));
        assert_eq!(difference(&[1, 2], &[]), (0, 2, 0));
    }
}
