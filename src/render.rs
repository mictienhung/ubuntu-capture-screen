//! Cairo drawing shared by the editor view and the exported file.

use crate::document::State;
use crate::shapes::{Color, Item, Kind, Point, Rect, Shape, Style};
use gtk4::cairo::{
    self, Context, Extend, Filter, Format, ImageSurface, LineCap, LineJoin, Operator,
};
use gtk4::gdk::prelude::GdkCairoContextExt;
use gtk4::gdk_pixbuf::Pixbuf;
use gtk4::pango;
use std::f64::consts::TAU;

type Result<T = ()> = std::result::Result<T, cairo::Error>;

pub fn surface_from_pixbuf(pixbuf: &Pixbuf) -> Result<ImageSurface> {
    let surface = ImageSurface::create(Format::ARgb32, pixbuf.width(), pixbuf.height())?;
    let cr = Context::new(&surface)?;
    cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
    cr.paint()?;
    Ok(surface)
}

/// Draw the screenshot and its annotations in image coordinates.
pub fn paint(cr: &Context, base: &ImageSurface, state: &State) -> Result {
    cr.set_source_surface(base, 0.0, 0.0)?;
    cr.source().set_filter(Filter::Bilinear);
    cr.paint()?;
    for item in &state.items {
        cr.save()?;
        draw_item(cr, base, item)?;
        cr.restore()?;
    }
    Ok(())
}

/// The cropped, annotated result at full resolution. JPEG has no
/// transparency, so callers can ask for a white background.
pub fn flatten(base: &ImageSurface, state: &State, white: bool) -> Result<ImageSurface> {
    let crop = state.crop;
    let surface = ImageSurface::create(Format::ARgb32, crop.w as i32, crop.h as i32)?;
    let cr = Context::new(&surface)?;
    if white {
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint()?;
    }
    cr.translate(-crop.x, -crop.y);
    paint(&cr, base, state)?;
    Ok(surface)
}

fn set_color(cr: &Context, c: Color) {
    cr.set_source_rgba(c.r, c.g, c.b, c.a);
}

fn draw_item(cr: &Context, base: &ImageSurface, item: &Item) -> Result {
    let style = &item.style;
    set_color(cr, style.color);
    cr.set_line_width(style.width);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    match &item.shape {
        Shape::TwoPoint { kind, a, b } => {
            let r = Rect::from_points(*a, *b);
            match kind {
                Kind::Rect => {
                    cr.set_line_join(LineJoin::Miter);
                    cr.rectangle(r.x, r.y, r.w, r.h);
                    fill_or_stroke(cr, style)
                }
                Kind::Ellipse => {
                    if r.w < 1.0 || r.h < 1.0 {
                        return Ok(());
                    }
                    cr.save()?;
                    cr.translate(r.x + r.w / 2.0, r.y + r.h / 2.0);
                    cr.scale(r.w / 2.0, r.h / 2.0);
                    cr.new_sub_path();
                    cr.arc(0.0, 0.0, 1.0, 0.0, TAU);
                    cr.restore()?;
                    fill_or_stroke(cr, style)
                }
                Kind::Line => {
                    cr.move_to(a.x, a.y);
                    cr.line_to(b.x, b.y);
                    cr.stroke()
                }
                Kind::Arrow => draw_arrow(cr, *a, *b, style.width),
                Kind::Highlight => {
                    // Multiply keeps dark text readable below the marker.
                    cr.set_operator(Operator::Multiply);
                    cr.rectangle(r.x, r.y, r.w, r.h);
                    cr.fill()
                }
                Kind::Pixelate => draw_pixelated(cr, base, r, style.width),
            }
        }
        Shape::Pen(points) => {
            let Some(first) = points.first() else {
                return Ok(());
            };
            cr.move_to(first.x, first.y);
            // The round cap turns a zero-length line into a dot.
            for p in if points.len() == 1 {
                &points[..]
            } else {
                &points[1..]
            } {
                cr.line_to(p.x, p.y);
            }
            cr.stroke()
        }
        Shape::Text { pos, text, .. } => {
            let layout = text_layout(cr, text, style.font_size);
            cr.move_to(pos.x, pos.y);
            pangocairo::functions::show_layout(cr, &layout);
            Ok(())
        }
        Shape::Number { center, n } => {
            cr.arc(center.x, center.y, item.number_radius(), 0.0, TAU);
            cr.fill()?;
            let c = style.color;
            let bright = 0.299 * c.r + 0.587 * c.g + 0.114 * c.b > 0.6;
            let ink = if bright { 0.0 } else { 1.0 };
            cr.set_source_rgb(ink, ink, ink);
            let layout = text_layout(cr, &n.to_string(), style.font_size);
            let (w, h) = layout_size(&layout);
            cr.move_to(center.x - w / 2.0, center.y - h / 2.0);
            pangocairo::functions::show_layout(cr, &layout);
            Ok(())
        }
    }
}

