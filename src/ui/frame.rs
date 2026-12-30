//! A frame that the user drags over a picture and adjusts before confirming it.
//! The area picker and the crop tool share it, so that both work the same way.
//! All coordinates are widget pixels.

use crate::shapes::{Point, Rect};
use gtk4::cairo::{self, Context};

/// Smaller frames are accidental clicks.
const MIN_SIZE: f64 = 4.0;
/// How close to an edge the pointer grabs it.
const GRAB: f64 = 8.0;

/// Which edges move: -1 is left or top, 1 is right or bottom, 0 is neither.
type Edges = (i8, i8);

/// What a drag does to the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    New { start: Point },
    Move { original: Rect },
    Resize { original: Rect, edges: Edges },
}

impl Action {
    /// What a drag from `at` does: on an edge, inside or outside the frame.
    pub fn new(frame: Option<Rect>, at: Point) -> Self {
        let Some(original) = frame else {
            return Action::New { start: at };
        };
        match edges_at(original, at) {
            Some(edges) => Action::Resize { original, edges },
            None if original.contains(at) => Action::Move { original },
            None => Action::New { start: at },
        }
    }

    /// The frame after the pointer moved by `dx` and `dy`, kept inside `bounds`.
    pub fn apply(self, dx: f64, dy: f64, bounds: Rect) -> Rect {
        match self {
            Action::New { start } => {
                let to = Point::new(start.x + dx, start.y + dy);
                Rect::from_points(start, to).intersect(bounds)
            }
            Action::Move { original } => move_within(original, dx, dy, bounds),
            Action::Resize { original, edges } => resize(original, edges, dx, dy, bounds),
        }
    }
}

pub fn is_usable(frame: Rect) -> bool {
    frame.w >= MIN_SIZE && frame.h >= MIN_SIZE
}

/// Name of the mouse cursor that announces what a drag from `at` would do.
pub fn cursor(frame: Option<Rect>, at: Point) -> &'static str {
    match Action::new(frame, at) {
        Action::New { .. } => "crosshair",
        Action::Move { .. } => "move",
        Action::Resize { edges, .. } => match edges {
            (-1, -1) | (1, 1) => "nwse-resize",
            (-1, 1) | (1, -1) => "nesw-resize",
            (0, _) => "ns-resize",
            _ => "ew-resize",
        },
    }
}

/// Darken everything except the inside of `hole`.
pub fn draw_shade(
    cr: &Context,
    (w, h): (f64, f64),
    hole: Option<Rect>,
) -> Result<(), cairo::Error> {
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.rectangle(0.0, 0.0, w, h);
    if let Some(r) = hole {
        cr.rectangle(r.x, r.y, r.w, r.h);
    }
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
    cr.fill()
}

/// The frame with its handles, and its size in image `pixels`.
pub fn draw(
    cr: &Context,
    (w, h): (f64, f64),
    r: Rect,
    pixels: (f64, f64),
) -> Result<(), cairo::Error> {
    draw_shade(cr, (w, h), Some(r))?;
    cr.rectangle(r.x + 0.5, r.y + 0.5, r.w, r.h);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_line_width(1.0);
    cr.stroke()?;
    for (hx, hy) in HANDLES {
        let x = r.x + r.w * (hx as f64 + 1.0) / 2.0;
        let y = r.y + r.h * (hy as f64 + 1.0) / 2.0;
        cr.rectangle(x - 4.0, y - 4.0, 8.0, 8.0);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.fill_preserve()?;
        cr.set_source_rgb(0.2, 0.52, 0.89);
        cr.stroke()?;
    }
    // Above the frame, or inside it when there is no room.
    let y = if r.y > 36.0 { r.y - 20.0 } else { r.y + 22.0 };
    let x = (r.x + r.w / 2.0).clamp(60.0, (w - 60.0).max(60.0));
    draw_label(cr, &format!("{} × {}", pixels.0, pixels.1), x, y, 13.0)
}

/// White text on a dark plate, centered on (x, y).
pub fn draw_label(cr: &Context, text: &str, x: f64, y: f64, size: f64) -> Result<(), cairo::Error> {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = gtk4::pango::FontDescription::from_string("Sans");
    font.set_absolute_size(size * gtk4::pango::SCALE as f64);
    layout.set_font_description(Some(&font));
    layout.set_text(text);
    let (w, h) = layout.pixel_size();
    let (left, top) = (x - w as f64 / 2.0, y - h as f64 / 2.0);
    let plate = Rect::new(left, top, w as f64, h as f64).expand(size * 0.35);
    cr.rectangle(plate.x, plate.y, plate.w, plate.h);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.7);
    cr.fill()?;
    cr.move_to(left, top);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    pangocairo::functions::show_layout(cr, &layout);
    Ok(())
}

