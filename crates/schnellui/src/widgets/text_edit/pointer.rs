use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]

pub enum EditKey<'a> {
    Insert(&'a str),
    Backspace,
    Delete,
    Left {
        select: bool,
        word: bool,
    },
    Right {
        select: bool,
        word: bool,
    },
    /// Line-scoped on a multi-line [`TextArea`](crate::widgets::TextArea); whole-value
    /// on a single-line input.
    Home {
        select: bool,
    },
    End {
        select: bool,
    },
    /// Ctrl+Home: the start of the whole value, on a multi-line
    /// [`TextArea`](crate::widgets::TextArea) as on a single-line input, where it
    /// is the same as [`EditKey::Home`]. Collapses extra carets to one.
    DocStart {
        select: bool,
    },
    /// Ctrl+End: the end of the whole value; see [`EditKey::DocStart`].
    DocEnd {
        select: bool,
    },
    /// Caret up/down one visual line — meaningful only on a multi-line
    /// [`TextArea`](crate::widgets::TextArea); a no-op on a single-line input.
    Up {
        select: bool,
    },
    Down {
        select: bool,
    },
    /// Newline insertion — multi-line only; a single-line input ignores it.
    Enter,
    SelectAll,
    /// Takes back the newest edit (Ctrl+Z); a no-op without history.
    Undo,
    /// Reapplies the edit the last undo took back (Ctrl+Shift+Z, Ctrl+Y).
    Redo,
}

