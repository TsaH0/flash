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
fn formats_elapsed_time() {
    assert_eq!(format_elapsed(Duration::from_millis(3200)), "3.2s");
    assert_eq!(format_elapsed(Duration::from_millis(59_940)), "59.9s");
    assert_eq!(format_elapsed(Duration::from_secs(245)), "4m05s");
}
