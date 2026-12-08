//! Multibuffer excerpt routing (ADR-018): the pure part.
//!
//! A multibuffer's text is its excerpts' contents in order, each followed
//! by one `"\n"` separator: excerpt `i` holds bytes
//! `starts[i] .. starts[i] + contents[i]`, its separator the byte after.
//! An excerpt's content is its source span (whole lines) without the
//! span's final line break, so the separator stands for that break (or
//! for none, at the end of a file without one).
//!
//! An edit of the multibuffer belongs to the excerpt whose content holds
//! it, ends included: inserting at a content's end goes to that excerpt,
//! at the next excerpt's start to the next. An edit that touches a
//! separator, or lies past the last one, belongs to none
//! ([`Crossing`]).

use compact_str::CompactString;

#[cfg(test)]
mod proptests;

/// An edit routed to an excerpt, in offsets within its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routed {
    pub excerpt: usize,
    pub start: usize,
    pub end: usize,
    pub text: CompactString,
}

/// An edit that is in no one excerpt's content: `start..end` in the
/// multibuffer's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crossing {
    pub start: usize,
    pub end: usize,
}

/// Each excerpt's start in the multibuffer's text, given each content's
/// length. O(excerpts).
pub fn starts(contents: &[usize]) -> Vec<usize> {
    let mut at = 0;
    contents
        .iter()
        .map(|&len| {
            let start = at;
            at += len + 1;
            start
        })
        .collect()
}

/// Routes `edits` (`(start, end, text)` in the multibuffer's text, sorted
/// and disjoint, as one change set's) to the excerpts whose contents have
/// lengths `contents`. All or nothing: the first edit in no one content
/// is the error. O(edits + excerpts).
pub fn route(
    contents: &[usize],
    edits: &[(usize, usize, CompactString)],
) -> Result<Vec<Routed>, Crossing> {
    let starts = starts(contents);
    let mut out = Vec::with_capacity(edits.len());
    let mut i = 0;
    for (start, end, text) in edits {
        let crossing = Crossing {
            start: *start,
            end: *end,
        };
        // The excerpt whose content could hold `start`: the last whose
        // start is at or before it.
        while i + 1 < starts.len() && starts[i + 1] <= *start {
            i += 1;
        }
        let (Some(&at), Some(&len)) = (starts.get(i), contents.get(i)) else {
            return Err(crossing);
        };
        if *start < at || *end > at + len {
            return Err(crossing);
        }
        out.push(Routed {
            excerpt: i,
            start: start - at,
            end: end - at,
            text: text.clone(),
        });
    }
    Ok(out)
}

/// The content an excerpt shows for source span text `span`: without one
/// final line break.
pub fn content(span: &str) -> &str {
    span.strip_suffix('\n').unwrap_or(span)
}

/// The multibuffer's text for these contents.
pub fn join<'a>(contents: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for c in contents {
        out.push_str(c);
        out.push('\n');
    }
    out
}

/// The smallest replacement turning `old` into `new`: `(start, end,
/// text)` in `old`, on char boundaries; `None` if they are equal.
pub fn diff(old: &str, new: &str) -> Option<(usize, usize, String)> {
    if old == new {
        return None;
    }
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let max = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    Some((
        prefix,
        old.len() - suffix,
        new[prefix..new.len() - suffix].to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(s: usize, e: usize, t: &str) -> (usize, usize, CompactString) {
        (s, e, t.into())
    }

    #[test]
    fn edits_route_to_the_content_holding_them() {
        // "ab\n" "\n" "cde\n": contents 2, 0, 3.
        let contents = [2, 0, 3];
        assert_eq!(starts(&contents), [0, 3, 4]);
        let r = route(
            &contents,
            &[edit(2, 2, "x"), edit(3, 3, "y"), edit(4, 5, "")],
        )
        .unwrap();
        let at: Vec<(usize, usize, usize)> =
            r.iter().map(|r| (r.excerpt, r.start, r.end)).collect();
        assert_eq!(at, [(0, 2, 2), (1, 0, 0), (2, 0, 1)]);
        // The separator, a span across it, and past the last one.
        assert!(route(&contents, &[edit(2, 3, "")]).is_err());
        assert!(route(&contents, &[edit(1, 5, "")]).is_err());
        assert!(route(&contents, &[edit(8, 8, "z")]).is_err());
        assert!(route(&[], &[edit(0, 0, "z")]).is_err());
    }

    #[test]
    fn diff_is_the_smallest_replacement() {
        assert_eq!(diff("abc", "abc"), None);
        assert_eq!(diff("abc", "axc"), Some((1, 2, "x".into())));
        assert_eq!(diff("aa", "aaa"), Some((2, 2, "a".into())));
        assert_eq!(diff("é", "è"), Some((0, 2, "è".into())));
        assert_eq!(content("a\nb\n"), "a\nb");
        assert_eq!(join(["a", ""]), "a\n\n");
    }
}