const HANDLES: [Edges; 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

/// The edges of `r` that the pointer can grab at `p`.
fn edges_at(r: Rect, p: Point) -> Option<Edges> {
    if !r.expand(GRAB).contains(p) {
        return None;
    }
    // Of two edges in reach, the nearer one wins.
    let side = |low: f64, high: f64| match (low.abs(), high.abs()) {
        (l, h) if l <= GRAB && l <= h => -1,
        (_, h) if h <= GRAB => 1,
        _ => 0,
    };
    let edges = (
        side(p.x - r.x, p.x - r.x - r.w),
        side(p.y - r.y, p.y - r.y - r.h),
    );
    (edges != (0, 0)).then_some(edges)
}

/// Move the given edges; pulling one past its opposite flips the frame.
fn resize(r: Rect, (hx, hy): Edges, dx: f64, dy: f64, bounds: Rect) -> Rect {
    let mut a = Point::new(r.x, r.y);
    let mut b = Point::new(r.x + r.w, r.y + r.h);
    match hx {
        -1 => a.x += dx,
        1 => b.x += dx,
        _ => {}
    }
    match hy {
        -1 => a.y += dy,
        1 => b.y += dy,
        _ => {}
    }
    Rect::from_points(a, b).intersect(bounds)
}

fn move_within(r: Rect, dx: f64, dy: f64, bounds: Rect) -> Rect {
    let x = (r.x + dx).clamp(bounds.x, (bounds.x + bounds.w - r.w).max(bounds.x));
    let y = (r.y + dy).clamp(bounds.y, (bounds.y + bounds.h - r.h).max(bounds.y));
    Rect::new(x, y, r.w, r.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Rect = Rect {
        x: 100.0,
        y: 100.0,
        w: 200.0,
        h: 100.0,
    };

    #[test]
    fn edges_are_grabbed_near_the_border_only() {
        assert_eq!(edges_at(FRAME, Point::new(97.0, 104.0)), Some((-1, -1)));
        assert_eq!(edges_at(FRAME, Point::new(302.0, 150.0)), Some((1, 0)));
        assert_eq!(edges_at(FRAME, Point::new(200.0, 199.0)), Some((0, 1)));
        assert_eq!(edges_at(FRAME, Point::new(200.0, 150.0)), None);
        assert_eq!(edges_at(FRAME, Point::new(80.0, 150.0)), None);
    }

    #[test]
    fn a_drag_depends_on_where_it_starts() {
        let inside = Point::new(200.0, 150.0);
        let outside = Point::new(20.0, 20.0);
        assert_eq!(
            Action::new(Some(FRAME), inside),
            Action::Move { original: FRAME }
        );
        for frame in [Some(FRAME), None] {
            assert_eq!(
                Action::new(frame, outside),
                Action::New { start: outside },
                "{frame:?}"
            );
        }
        assert_eq!(cursor(Some(FRAME), Point::new(300.0, 200.0)), "nwse-resize");
        assert_eq!(cursor(Some(FRAME), inside), "move");
        assert_eq!(cursor(None, inside), "crosshair");
    }

    #[test]
    fn adjusting_stays_in_bounds() {
        let screen = Rect::new(0.0, 0.0, 400.0, 300.0);
        let grown = resize(FRAME, (1, 1), 500.0, 20.0, screen);
        assert_eq!(grown, Rect::new(100.0, 100.0, 300.0, 120.0));
        let one_edge = resize(FRAME, (-1, 0), 50.0, 70.0, screen);
        assert_eq!(one_edge, Rect::new(150.0, 100.0, 150.0, 100.0));
        let flipped = resize(FRAME, (-1, 0), 250.0, 0.0, screen);
        assert_eq!(flipped, Rect::new(300.0, 100.0, 50.0, 100.0));
        let moved = move_within(FRAME, -500.0, 500.0, screen);
        assert_eq!(moved, Rect::new(0.0, 200.0, 200.0, 100.0));
    }

    #[test]
    fn bounds_need_not_start_at_the_corner() {
        // An image in the middle of a larger canvas.
        let image = Rect::new(50.0, 60.0, 300.0, 200.0);
        let moved = move_within(FRAME, -500.0, -500.0, image);
        assert_eq!(moved, Rect::new(50.0, 60.0, 200.0, 100.0));
        let new = Action::New {
            start: Point::new(10.0, 10.0),
        };
        assert_eq!(
            new.apply(100.0, 100.0, image),
            Rect::new(50.0, 60.0, 60.0, 50.0)
        );
        // Entirely beside the image there is nothing to frame.
        assert!(!is_usable(new.apply(20.0, 20.0, image)));
    }
}
