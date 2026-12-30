//! Annotation items and their geometry. Pure Rust, no GTK, so it is easy to test.
//! All coordinates are pixels of the original image.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn distance(self, o: Point) -> f64 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_points(a: Point, b: Point) -> Self {
        Self::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs(),
            (a.y - b.y).abs(),
        )
    }

    pub fn expand(self, by: f64) -> Self {
        Self::new(
            self.x - by,
            self.y - by,
            self.w + 2.0 * by,
            self.h + 2.0 * by,
        )
    }

    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.x + self.w && p.y >= self.y && p.y <= self.y + self.h
    }

    /// Overlap of two rectangles; width or height is 0 when they do not meet.
    pub fn intersect(self, o: Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let w = (self.x + self.w).min(o.x + o.w) - x;
        let h = (self.y + self.h).min(o.y + o.h) - y;
        Rect::new(x, y, w.max(0.0), h.max(0.0))
    }

    /// The closest rectangle whose edges are on whole pixels.
    pub fn round(self) -> Rect {
        let (x, y) = (self.x.round(), self.y.round());
        let (right, bottom) = ((self.x + self.w).round(), (self.y + self.h).round());
        Rect::new(x, y, right - x, bottom - y)
    }

    /// Clockwise from the top left.
    fn corners(self) -> [Point; 4] {
        [
            Point::new(self.x, self.y),
            Point::new(self.x + self.w, self.y),
            Point::new(self.x + self.w, self.y + self.h),
            Point::new(self.x, self.y + self.h),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub color: Color,
    pub width: f64,
    pub font_size: f64,
    pub filled: bool,
}

/// Shapes that are fully described by two dragged points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rect,
    Ellipse,
    Line,
    Arrow,
    Highlight,
    Pixelate,
}

