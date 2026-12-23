//! Geometry shared by the two editors. A logical byte boundary can have
//! two visual positions at a bidi transition. Upstream attaches it to the
//! preceding character, downstream to the following one.

use super::{Brush, ShapedText};
use parley::Layout;
use std::ops::Range;
use unicode_segmentation::GraphemeCursor;

/// The grapheme-cluster boundary before byte `i`. Caret steps, Backspace and
/// Delete move by user-perceived characters (UAX #29), so a combining accent,
/// an emoji modifier sequence or a flag is never split.
pub(crate) fn prev_boundary(s: &str, i: usize) -> usize {
    let i = s.floor_char_boundary(i);
    GraphemeCursor::new(i, s.len(), true)
        .prev_boundary(s, 0)
        .ok()
        .flatten()
        .unwrap_or(0)
}

/// The grapheme-cluster boundary after byte `i`; see [`prev_boundary`].
pub(crate) fn next_boundary(s: &str, i: usize) -> usize {
    let i = s.floor_char_boundary(i);
    GraphemeCursor::new(i, s.len(), true)
        .next_boundary(s, 0)
        .ok()
        .flatten()
        .unwrap_or(s.len())
}

pub(crate) fn floor_grapheme(s: &str, at: usize) -> usize {
    if at == s.len() || GraphemeCursor::new(at, s.len(), true).is_boundary(s, 0) == Ok(true) {
        at
    } else {
        prev_boundary(s, at)
    }
}