fn fill_or_stroke(cr: &Context, style: &Style) -> Result {
    if style.filled { cr.fill() } else { cr.stroke() }
}

pub fn draw_arrow(cr: &Context, a: Point, b: Point, width: f64) -> Result {
    let len = a.distance(b);
    if len < 1.0 {
        return Ok(());
    }
    let head = (width * 3.5 + 6.0).min(len);
    let half = head * 0.45;
    let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
    let neck = Point::new(b.x - ux * head, b.y - uy * head);
    // Overlap the shaft with the head so no seam shows.
    cr.move_to(a.x, a.y);
    cr.line_to(neck.x + ux * head * 0.2, neck.y + uy * head * 0.2);
    cr.stroke()?;
    cr.move_to(b.x, b.y);
    cr.line_to(neck.x - uy * half, neck.y + ux * half);
    cr.line_to(neck.x + uy * half, neck.y - ux * half);
    cr.close_path();
    cr.fill()
}

/// Hide an area by averaging it into large blocks.
fn draw_pixelated(cr: &Context, base: &ImageSurface, area: Rect, width: f64) -> Result {
    let image = Rect::new(0.0, 0.0, base.width() as f64, base.height() as f64);
    let r = area.intersect(image);
    if r.w < 1.0 || r.h < 1.0 {
        return Ok(());
    }
    let block = 8.0 + 2.0 * width;
    let (cols, rows) = ((r.w / block).ceil(), (r.h / block).ceil());
    let small = ImageSurface::create(Format::ARgb32, cols as i32, rows as i32)?;
    {
        let cr = Context::new(&small)?;
        cr.scale(cols / r.w, rows / r.h);
        cr.set_source_surface(base, -r.x, -r.y)?;
        // Pad keeps border blocks opaque, so the original cannot shine through.
        cr.source().set_extend(Extend::Pad);
        cr.source().set_filter(Filter::Good);
        cr.paint()?;
    }
    cr.translate(r.x, r.y);
    cr.scale(r.w / cols, r.h / rows);
    cr.set_source_surface(&small, 0.0, 0.0)?;
    cr.source().set_filter(Filter::Nearest);
    cr.rectangle(0.0, 0.0, cols, rows);
    cr.fill()
}

fn text_layout(cr: &Context, text: &str, font_size: f64) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = pango::FontDescription::from_string("Sans Bold");
    font.set_absolute_size(font_size * pango::SCALE as f64);
    layout.set_font_description(Some(&font));
    layout.set_text(text);
    layout
}

fn layout_size(layout: &pango::Layout) -> (f64, f64) {
    let (w, h) = layout.pixel_size();
    (w as f64, h as f64)
}