impl Kind {
    pub fn is_linear(self) -> bool {
        matches!(self, Kind::Line | Kind::Arrow)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    TwoPoint {
        kind: Kind,
        a: Point,
        b: Point,
    },
    Pen(Vec<Point>),
    /// `size` is the measured layout size, filled in by the renderer.
    Text {
        pos: Point,
        text: String,
        size: (f64, f64),
    },
    Number {
        center: Point,
        n: u32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub shape: Shape,
    pub style: Style,
}

impl Item {
    pub fn number_radius(&self) -> f64 {
        self.style.font_size * 0.8
    }

    pub fn bounds(&self) -> Rect {
        match &self.shape {
            Shape::TwoPoint { a, b, .. } => Rect::from_points(*a, *b),
            Shape::Pen(points) => {
                let first = points.first().copied().unwrap_or(Point::new(0.0, 0.0));
                let (mut lo, mut hi) = (first, first);
                for p in points {
                    lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
                    hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
                }
                Rect::from_points(lo, hi)
            }
            Shape::Text { pos, size, .. } => Rect::new(pos.x, pos.y, size.0, size.1),
            Shape::Number { center, .. } => {
                Rect::new(center.x, center.y, 0.0, 0.0).expand(self.number_radius())
            }
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        let shift = |p: &mut Point| {
            p.x += dx;
            p.y += dy;
        };
        match &mut self.shape {
            Shape::TwoPoint { a, b, .. } => {
                shift(a);
                shift(b);
            }
            Shape::Pen(points) => points.iter_mut().for_each(shift),
            Shape::Text { pos, .. } => shift(pos),
            Shape::Number { center, .. } => shift(center),
        }
    }

    /// Points the user can grab to resize. Text and numbers follow the font size instead.
    pub fn handles(&self) -> Vec<Point> {
        match &self.shape {
            Shape::TwoPoint { kind, a, b } if kind.is_linear() => vec![*a, *b],
            Shape::TwoPoint { a, b, .. } => {
                vec![*a, Point::new(b.x, a.y), *b, Point::new(a.x, b.y)]
            }
            Shape::Pen(_) => self.bounds().corners().to_vec(),
            Shape::Text { .. } | Shape::Number { .. } => Vec::new(),
        }
    }

    pub fn drag_handle(&mut self, index: usize, to: Point) {
        let old = self.bounds();
        match &mut self.shape {
            Shape::TwoPoint { kind, a, b } if kind.is_linear() => {
                *(if index == 0 { a } else { b }) = to;
            }
            Shape::TwoPoint { a, b, .. } => match index {
                0 => *a = to,
                1 => (b.x, a.y) = (to.x, to.y),
                2 => *b = to,
                _ => (a.x, b.y) = (to.x, to.y),
            },
            Shape::Pen(points) => {
                let anchor = old.corners()[(index + 2) % 4];
                let corner = old.corners()[index % 4];
                let scale = |from: f64, to: f64| if from.abs() < 1e-6 { 1.0 } else { to / from };
                let sx = scale(corner.x - anchor.x, to.x - anchor.x);
                let sy = scale(corner.y - anchor.y, to.y - anchor.y);
                for p in points {
                    p.x = anchor.x + (p.x - anchor.x) * sx;
                    p.y = anchor.y + (p.y - anchor.y) * sy;
                }
            }
            Shape::Text { .. } | Shape::Number { .. } => {}
        }
    }

    /// Whether `p` touches the visible part of the item, within `tolerance` pixels.
    pub fn hit(&self, p: Point, tolerance: f64) -> bool {
        let reach = tolerance + self.style.width / 2.0;
        let bounds = self.bounds();
        match &self.shape {
            Shape::TwoPoint { kind, a, b } => match kind {
                Kind::Line | Kind::Arrow => segment_distance(p, *a, *b) <= reach,
                Kind::Highlight | Kind::Pixelate => bounds.expand(tolerance).contains(p),
                Kind::Rect => {
                    let inner = bounds.expand(-reach);
                    let hollow = !self.style.filled && inner.w > 0.0 && inner.h > 0.0;
                    bounds.expand(reach).contains(p) && !(hollow && inner.contains(p))
                }
                Kind::Ellipse => {
                    let (rx, ry) = (bounds.w / 2.0, bounds.h / 2.0);
                    if rx < 1.0 || ry < 1.0 {
                        return bounds.expand(reach).contains(p);
                    }
                    let nx = (p.x - bounds.x - rx) / rx;
                    let ny = (p.y - bounds.y - ry) / ry;
                    let outside = (nx.hypot(ny) - 1.0) * rx.min(ry);
                    outside <= reach && (self.style.filled || outside >= -reach)
                }
            },
            Shape::Pen(points) => match points.as_slice() {
                [only] => p.distance(*only) <= reach,
                _ => points
                    .windows(2)
                    .any(|s| segment_distance(p, s[0], s[1]) <= reach),
            },
            Shape::Text { .. } => bounds.expand(tolerance).contains(p),
            Shape::Number { center, .. } => p.distance(*center) <= self.number_radius() + tolerance,
        }
    }
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    p.distance(Point::new(a.x + t * dx, a.y + t * dy))
}

/// Shift-drag: squares and circles, or lines snapped to 45 degree steps.
pub fn constrain(kind: Kind, start: Point, to: Point) -> Point {
    let (dx, dy) = (to.x - start.x, to.y - start.y);
    if kind.is_linear() {
        let step = std::f64::consts::FRAC_PI_4;
        let angle = (dy.atan2(dx) / step).round() * step;
        let len = dx.hypot(dy);
        Point::new(start.x + len * angle.cos(), start.y + len * angle.sin())
    } else {
        let side = dx.abs().max(dy.abs());
        Point::new(start.x + side.copysign(dx), start.y + side.copysign(dy))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const STYLE: Style = Style {
        color: Color {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        width: 4.0,
        font_size: 20.0,
        filled: false,
    };

    pub fn two_point(kind: Kind, a: (f64, f64), b: (f64, f64)) -> Item {
        let (a, b) = (Point::new(a.0, a.1), Point::new(b.0, b.1));
        Item {
            shape: Shape::TwoPoint { kind, a, b },
            style: STYLE,
        }
    }

    #[test]
    fn hollow_rect_is_hit_on_its_border_only() {
        let mut item = two_point(Kind::Rect, (100.0, 100.0), (10.0, 10.0));
        assert!(item.hit(Point::new(10.0, 50.0), 2.0));
        assert!(!item.hit(Point::new(50.0, 50.0), 2.0));
        assert!(!item.hit(Point::new(120.0, 50.0), 2.0));
        item.style.filled = true;
        assert!(item.hit(Point::new(50.0, 50.0), 2.0));
    }

    #[test]
    fn ellipse_and_line_hits() {
        let ellipse = two_point(Kind::Ellipse, (0.0, 0.0), (100.0, 50.0));
        assert!(ellipse.hit(Point::new(50.0, 0.0), 2.0));
        assert!(!ellipse.hit(Point::new(50.0, 25.0), 2.0));
        assert!(!ellipse.hit(Point::new(1.0, 1.0), 2.0));
        let line = two_point(Kind::Arrow, (0.0, 0.0), (100.0, 100.0));
        assert!(line.hit(Point::new(51.0, 50.0), 1.0));
        assert!(!line.hit(Point::new(80.0, 20.0), 1.0));
        assert!(!line.hit(Point::new(120.0, 120.0), 1.0));
    }

    #[test]
    fn dragging_each_corner_keeps_the_opposite_one() {
        for i in 0..4 {
            let mut item = two_point(Kind::Rect, (10.0, 10.0), (50.0, 40.0));
            let anchor = item.handles()[(i + 2) % 4];
            item.drag_handle(i, Point::new(70.0, 80.0));
            assert_eq!(item.handles()[i], Point::new(70.0, 80.0));
            assert_eq!(item.handles()[(i + 2) % 4], anchor);
        }
    }

    #[test]
    fn pen_resize_scales_and_survives_flat_strokes() {
        let points = vec![
            Point::new(0.0, 0.0),
            Point::new(5.0, 10.0),
            Point::new(10.0, 0.0),
        ];
        let mut pen = Item {
            shape: Shape::Pen(points),
            style: STYLE,
        };
        pen.drag_handle(2, Point::new(20.0, 20.0));
        assert_eq!(pen.bounds(), Rect::new(0.0, 0.0, 20.0, 20.0));

        let flat = vec![Point::new(0.0, 5.0), Point::new(10.0, 5.0)];
        let mut flat = Item {
            shape: Shape::Pen(flat),
            style: STYLE,
        };
        flat.drag_handle(2, Point::new(20.0, 9.0));
        assert_eq!(flat.bounds(), Rect::new(0.0, 5.0, 20.0, 0.0));
    }

    #[test]
    fn constrain_makes_squares_and_straight_lines() {
        let o = Point::new(0.0, 0.0);
        assert_eq!(
            constrain(Kind::Rect, o, Point::new(-30.0, 10.0)),
            Point::new(-30.0, 30.0)
        );
        let p = constrain(Kind::Line, o, Point::new(100.0, 4.0));
        assert!(p.y.abs() < 1e-9 && p.x > 99.0);
    }
}
