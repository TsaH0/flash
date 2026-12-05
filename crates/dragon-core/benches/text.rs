//! Criterion micro-benchmarks for `Text`.
//!
//! Run: `cargo bench -p dragon-core --features internals --bench text`
//! UTF-16 metric overhead: run once with `-- --save-baseline plain`, then with
//! `--features internals,utf16 -- --baseline plain`.

mod common;

use std::hint::black_box;
use std::time::Duration;

use common::{Fixture, random_offsets, random_ranges};
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use dragon_core::internals::{text_delete, text_insert, text_replace};
use dragon_core::{Direction, Text};

const N: usize = 1024;

fn edit_fixtures() -> Vec<Fixture> {
    vec![
        common::small(),
        common::medium(),
        common::large(),
        common::one_line(),
        common::unicode(),
    ]
}

/// Cycles through precomputed inputs so each iteration hits a new position.
struct Cycle<T> {
    items: Vec<T>,
    i: usize,
}

impl<T: Clone> Cycle<T> {
    fn new(items: Vec<T>) -> Self {
        Self { items, i: 0 }
    }
    fn next(&mut self) -> T {
        let item = self.items[self.i].clone();
        self.i = (self.i + 1) % self.items.len();
        item
    }
}

fn edits(c: &mut Criterion) {
    for fx in edit_fixtures() {
        let text = Text::from(fx.content.as_str());
        let mut g = c.benchmark_group(format!("edit/{}", fx.name));

        // Uniquely owned text: insert one char then delete it, so the fixture
        // does not grow. Reported time is for the pair.
        // Built separately so its tree shares nothing with `text`.
        let mut t = Text::from(fx.content.as_str());
        let mut offsets = Cycle::new(random_offsets(&t, N, 10));
        g.bench_function("insert+delete char (owned)", |b| {
            b.iter(|| {
                let o = offsets.next();
                text_insert(&mut t, o, "x").unwrap();
                text_delete(&mut t, o..o + 1).unwrap();
            })
        });

        // Edit on a text whose tree is shared with a snapshot: the edit must
        // copy the path it touches. This is the cost of the first edit after
        // handing a snapshot to a background worker.
        let mut offsets = Cycle::new(random_offsets(&text, N, 11));
        g.bench_function("insert char (after snapshot)", |b| {
            b.iter_batched_ref(
                || (text.snapshot(), offsets.next()),
                |(t, o)| text_insert(t, *o, "x").unwrap(),
                BatchSize::SmallInput,
            )
        });

        for (label, max_len) in [
            ("delete <=16B (after snapshot)", 16),
            ("delete <=4KB (after snapshot)", 4096),
        ] {
            let mut ranges = Cycle::new(random_ranges(&text, N, max_len, 12));
            g.bench_function(label, |b| {
                b.iter_batched_ref(
                    || (text.snapshot(), ranges.next()),
                    |(t, r)| text_delete(t, r.clone()).unwrap(),
                    BatchSize::SmallInput,
                )
            });
        }

        let mut ranges = Cycle::new(random_ranges(&text, N, 16, 13));
        g.bench_function("replace <=16B with 10B (after snapshot)", |b| {
            b.iter_batched_ref(
                || (text.snapshot(), ranges.next()),
                |(t, r)| text_replace(t, r.clone(), "replacemnt").unwrap(),
                BatchSize::SmallInput,
            )
        });
        g.finish();
    }
}

fn queries(c: &mut Criterion) {
    for fx in [
        common::small(),
        common::medium(),
        common::large(),
        common::unicode(),
    ] {
        let text = Text::from(fx.content.as_str());
        let mut g = c.benchmark_group(format!("query/{}", fx.name));

        let mut offsets = Cycle::new(random_offsets(&text, N, 20));
        g.bench_function("line_of_offset", |b| {
            b.iter(|| text.line_of_offset(offsets.next()).unwrap())
        });

        let lines = text.line_count();
        let mut line_idx = Cycle::new((0..N).map(|i| i * 7919 % lines).collect());
        g.bench_function("line_start", |b| {
            b.iter(|| text.line_start(line_idx.next()).unwrap())
        });
        g.bench_function("line_range", |b| {
            b.iter(|| text.line_range(line_idx.next()).unwrap())
        });

        g.bench_function("check_offset", |b| {
            b.iter(|| text.check_offset(offsets.next()))
        });
        g.bench_function("is_grapheme_boundary", |b| {
            b.iter(|| text.is_grapheme_boundary(offsets.next()))
        });

        g.bench_function("move_graphemes_16_fwd", |b| {
            b.iter(|| text.move_graphemes(offsets.next(), 16, Direction::Forward))
        });
        g.bench_function("move_graphemes_16_back", |b| {
            b.iter(|| text.move_graphemes(offsets.next(), 16, Direction::Backward))
        });

        g.bench_function("snapshot", |b| b.iter(|| black_box(text.snapshot())));
        g.finish();
    }
}

