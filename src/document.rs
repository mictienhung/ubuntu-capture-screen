//! The edited document: annotation items, the crop area and undo history.
//! The screenshot itself never changes, so cropping can be undone too.

use crate::shapes::{Item, Kind, Point, Rect, Shape};

const MAX_UNDO: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub items: Vec<Item>,
    pub crop: Rect,
}

pub struct Document {
    pub state: State,
    pub selected: Option<usize>,
    /// Changed since the last save or copy.
    pub dirty: bool,
    undo: Vec<State>,
    redo: Vec<State>,
    /// State before the edit that is in progress.
    pending: Option<State>,
}

impl Document {
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            state: State {
                items: Vec::new(),
                crop: Rect::new(0.0, 0.0, width, height),
            },
            selected: None,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
        }
    }

    /// Start an edit. Everything up to `commit` becomes a single undo step.
    pub fn begin(&mut self) {
        self.commit();
        self.pending = Some(self.state.clone());
    }

    pub fn commit(&mut self) {
        if let Some(before) = self.pending.take()
            && before != self.state
        {
            self.undo.push(before);
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
            }
            self.redo.clear();
            self.dirty = true;
        }
    }

    /// Abandon the edit in progress.
    pub fn cancel(&mut self) {
        if let Some(before) = self.pending.take() {
            self.state = before;
            self.selected = None;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        self.commit();
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.state, previous));
            self.selected = None;
            self.dirty = true;
        }
    }

    pub fn redo(&mut self) {
        self.commit();
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.state, next));
            self.selected = None;
            self.dirty = true;
        }
    }

    pub fn delete_selected(&mut self) {
        if let Some(i) = self.selected.take() {
            self.begin();
            self.state.items.remove(i);
            self.commit();
        }
    }

    /// Crop to `area`, clamped to the current crop and to whole pixels.
    /// Returns false when nothing usable is left.
    pub fn crop(&mut self, area: Rect) -> bool {
        let area = area.intersect(self.state.crop);
        let (x, y) = (area.x.round(), area.y.round());
        let (w, h) = ((area.x + area.w).round() - x, (area.y + area.h).round() - y);
        if w < 2.0 || h < 2.0 {
            return false;
        }
        self.begin();
        self.state.crop = Rect::new(x, y, w, h);
        self.commit();
        true
    }

    /// Topmost item at `p`. Hollow shapes can also be picked by their inside,
    /// but only when nothing is hit directly.
    pub fn hit_test(&self, p: Point, tolerance: f64) -> Option<usize> {
        let items = &self.state.items;
        items.iter().rposition(|i| i.hit(p, tolerance)).or_else(|| {
            items.iter().rposition(|i| {
                matches!(
                    i.shape,
                    Shape::TwoPoint {
                        kind: Kind::Rect | Kind::Ellipse,
                        ..
                    }
                ) && i.bounds().contains(p)
            })
        })
    }

    pub fn next_number(&self) -> u32 {
        let numbers = self.state.items.iter().map(|i| match i.shape {
            Shape::Number { n, .. } => n,
            _ => 0,
        });
        numbers.max().unwrap_or(0) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::tests::{STYLE, two_point};

    fn add(doc: &mut Document, item: Item) {
        doc.begin();
        doc.state.items.push(item);
        doc.commit();
    }

    #[test]
    fn undo_and_redo_walk_the_history() {
        let mut doc = Document::new(200.0, 100.0);
        add(&mut doc, two_point(Kind::Rect, (0.0, 0.0), (10.0, 10.0)));
        add(&mut doc, two_point(Kind::Line, (0.0, 0.0), (10.0, 10.0)));
        doc.undo();
        assert_eq!(doc.state.items.len(), 1);
        doc.redo();
        assert_eq!(doc.state.items.len(), 2);
        doc.undo();
        doc.undo();
        doc.undo();
        assert!(doc.state.items.is_empty() && !doc.can_undo());
        add(&mut doc, two_point(Kind::Arrow, (0.0, 0.0), (10.0, 10.0)));
        assert!(!doc.can_redo());
    }

    #[test]
    fn unchanged_and_cancelled_edits_leave_no_history() {
        let mut doc = Document::new(200.0, 100.0);
        doc.begin();
        doc.commit();
        doc.begin();
        doc.state
            .items
            .push(two_point(Kind::Rect, (0.0, 0.0), (1.0, 1.0)));
        doc.cancel();
        assert!(doc.state.items.is_empty() && !doc.can_undo() && !doc.dirty);
    }

    #[test]
    fn crop_is_clamped_rounded_and_undoable() {
        let mut doc = Document::new(200.0, 100.0);
        assert!(doc.crop(Rect::new(-10.0, 10.4, 60.3, 500.0)));
        assert_eq!(doc.state.crop, Rect::new(0.0, 10.0, 50.0, 90.0));
        assert!(!doc.crop(Rect::new(150.0, 0.0, 20.0, 20.0)));
        doc.undo();
        assert_eq!(doc.state.crop, Rect::new(0.0, 0.0, 200.0, 100.0));
    }

    #[test]
    fn direct_hits_win_over_the_inside_of_a_box() {
        let mut doc = Document::new(200.0, 200.0);
        add(&mut doc, two_point(Kind::Line, (20.0, 50.0), (80.0, 50.0)));
        add(&mut doc, two_point(Kind::Rect, (0.0, 0.0), (100.0, 100.0)));
        assert_eq!(doc.hit_test(Point::new(50.0, 50.0), 2.0), Some(0));
        assert_eq!(doc.hit_test(Point::new(50.0, 80.0), 2.0), Some(1));
        assert_eq!(doc.hit_test(Point::new(150.0, 150.0), 2.0), None);
    }

    #[test]
    fn delete_and_numbering() {
        let mut doc = Document::new(200.0, 200.0);
        for _ in 0..3 {
            let n = doc.next_number();
            let center = Point::new(50.0, 50.0);
            add(
                &mut doc,
                Item {
                    shape: Shape::Number { center, n },
                    style: STYLE,
                },
            );
        }
        assert_eq!(doc.next_number(), 4);
        doc.selected = Some(2);
        doc.delete_selected();
        assert_eq!(doc.next_number(), 3);
        doc.undo();
        assert_eq!(doc.next_number(), 4);
    }
}
