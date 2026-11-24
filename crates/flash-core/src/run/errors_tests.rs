use std::time::Duration;

use super::*;

fn place(line: &str) -> Option<(&str, u32, Option<u32>)> {
    parse_error_line(line).map(|p| (p.path, p.line, p.col))
}

#[test]
fn parses_each_format() {
    assert_eq!(
        place("src/a.c:3:5: error: x"),
        Some(("src/a.c", 3, Some(5)))
    );
    assert_eq!(place("a.txt:12:match"), Some(("a.txt", 12, None)));
    assert_eq!(
        place("  --> crates/x/src/lib.rs:40:9"),
        Some(("crates/x/src/lib.rs", 40, Some(9)))
    );
    assert_eq!(
        place("  File \"/tmp/t.py\", line 7, in <module>"),
        Some(("/tmp/t.py", 7, None))
    );
    assert_eq!(place("Makefile:3:"), Some(("Makefile", 3, None)));
}

#[test]
fn rejects_lookalikes() {
    for line in [
        "12:30:45",
        "error[E0308]: mismatched types",
        "warning: unused",
        "http://host:80/x",
        "a.c:0:1",
        "a.c:x:1",
        "",
    ] {
        assert_eq!(place(line), None, "{line:?}");
    }
    let long = format!("{}:3:", "a".repeat(10_000));
    assert_eq!(place(&long), None);
}

#[test]
fn review_a_number_cut_by_the_scan_cap_is_not_read() {
    // The owner's reproducer: the cap fell inside `42`, and the column
    // was read as 4. A number that ends at the cap is taken only if what
    // follows it was seen.
    let place_at_cap = |tail: &str| {
        let head = format!("a.c:1:{tail}");
        let path = format!("{}{head}", "d".repeat(ERROR_SCAN_MAX - head.len()));
        assert_eq!(path.len(), ERROR_SCAN_MAX);
        path
    };
    let cut = place_at_cap("4") + "2: error";
    let path = &cut[..ERROR_SCAN_MAX - "a.c:1:4".len() + 3];
    assert_eq!(place(&cut), Some((path, 1, None)), "the column is unknown");
    let cut = place_at_cap("4") + ": error";
    assert_eq!(
        place(&cut),
        Some((path, 1, Some(4))),
        "its delimiter was seen"
    );
    // A line that ends at the cap is whole.
    assert_eq!(place(&place_at_cap("4")), Some((path, 1, Some(4))));
}

#[test]
fn review_a_number_cut_from_what_follows_it_is_not_read() {
    // Owner review 4: `file.c:7x` is not a place, but with the cap right
    // after the `7` the `x` was not seen and line 7 was read. A number at
    // the cap counts only if the next character could end it.
    assert_eq!(place("file.c:7x"), None);
    let at_cap = |head: &str, rest: &str| {
        let pad = "d".repeat(ERROR_SCAN_MAX - head.len());
        format!("{pad}{head}{rest}")
    };
    assert_eq!(place(&at_cap("file.c:7", "x: error")), None);
    // A column cut from its `x`: the line stays, as without the cap.
    let line = at_cap("a.c:1:4", "x");
    let path = &line[..ERROR_SCAN_MAX - "a.c:1:4".len() + 3];
    assert_eq!(place(&line), Some((path, 1, None)));
    // Whitespace after it ends the number.
    assert_eq!(
        place(&at_cap("a.c:1:4", " error")),
        Some((path, 1, Some(4)))
    );
}

#[test]
fn formats_elapsed_time() {
    assert_eq!(format_elapsed(Duration::from_millis(3200)), "3.2s");
    assert_eq!(format_elapsed(Duration::from_millis(59_940)), "59.9s");
    assert_eq!(format_elapsed(Duration::from_secs(245)), "4m05s");
}