/// Documents why Text does not use crop's grapheme check: crop's cost grows
/// with the distance from the offset to the end of the rope.
fn grapheme_crop_comparison(c: &mut Criterion) {
    let mut g = c.benchmark_group("grapheme_boundary_at_start");
    for fx in [common::small(), common::medium(), common::large()] {
        let rope = crop::Rope::from(fx.content.as_str());
        let text = Text::from(fx.content.as_str());
        let offset = 10;
        g.bench_with_input(BenchmarkId::new("dragon Text", fx.name), &offset, |b, &o| {
            b.iter(|| text.is_grapheme_boundary(black_box(o)))
        });
        if fx.name != "large" {
            g.bench_with_input(BenchmarkId::new("crop Rope", fx.name), &offset, |b, &o| {
                b.iter(|| rope.is_grapheme_boundary(black_box(o)))
            });
        }
    }
    g.finish();
}

fn traversal(c: &mut Criterion) {
    let mut g = c.benchmark_group("traverse");
    for fx in [
        common::empty(),
        common::small(),
        common::medium(),
        common::large(),
        common::unicode(),
    ] {
        let text = Text::from(fx.content.as_str());
        g.throughput(Throughput::Bytes(fx.content.len() as u64));
        g.bench_function(BenchmarkId::new("chunks", fx.name), |b| {
            b.iter(|| text.chunks().map(str::len).sum::<usize>())
        });
        g.bench_function(BenchmarkId::new("chunks reversed", fx.name), |b| {
            b.iter(|| text.chunks().rev().map(str::len).sum::<usize>())
        });
    }
    g.finish();
    // Text::byte_chunks: a whole text (the lone-CR and LSP line scans),
    // and a tree-sitter node's text, 16 bytes at random offsets (each
    // highlight predicate reads one).
    let mut g = c.benchmark_group("byte_chunks");
    for fx in [common::large(), common::unicode()] {
        let text = Text::from(fx.content.as_str());
        g.throughput(Throughput::Bytes(fx.content.len() as u64));
        g.bench_function(BenchmarkId::new("whole", fx.name), |b| {
            b.iter(|| {
                text.byte_chunks(0..text.byte_len())
                    .map(<[u8]>::len)
                    .sum::<usize>()
            })
        });
        g.throughput(Throughput::Elements(1));
        let starts = random_offsets(&text, 256, 3);
        g.bench_function(BenchmarkId::new("node 16B", fx.name), |b| {
            let mut i = 0;
            b.iter(|| {
                i = (i + 1) % starts.len();
                let at = starts[i];
                text.byte_chunks(at..at + 16)
                    .map(<[u8]>::len)
                    .sum::<usize>()
            })
        });
    }
    g.finish();
}

fn build(c: &mut Criterion) {
    let mut g = c.benchmark_group("build");
    g.sample_size(10);
    for fx in [
        common::small(),
        common::medium(),
        common::large(),
        common::one_line(),
    ] {
        g.throughput(Throughput::Bytes(fx.content.len() as u64));
        g.bench_function(BenchmarkId::new("from &str", fx.name), |b| {
            b.iter(|| Text::from(black_box(fx.content.as_str())))
        });
        // Streaming in 64 KB pieces, as a file loader would.
        g.bench_function(BenchmarkId::new("builder 64KB pieces", fx.name), |b| {
            b.iter(|| {
                let mut builder = dragon_core::TextBuilder::new();
                let mut rest = fx.content.as_str();
                while !rest.is_empty() {
                    let mut cut = rest.len().min(64 * 1024);
                    while !rest.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    builder.append(&rest[..cut]);
                    rest = &rest[cut..];
                }
                builder.build()
            })
        });
    }
    g.finish();
}

fn completion_prefix(c: &mut Criterion) {
    let mut g = c.benchmark_group("completion_prefix");
    for padding in [64, 16_384, 1_000_000] {
        let text = Text::from(format!("{} obj.member_name", "x".repeat(padding)).as_str());
        g.bench_function(BenchmarkId::from_parameter(padding), |b| {
            b.iter(|| dragon_core::lsp::word_start(black_box(&text), black_box(text.byte_len())))
        });
    }
    g.finish();
}