/// The semantic phase of a pointer-selection gesture in an editable text
/// control. Window hosts should send one of the press variants followed by
/// [`TextPointerAction::Drag`] while the primary button remains down.
///
/// [`dispatch_text_pointer`] remains available as the compact caret/extend API;
/// this richer form adds native double-click word selection, triple-click line
/// selection, and unit-preserving drag extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPointerAction {
    /// A normal press, or a Shift-press when `extend` is true.
    Place { extend: bool },
    /// Select the Unicode word-boundary segment under the pointer.
    SelectWord,
    /// Select the pointer's logical line; selects all in a single-line input.
    SelectLine,
    /// Add or remove a collapsed caret without disturbing existing selections.
    /// Native hosts map this to VS Code-style Alt-click.
    AddCaret,
    /// Extend the selection from the press that started the current gesture.
    Drag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointerGranularity {
    Character,
    Word,
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PointerOrigin {
    start: usize,
    end: usize,
    granularity: PointerGranularity,
}

// ---------------------------------------------------------------------------
// caret / boundary helpers (byte indices, grapheme-cluster steps)
// ---------------------------------------------------------------------------

/// Move by the same Unicode segments as a double click. Going backwards
/// skips preceding whitespace, going forwards skips following whitespace.
pub(crate) fn prev_word(s: &str, i: usize) -> usize {
    let end = s[..i].trim_end().len();
    if end == 0 {
        return 0;
    }
    word_range_at(s, prev_boundary(s, end)).0
}

pub(crate) fn next_word(s: &str, i: usize) -> usize {
    let (_, end) = word_range_at(s, i);
    ceil_grapheme(s, s.len() - s[end..].trim_start().len())
}

/// Give the dictionary context on both sides of the caret.
/// Starting the dictionary at the caret could turn a word suffix into a
/// different word, making keyboard movement and double-click disagree.
/// ICU borrows its compiled dictionaries. No segmentation runs during paint.
pub(crate) fn word_range_at(s: &str, i: usize) -> (usize, usize) {
    let i = s.floor_char_boundary(i);
    if i == s.len() {
        return (i, i);
    }
    // Keep word motion local even on long lines. Ordinary spaces and tabs
    // delimit dictionary runs. When selecting whitespace itself, keep the
    // whole run so ICU can distinguish spaces, tabs and line breaks.
    let (base, limit) = if s.as_bytes()[i].is_ascii_whitespace() {
        line_range_at(s, i)
    } else {
        let start = s[..i].rfind([' ', '\t', '\n']).map_or(0, |p| p + 1);
        let end = s[i..].find([' ', '\t', '\n']).map_or(s.len(), |p| i + p);
        (floor_grapheme(s, start), ceil_grapheme(s, end))
    };
    let segmenter = icu_segmenter::WordSegmenter::new_dictionary(Default::default());
    let mut start = base;
    for offset in segmenter.segment_str(&s[base..limit]).skip(1) {
        let end = base + offset;
        // A dictionary break must never split an editor grapheme, even
        // when ICU and unicode-segmentation use different Unicode versions.
        if floor_grapheme(s, end) != end {
            continue;
        }
        if end > i {
            return (start, end);
        }
        start = end;
    }
    (start, limit)
}

/// The line containing `i`, including its trailing newline when one exists.
/// Including the newline makes a line-granularity drag compose cleanly with
/// adjacent selected lines and lets the existing TextArea paint mark it.
pub(crate) fn line_range_at(s: &str, i: usize) -> (usize, usize) {
    let i = i.min(s.len());
    let start = s[..i].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let end = s[i..].find('\n').map(|p| i + p + 1).unwrap_or(s.len());
    (start, end)
}

/// Applies a pointer action without depending on a particular retained editor
/// state. Returns `(caret, anchor)` and updates the gesture origin used by
/// subsequent drags.
pub(crate) fn apply_pointer_selection(
    value: &str,
    anchor: usize,
    origin: &mut Option<PointerOrigin>,
    idx: usize,
    action: TextPointerAction,
    multiline: bool,
) -> (usize, usize) {
    let idx = idx.min(value.len());
    match action {
        TextPointerAction::Place { extend: false } => {
            *origin = Some(PointerOrigin {
                start: idx,
                end: idx,
                granularity: PointerGranularity::Character,
            });
            (idx, idx)
        }
        TextPointerAction::Place { extend: true } => {
            *origin = Some(PointerOrigin {
                start: anchor,
                end: anchor,
                granularity: PointerGranularity::Character,
            });
            (idx, anchor)
        }
        TextPointerAction::SelectWord => {
            let (start, end) = word_range_at(value, idx);
            *origin = Some(PointerOrigin {
                start,
                end,
                granularity: PointerGranularity::Word,
            });
            (end, start)
        }
        TextPointerAction::SelectLine => {
            let (start, end) = if multiline {
                line_range_at(value, idx)
            } else {
                (0, value.len())
            };
            *origin = Some(PointerOrigin {
                start,
                end,
                granularity: PointerGranularity::Line,
            });
            (end, start)
        }
        TextPointerAction::AddCaret => {
            unreachable!("AddCaret is handled by the retained editor state")
        }
        TextPointerAction::Drag => {
            let base = origin.unwrap_or(PointerOrigin {
                start: anchor,
                end: anchor,
                granularity: PointerGranularity::Character,
            });
            match base.granularity {
                PointerGranularity::Character => (idx, base.start),
                PointerGranularity::Word | PointerGranularity::Line => {
                    let (target_start, target_end) = match base.granularity {
                        PointerGranularity::Word => word_range_at(value, idx),
                        PointerGranularity::Line => line_range_at(value, idx),
                        PointerGranularity::Character => unreachable!(),
                    };
                    if target_end <= base.start {
                        (target_start, base.end)
                    } else if target_start >= base.end {
                        (target_end, base.start)
                    } else {
                        (base.end, base.start)
                    }
                }
            }
        }
    }
}

pub(crate) fn pointer_selection_index(
    action: TextPointerAction,
    origin: Option<PointerOrigin>,
    caret_idx: usize,
    hit_idx: usize,
) -> usize {
    match action {
        TextPointerAction::SelectWord | TextPointerAction::SelectLine => hit_idx,
        TextPointerAction::Drag
            if origin.is_some_and(|base| base.granularity != PointerGranularity::Character) =>
        {
            hit_idx
        }
        TextPointerAction::Place { .. } | TextPointerAction::AddCaret | TextPointerAction::Drag => {
            caret_idx
        }
    }
}

/// Only upstream exceptions need storage. Offsets refer to the current
/// value, and are discarded when an edit replaces that value.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Affinity(SmallVec<[usize; 2]>);

impl Affinity {
    pub fn composition(at: usize, end: usize) -> Self {
        let mut affinity = Self::default();
        affinity.set(
            CaretStop {
                byte: at,
                upstream: at == end,
            },
            false,
        );
        affinity
    }

    pub fn stop(&self, byte: usize) -> CaretStop {
        CaretStop {
            byte,
            upstream: self.0.contains(&byte),
        }
    }

    pub fn set(&mut self, stop: CaretStop, additional: bool) -> bool {
        let changed = self.0.contains(&stop.byte) != stop.upstream;
        if !additional {
            self.0.clear();
        }
        if stop.upstream && !self.0.contains(&stop.byte) {
            self.0.push(stop.byte);
        }
        changed
    }
}

/// Move in screen order within a paragraph. A password consists of
/// left-to-right bullets, irrespective of the hidden characters.
pub(crate) fn horizontal<'a>(
    value: &str,
    caret: &mut usize,
    anchor: &mut usize,
    secondary: &mut SmallVec<[TextSelection; 4]>,
    affinity: &mut Affinity,
    key: &EditKey,
    layout: impl Fn(usize) -> Option<(usize, &'a EditLayout)>,
) -> Change {
    let (right, select, word) = match *key {
        EditKey::Left { select, word } => (false, select, word),
        EditKey::Right { select, word } => (true, select, word),
        _ => unreachable!(),
    };
    let mut next = Affinity::default();
    let change = map_selections(caret, anchor, secondary, |selection| {
        let at = selection.caret;
        let visual = layout(at).filter(|(_, l)| l.has_rtl);
        let logical = |at, forward| match (forward, word) {
            (true, false) => next_boundary(value, at),
            (false, false) => prev_boundary(value, at),
            (true, true) => next_word(value, at),
            (false, true) => prev_word(value, at),
        };
        let mut target = if !select && !word && at != selection.anchor {
            let (lo, hi) = selection.range();
            if let Some((base, l)) = visual {
                // Use the two edges *inside* the selection. At a bidi
                // transition the outside edges can coincide on screen.
                let reversed =
                    if lo < base || hi > base + l.row_bytes(l.lines.len().saturating_sub(1)).end {
                        l.rtl
                    } else {
                        let start = l.position(CaretStop::at(lo - base));
                        let end = l.position(CaretStop {
                            byte: hi - base,
                            upstream: true,
                        });
                        if start.0 == end.0 {
                            start.1 > end.1
                        } else {
                            l.rtl
                        }
                    };
                let upstream = right != reversed;
                CaretStop {
                    byte: if upstream { hi } else { lo },
                    upstream,
                }
            } else {
                affinity.stop(if right { hi } else { lo })
            }
        } else if let Some((base, l)) = visual {
            let current = CaretStop {
                byte: at - base,
                upstream: affinity.stop(at).upstream,
            };
            if let Some((near, far)) = l.neighbour(current, right) {
                let mut dest = CaretStop {
                    byte: base + far.byte,
                    ..far
                };
                if word && near.byte != far.byte {
                    let forward = far.byte > near.byte;
                    let word = logical(base + near.byte, forward);
                    let limit = base + l.word_limit(near, far, right);
                    dest.byte = if forward {
                        word.min(limit)
                    } else {
                        word.max(limit)
                    };
                    dest.upstream = forward;
                }
                dest
            } else {
                let forward = right != l.rtl;
                let edge = if forward {
                    base + l.row_bytes(l.lines.len().saturating_sub(1)).end
                } else {
                    base
                };
                if edge == at {
                    CaretStop::at(logical(at, forward))
                } else {
                    affinity.stop(at)
                }
            }
        } else {
            CaretStop::at(logical(at, right))
        };
        target.byte = ceil_grapheme(value, target.byte);
        if target.byte == at && visual.is_none() {
            target = affinity.stop(at);
        }
        next.set(target, true);
        TextSelection {
            caret: target.byte,
            anchor: if select {
                selection.anchor
            } else {
                target.byte
            },
        }
    });
    let moved = *affinity != next;
    *affinity = next;
    if moved && change == Change::None {
        Change::Caret
    } else {
        change
    }
}