/// Snap a byte position to the end of a newly formed grapheme.
pub(crate) fn ceil_grapheme(s: &str, at: usize) -> usize {
    if GraphemeCursor::new(at, s.len(), true).is_boundary(s, 0) == Ok(true) {
        at
    } else {
        next_boundary(s, at)
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct CaretStop {
    pub byte: usize,
    pub upstream: bool,
}

impl CaretStop {
    pub fn at(byte: usize) -> Self {
        Self {
            byte,
            upstream: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Cell {
    start: u32,
    end: u32,
    advance: f32,
    rtl: bool,
}

impl Cell {
    fn edge(self, right: bool) -> CaretStop {
        let upstream = right != self.rtl;
        CaretStop {
            byte: if upstream { self.end } else { self.start } as usize,
            upstream,
        }
    }
}

struct Row {
    bytes: Range<usize>,
    cells: Range<usize>,
}

#[derive(Default)]
pub(crate) struct EditLayout {
    pub shaped: ShapedText,
    cells: Vec<Cell>,
    rows: Vec<Row>,
    pub rtl: bool,
    pub has_rtl: bool,
}

impl std::ops::Deref for EditLayout {
    type Target = ShapedText;
    fn deref(&self) -> &ShapedText {
        &self.shaped
    }
}

impl EditLayout {
    pub(super) fn clear_clusters(&mut self) {
        self.rows.clear();
        self.cells.clear();
        self.rtl = false;
        self.has_rtl = false;
    }

    pub(super) fn collect_clusters(&mut self, text: &str, layout: &Layout<Brush>) {
        self.clear_clusters();
        if text.is_ascii()
            && self.glyphs.len() == text.len()
            && self
                .glyphs
                .iter()
                .enumerate()
                .all(|(i, g)| g.cluster as usize == i)
        {
            return;
        }
        self.rtl = layout.is_rtl();
        for line in layout.lines() {
            let start = self.cells.len();
            // A font change or a soft break in older Parley can put a
            // combining mark in its own run. Assign the whole grapheme to
            // the row with its base, and never expose an interior stop.
            let source = line.text_range();
            let row = ceil_grapheme(text, source.start)..ceil_grapheme(text, source.end);
            for run in line.runs() {
                let rtl = run.is_rtl();
                self.has_rtl |= rtl;
                for cluster in run.visual_clusters() {
                    let source = cluster.text_range();
                    let bytes = floor_grapheme(text, source.start).max(row.start)
                        ..ceil_grapheme(text, source.end).min(row.end);
                    if bytes.is_empty() {
                        continue;
                    }
                    // Older shapers and font fallback can split a single
                    // user-perceived character into several clusters.
                    if self.cells.len() > start {
                        let last = self.cells.last_mut().unwrap();
                        if (last.start as usize) < bytes.end && (last.end as usize) > bytes.start {
                            last.start = last.start.min(bytes.start as u32);
                            last.end = last.end.max(bytes.end as u32);
                            last.advance += cluster.advance();
                            continue;
                        }
                    }
                    // Parley apportions ligature advances across the
                    // constituent graphemes, including ones without glyphs.
                    self.cells.push(Cell {
                        start: bytes.start as u32,
                        end: bytes.end as u32,
                        advance: cluster.advance(),
                        rtl,
                    });
                }
            }
            self.rows.push(Row {
                bytes: row,
                cells: start..self.cells.len(),
            });
        }
    }

    pub fn row_bytes(&self, row: usize) -> Range<usize> {
        if let Some(r) = self.rows.get(row) {
            return r.bytes.clone();
        }
        let Some(line) = self.lines.get(row) else {
            return 0..0;
        };
        let start = line.glyph_start as usize;
        start..start + line.glyph_count as usize
    }

    fn cells(&self, row: usize) -> impl DoubleEndedIterator<Item = Cell> + ExactSizeIterator + '_ {
        let range = self
            .rows
            .get(row)
            .map_or_else(|| self.row_bytes(row), |r| r.cells.clone());
        range.map(|i| {
            if self.rows.is_empty() {
                Cell {
                    start: i as u32,
                    end: i as u32 + 1,
                    advance: self.glyphs[i].x_advance,
                    rtl: false,
                }
            } else {
                self.cells[i]
            }
        })
    }

    fn origin(&self, row: usize) -> f32 {
        // Flat editors paint with a zero pen. Wrapped paint uses line offsets.
        if self.lines.len() > 1 {
            self.lines[row].x
        } else {
            0.0
        }
    }

    /// The row, visual boundary index, and physical x of a logical caret.
    fn locate(&self, stop: CaretStop) -> (usize, usize, f32) {
        let row = if self.rows.is_empty() {
            self.lines
                .partition_point(|l| l.glyph_start as usize <= stop.byte)
        } else {
            self.rows.partition_point(|r| r.bytes.start <= stop.byte)
        }
        .saturating_sub(1);
        let mut x = self.origin(row);
        let mut fallback = (row, 0, x);
        for (i, c) in self.cells(row).enumerate() {
            // Composition may combine with adjacent text. There is no
            // interior caret in such a cell, so use its logical end.
            if (c.start as usize) < stop.byte && stop.byte < c.end as usize {
                return if c.rtl {
                    (row, i, x)
                } else {
                    (row, i + 1, x + c.advance)
                };
            }
            for right in [false, true] {
                let edge = c.edge(right);
                if edge.byte == stop.byte {
                    fallback = (row, i + usize::from(right), x);
                    if edge.upstream == stop.upstream {
                        return fallback;
                    }
                }
                if !right {
                    x += c.advance;
                }
            }
        }
        fallback
    }

    pub fn position(&self, stop: CaretStop) -> (usize, f32) {
        let (row, _, x) = self.locate(stop);
        (row, x)
    }

    /// Return the nearest caret and the character under the pointer separately.
    pub fn hit(&self, row: usize, x: f32) -> (CaretStop, usize) {
        let mut pen = self.origin(row);
        let bytes = self.row_bytes(row);
        let mut tail = CaretStop::at(bytes.start);
        for c in self.cells(row) {
            let right = x >= pen + c.advance * 0.5;
            tail = c.edge(right);
            // The final boundary of a continued row belongs to the next
            // row. Keep pointer placement on the row that was clicked.
            if tail.byte == bytes.end && row + 1 < self.lines.len() {
                tail = CaretStop::at(c.start as usize);
            }
            pen += c.advance;
            if x < pen {
                return (tail, c.start as usize);
            }
        }
        (tail, tail.byte)
    }

    /// Visual neighbour, returning both edges of the traversed character.
    /// The caller handles crossing hard line breaks.
    pub fn neighbour(&self, stop: CaretStop, right: bool) -> Option<(CaretStop, CaretStop)> {
        let (row, at, _) = self.locate(stop);
        let mut cells = self.cells(row);
        let c = if right {
            cells.nth(at)
        } else {
            at.checked_sub(1).and_then(|i| cells.nth(i))
        };
        if let Some(c) = c {
            return Some((c.edge(!right), c.edge(right)));
        }
        let forward = right != self.rtl;
        let other = if forward {
            row + 1
        } else {
            row.checked_sub(1)?
        };
        if other >= self.lines.len() {
            return None;
        }
        let mut cells = self.cells(other);
        let c = if right {
            cells.next()?
        } else {
            cells.next_back()?
        };
        let near = c.edge(!right);
        Some((
            near,
            if near.byte != stop.byte {
                near
            } else {
                c.edge(right)
            },
        ))
    }

    /// Unicode word boundaries can span changes of direction. Stop at
    /// the first such transition so a word key cannot jump backwards
    /// through the run on the other side of a bidi boundary.
    pub fn word_limit(&self, near: CaretStop, far: CaretStop, right: bool) -> usize {
        let forward = far.byte > near.byte;
        let rtl = forward != right;
        let other = self.cells.iter().filter(|cell| cell.rtl != rtl);
        if forward {
            other
                .map(|c| c.start as usize)
                .filter(|&b| b >= far.byte)
                .min()
                .unwrap_or_else(|| self.rows.last().map_or(0, |row| row.bytes.end))
        } else {
            other
                .map(|c| c.end as usize)
                .filter(|&b| b <= far.byte)
                .max()
                .unwrap_or(0)
        }
    }

    /// A logical selection can cover several disjoint intervals on one row.
    pub fn intervals(&self, row: usize, range: Range<usize>, mut emit: impl FnMut(f32, f32)) {
        let mut x = self.origin(row);
        let mut start = None;
        for c in self.cells(row) {
            if (c.start as usize) < range.end && (c.end as usize) > range.start {
                start.get_or_insert(x);
            } else if let Some(left) = start.take() {
                emit(left, x);
            }
            x += c.advance;
        }
        if let Some(left) = start {
            emit(left, x);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{ShapeOptions, TextShaper, WrapMode};
    use unicode_segmentation::UnicodeSegmentation;

    #[test]
    fn hits_and_carets_stay_on_graphemes_across_scripts_and_wraps() {
        let mut shaper = TextShaper::new();
        let mut layout = EditLayout::default();
        for text in [
            "שָׁלוֹם עולם שלום עולם",
            "السَّلَامُ عَلَيْكُمْ",
            "א 123 abc 456 ב",
            "e\u{301}👍🏽👨‍👩‍👧‍👦🇩🇪",
            "สวัสดีครับ 世界こんにちは",
            "क्षत्रिय नमस्ते",
            "abc אבג 123 xyz",
            "plain ASCII text",
        ] {
            let boundaries: Vec<_> = text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            for width in [None, Some(64.0)] {
                shaper.shape_editor_into(
                    text,
                    &ShapeOptions::new(16.0)
                        .wrap(WrapMode::Anywhere)
                        .max_width(width),
                    &mut layout,
                );
                let mut end = 0;
                for row in 0..layout.lines.len() {
                    let bytes = layout.row_bytes(row);
                    assert_eq!(bytes.start, end, "{text:?} {row}");
                    end = bytes.end;
                    for x in -2..(layout.width.ceil() as i32 + 4) {
                        let (hit, _) = layout.hit(row, x as f32);
                        assert!(
                            boundaries.contains(&hit.byte),
                            "{text:?} {hit:?} {bytes:?} {width:?}"
                        );
                        assert_eq!(layout.position(hit).0, row, "{text:?} {hit:?} {bytes:?}");
                    }
                }
                assert_eq!(end, text.len(), "{text:?}");
            }
        }
    }
}