/// Refresh the cached size of a text item after its text or font changed.
pub fn measure_text(item: &mut Item) {
    if let Shape::Text { text, size, .. } = &mut item.shape
        && let Ok(surface) = ImageSurface::create(Format::ARgb32, 1, 1)
        && let Ok(cr) = Context::new(&surface)
    {
        *size = layout_size(&text_layout(&cr, text, item.style.font_size));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;
    use crate::export::to_pixbuf;
    use crate::shapes::tests::{STYLE, two_point};

    /// Left half black, right half white.
    fn base() -> ImageSurface {
        let surface = ImageSurface::create(Format::ARgb32, 200, 100).unwrap();
        let cr = Context::new(&surface).unwrap();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().unwrap();
        cr.set_source_rgb(0.0, 0.0, 0.0);
        cr.rectangle(0.0, 0.0, 100.0, 100.0);
        cr.fill().unwrap();
        drop(cr);
        surface
    }

    fn render(items: Vec<Item>, crop: Option<Rect>) -> Pixbuf {
        let mut doc = Document::new(200.0, 100.0);
        doc.state.items = items;
        if let Some(crop) = crop {
            assert!(doc.crop(crop));
        }
        to_pixbuf(flatten(&base(), &doc.state, false).unwrap()).unwrap()
    }

    fn pixel(p: &Pixbuf, x: i32, y: i32) -> [u8; 4] {
        let i = (y * p.rowstride() + x * 4) as usize;
        p.read_pixel_bytes()[i..i + 4].try_into().unwrap()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255; 4];

    #[test]
    fn shapes_land_where_they_were_drawn() {
        let img = render(
            vec![two_point(Kind::Rect, (120.0, 20.0), (180.0, 80.0))],
            None,
        );
        assert_eq!(pixel(&img, 120, 50), RED);
        assert_eq!(pixel(&img, 150, 50), WHITE);
        let img = render(
            vec![two_point(Kind::Arrow, (110.0, 50.0), (190.0, 50.0))],
            None,
        );
        assert_eq!(pixel(&img, 130, 50), RED);
        assert_eq!(pixel(&img, 185, 50), RED);
        assert_eq!(pixel(&img, 130, 60), WHITE);
    }

    #[test]
    fn crop_shifts_image_and_annotations_together() {
        let item = two_point(Kind::Rect, (120.0, 20.0), (180.0, 80.0));
        let img = render(vec![item], Some(Rect::new(90.0, 10.0, 60.0, 50.0)));
        assert_eq!((img.width(), img.height()), (60, 50));
        assert_eq!(pixel(&img, 5, 5), BLACK);
        assert_eq!(pixel(&img, 15, 5), WHITE);
        assert_eq!(pixel(&img, 30, 30), RED);
    }

    #[test]
    fn highlight_keeps_dark_pixels_dark() {
        let img = render(
            vec![two_point(Kind::Highlight, (50.0, 20.0), (150.0, 80.0))],
            None,
        );
        assert_eq!(pixel(&img, 70, 50), BLACK);
        assert_eq!(pixel(&img, 130, 50), RED);
    }

    #[test]
    fn pixelate_blends_the_edge_and_stays_opaque() {
        let img = render(
            vec![two_point(Kind::Pixelate, (72.0, -20.0), (250.0, 120.0))],
            None,
        );
        // The black/white border falls inside one block, which becomes gray.
        let p = pixel(&img, 99, 50);
        assert!(p[0] > 20 && p[0] < 235, "{p:?}");
        for (x, y) in [(199, 0), (199, 99), (99, 0)] {
            assert_eq!(pixel(&img, x, y)[3], 255);
        }
        assert_eq!(pixel(&img, 50, 50), BLACK);
    }

    #[test]
    fn text_is_measured_and_drawn() {
        let shape = Shape::Text {
            pos: Point::new(110.0, 10.0),
            text: "Tiếng Việt".into(),
            size: (0.0, 0.0),
        };
        let mut item = Item {
            shape,
            style: STYLE,
        };
        measure_text(&mut item);
        let b = item.bounds();
        assert!(b.w > 40.0 && b.h > 15.0, "{b:?}");
        let img = render(vec![item], None);
        let inked = (110..200).any(|x| (10..40).any(|y| pixel(&img, x, y) == RED));
        assert!(inked);
    }
}
