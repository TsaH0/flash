//! Status-line segments (Stage 13c D4): text plugins add to the status
//! line, drawn after the position and before the message.
//!
//! A segment is a function of the focused view. Its text is kept with the
//! (view, revision, mode) it was made for and made again, at the end of
//! an operation, only when one of those changed, so nothing runs per key
//! while nothing changes. A segment should only read: what it changes is
//! not delivered as events until the next operation.

use std::num::NonZeroU8;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use super::{Editor, ModeId, ViewId};
use crate::document::Revision;
use crate::width::grapheme_width;
use crate::{Owner, OwnerError};

/// A segment's text, at most (terminal cells; more is cut).
pub const MAX_SEGMENT_CELLS: usize = 64;
/// Segments at once, at most.
pub const MAX_SEGMENTS: usize = 32;

/// What makes a segment's text: `None` for none (or an error, which the
/// function reports itself).
pub type SegmentFn = dyn Fn(&mut Editor, ViewId) -> Option<String>;

/// Why a segment is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentError {
    /// Another owner's segment has this name.
    Taken(String),
    /// [`MAX_SEGMENTS`] are registered.
    Full,
    /// An empty name, or one over 64 bytes.
    Name,
    Owner(OwnerError),
}

impl std::fmt::Display for SegmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SegmentError::Taken(n) => write!(f, "segment {n:?} belongs to another plugin"),
            SegmentError::Full => write!(f, "at most {MAX_SEGMENTS} segments"),
            SegmentError::Name => write!(f, "a segment's name is 1 to 64 bytes"),
            SegmentError::Owner(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SegmentError {}

#[derive(Clone)]
struct Segment {
    owner: Owner,
    name: String,
    run: Arc<SegmentFn>,
    made_for: Option<(ViewId, Revision, ModeId)>,
    text: String,
}

#[derive(Clone, Default)]
pub(crate) struct Segments {
    list: Vec<Segment>,
    /// Running one now: a refresh inside it does nothing.
    busy: bool,
}

impl std::fmt::Debug for Segments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.list.iter().map(|s| (&s.name, &s.text)))
            .finish()
    }
}

/// `text` on one line, cut to [`MAX_SEGMENT_CELLS`].
fn fit(text: &str) -> String {
    let tab = NonZeroU8::new(4).expect("4");
    let mut out = String::new();
    let mut cells = 0;
    for g in text.graphemes(true) {
        let g = if g.chars().any(char::is_control) {
            " "
        } else {
            g
        };
        let w = grapheme_width(g, cells, tab);
        if cells + w > MAX_SEGMENT_CELLS {
            break;
        }
        cells += w;
        out.push_str(g);
    }
    out
}

impl Editor {
    /// Adds segment `name`, made by `run`, as `owner`; the same owner's
    /// segment of that name is replaced. Drawn in the order added.
    pub fn add_segment(
        &mut self,
        name: &str,
        owner: Owner,
        run: impl Fn(&mut Editor, ViewId) -> Option<String> + 'static,
    ) -> Result<(), SegmentError> {
        self.owners.check(owner).map_err(SegmentError::Owner)?;
        if name.is_empty() || name.len() > 64 {
            return Err(SegmentError::Name);
        }
        let segment = Segment {
            owner,
            name: name.to_owned(),
            run: Arc::new(run),
            made_for: None,
            text: String::new(),
        };
        let full = self.segments.list.len() >= MAX_SEGMENTS;
        match self.segments.list.iter_mut().find(|s| s.name == name) {
            Some(s) if s.owner != owner => Err(SegmentError::Taken(name.to_owned())),
            Some(s) => {
                *s = segment;
                Ok(())
            }
            None if full => Err(SegmentError::Full),
            None => {
                self.segments.list.push(segment);
                Ok(())
            }
        }
    }

    /// Removes segment `name` if `owner` added it; whether it did.
    pub fn remove_segment(&mut self, name: &str, owner: Owner) -> bool {
        let before = self.segments.list.len();
        self.segments
            .list
            .retain(|s| !(s.name == name && s.owner == owner));
        self.segments.list.len() != before
    }

    /// The segments' texts for the focused view, in order, the empty ones
    /// left out.
    pub fn segment_texts(&self) -> impl Iterator<Item = &str> {
        let focus = self.focus;
        self.segments
            .list
            .iter()
            .filter(move |s| s.made_for.is_some_and(|(v, _, _)| Some(v) == focus))
            .map(|s| s.text.as_str())
            .filter(|t| !t.is_empty())
    }

    /// Makes again the segments whose (view, revision, mode) is not the
    /// focused view's; whether any text changed. O(segments) when none.
    pub(crate) fn refresh_segments(&mut self) -> bool {
        if self.segments.list.is_empty() || self.segments.busy {
            return false;
        }
        let Some(view) = self.focus else {
            return false;
        };
        let Some((v, doc)) = self.view_document(view) else {
            return false;
        };
        let now = (view, doc.revision(), v.mode());
        let mut changed = false;
        let mut i = 0;
        while i < self.segments.list.len() {
            let s = &self.segments.list[i];
            if s.made_for == Some(now) {
                i += 1;
                continue;
            }
            let (run, owner, name) = (s.run.clone(), s.owner, s.name.clone());
            self.segments.busy = true;
            let text = self.acting_as(owner, |ed| run(ed, view));
            self.segments.busy = false;
            let text = fit(&text.unwrap_or_default());
            // The function may have removed segments: find this one again.
            if let Some(s) = self
                .segments
                .list
                .iter_mut()
                .find(|s| s.name == name && s.owner == owner)
            {
                changed |= s.text != text || s.made_for.is_none_or(|(v, _, _)| v != view);
                s.text = text;
                s.made_for = Some(now);
            }
            i += 1;
        }
        changed
    }

    /// Marks `owner`'s segments to be made again at the end of the
    /// operation, though their view, revision and mode did not move: what
    /// they show came from elsewhere (Stage 13e: git's counts, new
    /// diagnostics).
    pub fn segments_stale(&mut self, owner: Owner) {
        for s in self.segments.list.iter_mut().filter(|s| s.owner == owner) {
            s.made_for = None;
        }
    }

    /// Makes `owner`'s segments again at the end of this operation, though
    /// nothing they are kept by changed (Stage 14a: a plugin's own state
    /// did, as Emacs's `force-mode-line-update`).
    pub fn refresh_segments_of(&mut self, owner: Owner) {
        for s in self.segments.list.iter_mut().filter(|s| s.owner == owner) {
            s.made_for = None;
        }
    }

    /// Drops `owner`'s segments (an unload).
    pub(crate) fn remove_segments(&mut self, owner: Owner) {
        self.segments.list.retain(|s| s.owner != owner);
    }
}
