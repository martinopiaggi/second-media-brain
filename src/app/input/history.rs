//! What Ctrl+Z takes back while a text field has the keyboard. It lives and dies with the text the field shows:
//! see `TextInput::set_text`.

use std::{collections::VecDeque, ops::Range};

use gpui::SharedString;

const MAX_STEPS: usize = 100;
/// Each step keeps a whole text, so long ones are also limited by size. The latest step always stays.
const MAX_BYTES: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub text: SharedString,
    pub selected: Range<usize>,
    pub reversed: bool,
}

/// How an edit was made, which decides whether it belongs to the step before it.
pub(super) enum Edit {
    /// Characters typed over this range. A word is one step.
    Typed(Range<usize>),
    /// One character removed with Backspace or Delete. A run of them is one step.
    Erased(Range<usize>),
    /// A step of its own: a paste, a cut, a composition.
    Whole,
}

/// Where the next keystroke has to be to continue the latest step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Run {
    Typing(usize),
    Erasing(usize),
}

#[derive(Default)]
pub(super) struct History {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    /// The field before an edit not committed yet: an input method may rewrite its text many times.
    pending: Option<Snapshot>,
    run: Option<Run>,
}

impl History {
    /// Must be called before every change of the text; only the first one until `commit` counts.
    pub fn begin(&mut self, before: Snapshot) {
        self.pending.get_or_insert(before);
    }

    /// Ends the pending edit, which left `text` in the field.
    pub fn commit(&mut self, text: &str, edit: Edit) {
        let Some(before) = self.pending.take().filter(|before| before.text != text) else { return };
        self.redo.clear();
        let (joins, run) = match edit {
            Edit::Typed(range) => {
                let new_word = text[..range.start].ends_with(char::is_whitespace)
                    && !text[range.start..].starts_with(char::is_whitespace);
                let joins = range.is_empty() && !new_word && self.run == Some(Run::Typing(range.start));
                let typed = text.len() + range.len() - before.text.len();
                (joins, Some(Run::Typing(range.start + typed)))
            }
            Edit::Erased(range) => {
                let joins = [range.start, range.end].iter().any(|&at| self.run == Some(Run::Erasing(at)));
                (joins, Some(Run::Erasing(range.start)))
            }
            Edit::Whole => (false, None),
        };
        self.run = run;
        if !joins {
            self.undo.push_back(before);
            self.trim();
        }
    }

    /// Drops the oldest steps past the limits. Redo needs none: it only holds what came out of here.
    fn trim(&mut self) {
        let mut bytes: usize = self.undo.iter().map(|step| step.text.len()).sum();
        while self.undo.len() > MAX_STEPS || (bytes > MAX_BYTES && self.undo.len() > 1) {
            bytes -= self.undo.pop_front().map_or(0, |step| step.text.len());
        }
    }

    /// Nothing while composing: the input method still holds the text it would take away.
    pub fn undo(&mut self, now: Snapshot) -> Option<Snapshot> {
        if self.pending.is_some() {
            return None;
        }
        let before = self.undo.pop_back()?;
        self.redo.push(now);
        self.run = None;
        Some(before)
    }

    pub fn redo(&mut self, now: Snapshot) -> Option<Snapshot> {
        if self.pending.is_some() {
            return None;
        }
        let after = self.redo.pop()?;
        self.undo.push_back(now);
        self.run = None;
        Some(after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(text: String) -> Snapshot {
        Snapshot { selected: text.len()..text.len(), text: text.into(), reversed: false }
    }

    #[test]
    fn old_steps_are_dropped_by_number_and_by_size() {
        let mut history = History::default();
        for n in 0..MAX_STEPS + 20 {
            history.begin(snapshot(n.to_string()));
            history.commit(&(n + 1).to_string(), Edit::Whole);
        }
        assert_eq!(history.undo.len(), MAX_STEPS);
        assert_eq!(history.undo[0].text, "20");

        let mut history = History::default();
        for n in 1..=6 {
            history.begin(snapshot("x".repeat(MAX_BYTES / 4 + n)));
            history.commit("", Edit::Whole);
        }
        assert_eq!(history.undo.len(), 3);
        history.begin(snapshot("x".repeat(MAX_BYTES * 2)));
        history.commit("", Edit::Whole);
        assert_eq!(history.undo.len(), 1, "the latest edit can always be undone");
    }
}