fn indent_first_line(c: &mut Criterion) {
    let mut g = c.benchmark_group("indent_first_line");
    for lines in [10, 1_000, 100_000] {
        let text = Text::from("    x\n".repeat(lines).as_str());
        g.bench_function(BenchmarkId::from_parameter(lines), |b| {
            b.iter_batched_ref(
                || {
                    let mut ed = dragon_core::Editor::new(80, 24);
                    let doc = ed.open(text.clone(), None);
                    ed.open_view(doc).unwrap();
                    ed
                },
                |ed| ed.run_named("indent", &dragon_core::Context::default()),
                BatchSize::PerIteration,
            )
        });
    }
    g.finish();
}

/// Enter in a big indented file: the indent style is detected on each
/// press (DECISIONS 165), from at most 1000 lines.
fn enter_auto_indent(c: &mut Criterion) {
    use dragon_core::{Context, Editor, ModeId, Selection};
    let mut g = c.benchmark_group("enter_auto_indent");
    for lines in [10, 100_000] {
        let text = Text::from("fn f() {\n    let x = 1;\n}\n".repeat(lines).as_str());
        g.bench_function(BenchmarkId::from_parameter(lines), |b| {
            b.iter_batched_ref(
                || {
                    let mut ed = Editor::new(80, 24);
                    let doc = ed.open(text.clone(), None);
                    let v = ed.open_view(doc).unwrap();
                    ed.set_selection(v, Selection::point(8)).unwrap();
                    ed.set_mode(v, ModeId::INSERT);
                    ed
                },
                |ed| ed.run_named("insert-newline", &Context::default()),
                BatchSize::PerIteration,
            )
        });
    }
    g.finish();
}

fn align_two_rows(c: &mut Criterion) {
    use dragon_core::{Context, Editor, Range, Selection};
    let mut g = c.benchmark_group("align_two_rows");
    for tail in [64, 100_000] {
        let suffix = "x".repeat(tail);
        let text = Text::from(format!("a={suffix}\nbbbb={suffix}").as_str());
        let sel = Selection::new([Range::point(1), Range::point(tail + 7)], 0).unwrap();
        g.bench_function(BenchmarkId::from_parameter(tail), |b| {
            b.iter_batched_ref(
                || {
                    let mut ed = Editor::new(80, 24);
                    let doc = ed.open(text.clone(), None);
                    let view = ed.open_view(doc).unwrap();
                    ed.set_selection(view, sel.clone()).unwrap();
                    ed
                },
                |ed| ed.run_named("align-selections", &Context::default()),
                BatchSize::PerIteration,
            )
        });
    }
    g.finish();
}

/// One LSP position near the end of a CRLF text, as the language-server
/// thread converts every diagnostic, completion range and edit: the
/// one-line conversion, and the scan from the start that a document
/// flagged as having a lone CR takes.
fn lsp_position(c: &mut Criterion) {
    let mut g = c.benchmark_group("lsp_position");
    for lines in [1_000, 30_000] {
        let text = Text::from("let value = 1;\r\n".repeat(lines).as_str());
        let line = u32::try_from(lines - 1).unwrap();
        for lone_cr in [false, true] {
            let id = format!("{lines}/{}", if lone_cr { "scan" } else { "line" });
            g.bench_function(BenchmarkId::from_parameter(id), |b| {
                b.iter(|| {
                    dragon_core::lsp::offset_of_position(black_box(&text), line, 4, true, lone_cr)
                })
            });
        }
    }
    // Whether a definition's target text has a lone CR: scanned on the
    // main thread for each jump into a changed or newly opened document.
    for mib in [1, 16] {
        let text = Text::from("let value = 1;\r\n".repeat(mib << 16).as_str());
        g.bench_function(BenchmarkId::new("has_lone_cr_mib", mib), |b| {
            b.iter(|| dragon_core::lsp::has_lone_cr(black_box(&text)))
        });
    }
    g.finish();
}

fn config() -> Criterion {
    Criterion::default()
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2))
        .noise_threshold(0.03)
}

criterion_group! {
    name = benches;
    config = config();
    targets = edits, queries, grapheme_crop_comparison, traversal, build, completion_prefix, indent_first_line, enter_auto_indent, align_two_rows, lsp_position
}
criterion_main!(benches);
