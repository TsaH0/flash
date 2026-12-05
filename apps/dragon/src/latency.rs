//! Latency summaries over per-event samples (nanoseconds), and event times.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// An input event's time for the editor and the trace: nanoseconds from
/// `session` to when the input thread *read* it (not when the main loop
/// got to it), so a stall on the main thread cannot change undo grouping
/// or key-sequence timeouts. An event read before the session started is
/// at 0.
pub fn event_time(session: Instant, read_at: Instant) -> u64 {
    u64::try_from(read_at.saturating_duration_since(session).as_nanos()).unwrap_or(u64::MAX)
}

/// `s` as a JSON string literal: quotes, backslashes and control
/// characters escaped.
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Percentiles of a set of samples. Percentile `p` is the sorted sample at
/// index `floor(len · p)`, clamped, matching `dragon-core`'s latency harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub events: usize,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
    /// The 99.9th percentile (stages only print it: 12b's collector
    /// measurement, DECISIONS 129).
    pub p999: u64,
    pub max: u64,
}

/// Summarises `samples`, or `None` if there are none.
pub fn summarize(samples: &[u64]) -> Option<Summary> {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let max = *sorted.last()?;
    let pct = |p: f64| sorted[((sorted.len() as f64 * p) as usize).min(sorted.len() - 1)];
    Some(Summary {
        events: sorted.len(),
        p50: pct(0.50),
        p95: pct(0.95),
        p99: pct(0.99),
        p999: pct(0.999),
        max,
    })
}

impl Summary {
    /// One JSON object: `fields` (already-encoded `"key":value` pairs, or
    /// empty) followed by the counts and percentiles.
    pub fn to_json(&self, fields: &str) -> String {
        let sep = if fields.is_empty() { "" } else { "," };
        format!(
            r#"{{{fields}{sep}"events":{},"p50_ns":{},"p95_ns":{},"p99_ns":{},"max_ns":{}}}"#,
            self.events, self.p50, self.p95, self.p99, self.max
        )
    }
}

/// One input event's timings along the input path (PLAN Stage 6
/// instrumentation), in nanoseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timing {
    /// Event read (input thread) → frame flushed.
    pub total: u64,
    /// Event read → dequeued by the main loop.
    pub queue: u64,
    /// Dequeued → command done (key resolution, command, commit).
    pub command: u64,
    /// The commit inside the command (0 if none).
    pub commit: u64,
}

/// One frame written: its costs. Events handled in one batch share a
/// frame, and a worker's result may cause a frame with no event, so
/// frames are counted on their own (Stage 7c follow-up review).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Frame {
    /// Building the frame.
    pub layout: u64,
    /// Writing and flushing the frame.
    pub flush: u64,
    /// Bytes written: what the terminal still has to parse and repaint
    /// after `flush` returns (PLAN section 4).
    pub bytes: u64,
    /// Cells written.
    pub cells: u64,
    /// Time in `handle_requests` during the frame: taking the editor's
    /// requests (`take_requests` queues syntax jobs and LSP syncs) and
    /// dispatching them, summed over its calls (once per drained message).
    /// `None` where not measured (a replay): left out of the log.
    pub requests: Option<u64>,
    /// Of `requests`, the time in `Editor::take_requests` (finding the
    /// requests: syntax jobs and LSP syncs); the rest is dispatch.
    pub take: Option<u64>,
    /// Input events handled in the frame (a burst's batch size).
    pub keys: u64,
}

/// Events (and, separately, frames) a recording [`Stages`] keeps: 8 MiB
/// of [`Timing`] plus 8 MiB of [`Frame`] (32 bytes each). A longer
/// session summarises the most recent ones.
pub const MAX_SAMPLES: usize = 1 << 18;

/// Timings of many events and frames, summarised per stage. Keeps at
/// most its capacity of each (the most recent) and always the last event
/// timing, so a session that reports nothing keeps no history (Stage 7c
/// review R6).
#[derive(Debug, Default)]
pub struct Stages {
    events: VecDeque<Timing>,
    frames: VecDeque<Frame>,
    capacity: usize,
    last: Option<Timing>,
}

fn push_capped<T>(q: &mut VecDeque<T>, capacity: usize, t: T) {
    if capacity == 0 {
        return;
    }
    if q.len() == capacity {
        q.pop_front();
    }
    q.push_back(t);
}

impl Stages {
    /// Keeps up to `capacity` events and as many frames for
    /// [`to_json`](Self::to_json); 0 keeps only the last event timing.
    pub fn new(capacity: usize) -> Stages {
        Stages {
            events: VecDeque::new(),
            frames: VecDeque::new(),
            capacity,
            last: None,
        }
    }

    pub fn push(&mut self, t: Timing) {
        self.last = Some(t);
        push_capped(&mut self.events, self.capacity, t);
    }

    /// Whether anything is kept (a latency log was asked for): the main
    /// loop reads its extra clocks only then.
    pub fn recording(&self) -> bool {
        self.capacity > 0
    }

    pub fn push_frame(&mut self, f: Frame) {
        push_capped(&mut self.frames, self.capacity, f);
    }

    /// The event timings kept.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// The frames kept.
    pub fn frames(&self) -> usize {
        self.frames.len()
    }

    /// The last event timing pushed (kept even without samples).
    pub fn last(&self) -> Option<&Timing> {
        self.last.as_ref()
    }

    /// One JSON object: `fields`, then the total's counts and percentiles
    /// at the top level (as before Stage 6), then `"stages"` with each
    /// stage's percentiles. `queue`, `command`, `commit` and the total are
    /// per event; `layout`, `flush`, `frame_bytes` and `frame_cells` per
    /// frame written (zeros if none was). `None` without events.
    pub fn to_json(&self, fields: &str) -> Option<String> {
        let per_event = |f: fn(&Timing) -> u64| -> Vec<u64> { self.events.iter().map(f).collect() };
        let per_frame = |f: fn(&Frame) -> u64| -> Summary {
            let v: Vec<u64> = self.frames.iter().map(f).collect();
            summarize(&v).unwrap_or(Summary {
                events: 0,
                p50: 0,
                p95: 0,
                p99: 0,
                p999: 0,
                max: 0,
            })
        };
        let total = summarize(&per_event(|t| t.total))?;
        let mut json = total.to_json(fields);
        json.pop();
        json.push_str(",\"stages\":{");
        let mut stages: Vec<(&str, Summary)> = Vec::with_capacity(5);
        for (name, f) in [
            ("queue", (|t| t.queue) as fn(&Timing) -> u64),
            ("command", |t| t.command),
            ("commit", |t| t.commit),
        ] {
            stages.push((name, summarize(&per_event(f))?));
        }
        stages.push(("layout", per_frame(|f| f.layout)));
        stages.push(("flush", per_frame(|f| f.flush)));
        // Measured stages only: a frame without them (a replay's) adds none.
        let measured = |f: fn(&Frame) -> Option<u64>| -> Option<Summary> {
            let v: Vec<u64> = self.frames.iter().filter_map(f).collect();
            summarize(&v)
        };
        for (name, f) in [
            ("requests", (|f| f.requests) as fn(&Frame) -> Option<u64>),
            ("take_requests", |f| f.take),
        ] {
            if let Some(s) = measured(f) {
                stages.push((name, s));
            }
        }
        // Not times: summarised in their own objects after "stages".
        let bytes = per_frame(|f| f.bytes);
        let cells = per_frame(|f| f.cells);
        let keys = per_frame(|f| f.keys);
        for (i, (name, s)) in stages.into_iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!(
                r#""{name}":{{"p50_ns":{},"p95_ns":{},"p99_ns":{},"p999_ns":{},"max_ns":{}}}"#,
                s.p50, s.p95, s.p99, s.p999, s.max
            ));
        }
        json.push_str(&format!(
            r#"}},"frame_bytes":{{"p50":{},"p95":{},"p99":{},"max":{}}},"frame_cells":{{"p50":{},"p95":{},"p99":{},"max":{}}},"frame_keys":{{"p50":{},"p95":{},"p99":{},"max":{}}}}}"#,
            bytes.p50, bytes.p95, bytes.p99, bytes.max, cells.p50, cells.p95, cells.p99, cells.max,
            keys.p50, keys.p95, keys.p99, keys.max
        ));
        Some(json)
    }
}

/// What the shell runner's output did to the frames (Stage 11c-1), so a
/// latency run shows whether its keys were typed while output was being
/// taken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RunCounts {
    /// Frames that took from the runner.
    pub takes: u64,
    /// The compile output they took, in bytes.
    pub bytes: u64,
    /// Takes that left output behind (`has_more` after them): output
    /// arriving faster than one take per frame.
    pub backlogged_takes: u64,
    /// Input events handled in frames where output was waiting (a take
    /// due at the frame's start or after it, or taken in it).
    pub events_while_waiting: u64,
    /// Input events handled in frames that began with a backlog left by
    /// the last take.
    pub events_while_backlogged: u64,
    /// The most runner wakes ([`WakeCount`]) ever queued at once: the
    /// one-wake bound holds while it is at most 1.
    pub most_wakes_queued: u64,
    /// Takes of compile output, and how long the oldest output each took
    /// had waited since it arrived (in total, and the most): from a run's
    /// write to its frame, less the frame's own time.
    pub output_waits: u64,
    pub output_wait_total_ns: u64,
    pub output_wait_max_ns: u64,
}

impl RunCounts {
    /// One JSON object: `fields`, then the counts.
    pub fn to_json(&self, fields: &str) -> String {
        format!(
            r#"{{{fields},"takes":{},"bytes":{},"backlogged_takes":{},"events_while_waiting":{},"events_while_backlogged":{},"most_wakes_queued":{},"output_wait_mean_ns":{},"output_wait_max_ns":{}}}"#,
            self.takes,
            self.bytes,
            self.backlogged_takes,
            self.events_while_waiting,
            self.events_while_backlogged,
            self.most_wakes_queued,
            self.output_wait_total_ns
                .checked_div(self.output_waits)
                .unwrap_or(0),
            self.output_wait_max_ns
        )
    }
}

/// What the picker worker's results did to the frames (Stage 11c-2), for
/// the latency log's `"source":"picker"` line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PickCounts {
    /// Frames that took from the picker worker.
    pub takes: u64,
    /// Walk or search items they took.
    pub items: u64,
    /// Takes that left items behind (more than a frame's share waiting).
    pub backlogged_takes: u64,
    /// The most picker wakes ([`WakeCount`]) ever queued at once: the
    /// one-wake bound holds while it is at most 1.
    pub most_wakes_queued: u64,
}

impl PickCounts {
    /// One JSON object: `fields`, then the counts.
    pub fn to_json(&self, fields: &str) -> String {
        format!(
            r#"{{{fields},"takes":{},"items":{},"backlogged_takes":{},"most_wakes_queued":{}}}"#,
            self.takes, self.items, self.backlogged_takes, self.most_wakes_queued
        )
    }
}

/// Wake messages (the runner's, Stage 11c-1; the picker worker's, Stage
/// 11c-2), counted where the real main loop sends and receives them: the
/// worker's wake calls
/// [`WakeCount::sent`] just before sending, and the main loop calls
/// [`WakeCount::received`] as it dequeues one. A wake is queued from its
/// send to its receipt.
#[derive(Debug, Default)]
pub struct WakeCount {
    sent: AtomicU64,
    received: AtomicU64,
    most: AtomicU64,
}

impl WakeCount {
    /// A wake is about to be sent: the number queued with it counts
    /// toward [`WakeCount::most`]. A receipt not yet seen here can only
    /// make the count higher, never lower.
    pub fn sent(&self) {
        let sent = self.sent.fetch_add(1, Ordering::SeqCst) + 1;
        let received = self.received.load(Ordering::SeqCst);
        self.most
            .fetch_max(sent.saturating_sub(received), Ordering::SeqCst);
    }

    /// The main loop dequeued a wake.
    pub fn received(&self) {
        self.received.fetch_add(1, Ordering::SeqCst);
    }

    /// The most wakes queued at once so far.
    pub fn most(&self) -> u64 {
        self.most.load(Ordering::SeqCst)
    }
}

/// Language-server answer times (Stage 10), kept apart from key latency:
/// from a call being queued to its reply reaching the main loop, by what
/// the editor made of the reply (used, empty, stale, failed, timed out),
/// plus calls replaced before an answer (cancelled on the server), calls
/// still unanswered, and how many diagnostics batches were taken.
/// Bounded: at most `capacity` times per kind; unanswered calls are
/// forgotten past 1,024.
#[derive(Debug, Default)]
pub struct LspTimes {
    sent: rustc_hash::FxHashMap<u64, Instant>,
    /// The editor waits for one call at a time: the newest.
    outstanding: Option<u64>,
    calls: u64,
    used: Vec<u64>,
    empty: Vec<u64>,
    stale: u64,
    failed: u64,
    timed_out: u64,
    replaced: u64,
    capacity: usize,
    batches: u64,
}

impl LspTimes {
    pub fn new(capacity: usize) -> LspTimes {
        LspTimes {
            capacity,
            ..LspTimes::default()
        }
    }

    /// Call `id` was queued at `at` (replacing the outstanding one).
    pub fn sent(&mut self, id: u64, at: Instant) {
        if let Some(previous) = self.outstanding.replace(id)
            && self.sent.remove(&previous).is_some()
        {
            self.replaced += 1;
        }
        if self.sent.len() >= 1024 {
            self.sent.clear();
        }
        self.calls += 1;
        self.sent.insert(id, at);
    }

    /// The reply to call `id` arrived at `at`, and the editor made
    /// `outcome` of it (an unknown id is ignored).
    pub fn answered(&mut self, id: u64, at: Instant, outcome: dragon_core::lsp::ReplyOutcome) {
        use dragon_core::lsp::ReplyOutcome;
        let Some(sent) = self.sent.remove(&id) else {
            return;
        };
        let ns = u64::try_from(at.saturating_duration_since(sent).as_nanos()).unwrap_or(u64::MAX);
        let times = match outcome {
            ReplyOutcome::Used => &mut self.used,
            ReplyOutcome::Empty => &mut self.empty,
            ReplyOutcome::Stale => return self.stale += 1,
            ReplyOutcome::Failed => return self.failed += 1,
            ReplyOutcome::TimedOut => return self.timed_out += 1,
        };
        if times.len() < self.capacity {
            times.push(ns);
        }
    }

    /// `n` diagnostics batches were taken.
    pub fn diagnostics(&mut self, n: usize) {
        self.batches += n as u64;
    }

    /// One JSON object: `fields`, the counts, and the percentiles of the
    /// used and the empty answers (zeros if none).
    pub fn to_json(&self, fields: &str) -> String {
        let summary = |v: &[u64]| {
            summarize(v)
                .unwrap_or(Summary {
                    events: 0,
                    p50: 0,
                    p95: 0,
                    p99: 0,
                    p999: 0,
                    max: 0,
                })
                .to_json("")
        };
        let sep = if fields.is_empty() { "" } else { "," };
        format!(
            r#"{{{fields}{sep}"diagnostic_batches":{},"calls":{},"used":{},"empty":{},"stale":{},"failed":{},"timed_out":{},"replaced":{},"unanswered":{}}}"#,
            self.batches,
            self.calls,
            summary(&self.used),
            summary(&self.empty),
            self.stale,
            self.failed,
            self.timed_out,
            self.replaced,
            self.sent.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(json_string("init"), r#""init""#);
        assert_eq!(json_string("a\"b\\c\n"), r#""a\"b\\c\u000a""#);
    }

    /// Stage 11c-1: the runner's counts, after the given fields.
    #[test]
    fn pick_counts_json() {
        let c = PickCounts {
            takes: 9,
            items: 100_000,
            backlogged_takes: 4,
            most_wakes_queued: 1,
        };
        assert_eq!(
            c.to_json(r#""source":"picker""#),
            r#"{"source":"picker","takes":9,"items":100000,"backlogged_takes":4,"most_wakes_queued":1}"#
        );
    }

    #[test]
    fn run_counts_json() {
        let c = RunCounts {
            takes: 70,
            bytes: 16 << 20,
            backlogged_takes: 63,
            events_while_waiting: 130,
            events_while_backlogged: 120,
            most_wakes_queued: 1,
            output_waits: 4,
            output_wait_total_ns: 10_000,
            output_wait_max_ns: 7_000,
        };
        assert_eq!(
            c.to_json(r#""source":"run""#),
            r#"{"source":"run","takes":70,"bytes":16777216,"backlogged_takes":63,"events_while_waiting":130,"events_while_backlogged":120,"most_wakes_queued":1,"output_wait_mean_ns":2500,"output_wait_max_ns":7000}"#
        );
        assert!(
            RunCounts::default()
                .to_json("")
                .contains(r#""output_wait_mean_ns":0,"#)
        );
    }

    /// Stage 11c-1: the most wakes queued at once, sent minus received.
    #[test]
    fn wake_count_keeps_the_most_queued() {
        let w = WakeCount::default();
        assert_eq!(w.most(), 0);
        w.sent();
        w.received();
        w.sent();
        assert_eq!(w.most(), 1);
        w.sent();
        assert_eq!(w.most(), 2, "two sent, neither received");
        w.received();
        w.received();
        w.sent();
        assert_eq!(w.most(), 2, "the most so far stays");
    }

    #[test]
    fn lsp_times_are_by_outcome() {
        use dragon_core::lsp::ReplyOutcome::{Empty, Failed, Stale, TimedOut, Used};
        use std::time::Duration;
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut times = LspTimes::new(8);
        // 1 is replaced by 2 before an answer; 1's late answer is ignored.
        times.sent(1, t);
        times.sent(2, t);
        times.answered(1, ms(1), Used);
        times.answered(2, ms(5), Used);
        times.answered(2, ms(9), Used);
        times.sent(3, t);
        times.answered(3, ms(7), Empty);
        times.sent(4, t);
        times.answered(4, ms(1), Stale);
        times.sent(5, t);
        times.answered(5, ms(1), Failed);
        times.sent(6, t);
        times.answered(6, ms(1), TimedOut);
        times.sent(7, t);
        times.diagnostics(4);
        assert_eq!(
            times.to_json(r#""source":"lsp""#),
            concat!(
                r#"{"source":"lsp","diagnostic_batches":4,"calls":7,"#,
                r#""used":{"events":1,"p50_ns":5000000,"p95_ns":5000000,"p99_ns":5000000,"max_ns":5000000},"#,
                r#""empty":{"events":1,"p50_ns":7000000,"p95_ns":7000000,"p99_ns":7000000,"max_ns":7000000},"#,
                r#""stale":1,"failed":1,"timed_out":1,"replaced":1,"unanswered":1}"#
            )
        );
        assert!(
            LspTimes::new(8)
                .to_json("")
                .contains(r#""used":{"events":0"#)
        );
    }

    #[test]
    fn event_time_is_read_time_not_now() {
        use std::time::Duration;
        let session = Instant::now();
        let read = session + Duration::from_millis(5);
        // However late it is handled, the time is when it was read.
        assert_eq!(event_time(session, read), 5_000_000);
        assert_eq!(event_time(read, session), 0, "read before the session");
    }

    #[test]
    fn summarize_percentiles() {
        assert!(summarize(&[]).is_none());
        let thousand: Vec<u64> = (1..=1000).collect();
        let t = summarize(&thousand).unwrap();
        assert_eq!((t.p99, t.p999, t.max), (991, 1000, 1000));
        let samples: Vec<u64> = (1..=100).rev().collect();
        let s = summarize(&samples).unwrap();
        assert_eq!(
            (s.events, s.p50, s.p95, s.p99, s.max),
            (100, 51, 96, 100, 100)
        );
        assert_eq!(
            s.to_json(r#""source":"x""#),
            r#"{"source":"x","events":100,"p50_ns":51,"p95_ns":96,"p99_ns":100,"max_ns":100}"#
        );
    }

    #[test]
    fn stages_json() {
        let mut st = Stages::new(MAX_SAMPLES);
        assert!(st.to_json("").is_none());
        for i in 1..=4 {
            st.push(Timing {
                total: 100 * i,
                queue: i,
                command: 10 * i,
                commit: 0,
            });
            st.push_frame(Frame {
                layout: 20,
                flush: 30,
                bytes: 1000 * i,
                cells: 10 * i,
                requests: Some(40),
                take: Some(10),
                keys: i,
            });
        }
        let json = st.to_json(r#""source":"t""#).unwrap();
        assert!(
            json.starts_with(r#"{"source":"t","events":4,"p50_ns":300,"#),
            "{json}"
        );
        assert!(json.contains(r#""stages":{"queue":{"p50_ns":3,"#), "{json}");
        assert!(
            json.contains(r#""flush":{"p50_ns":30,"p95_ns":30,"p99_ns":30,"p999_ns":30,"max_ns":30},"requests":{"p50_ns":40,"p95_ns":40,"p99_ns":40,"p999_ns":40,"max_ns":40},"take_requests":{"p50_ns":10,"p95_ns":10,"p99_ns":10,"p999_ns":10,"max_ns":10}}"#),
            "{json}"
        );
        assert!(
            json.ends_with(r#","frame_bytes":{"p50":3000,"p95":4000,"p99":4000,"max":4000},"frame_cells":{"p50":30,"p95":40,"p99":40,"max":40},"frame_keys":{"p50":3,"p95":4,"p99":4,"max":4}}"#),
            "{json}"
        );
        assert_eq!(st.len(), 4);
        assert_eq!(st.last().unwrap().total, 400);
    }

    /// Review: a replay times no request handling, so its frames carry
    /// none and its log leaves those stages out instead of saying zero;
    /// with no log asked for, nothing records (no extra clocks).
    #[test]
    fn unmeasured_request_stages_are_left_out() {
        let mut st = Stages::new(8);
        assert!(st.recording() && !Stages::new(0).recording());
        st.push(sample(1));
        st.push_frame(Frame {
            keys: 1,
            ..Frame::default()
        });
        let json = st.to_json("").unwrap();
        assert!(!json.contains("requests"), "{json}");
        assert!(json.contains(r#""frame_keys":{"p50":1,"#), "{json}");
        st.push_frame(Frame {
            requests: Some(7),
            take: Some(3),
            ..Frame::default()
        });
        let json = st.to_json("").unwrap();
        assert!(json.contains(r#""requests":{"p50_ns":7,"#), "{json}");
        assert!(json.contains(r#""take_requests":{"p50_ns":3,"#), "{json}");
    }

    fn sample(total: u64) -> Timing {
        Timing {
            total,
            ..Timing::default()
        }
    }

    /// Stage 7c review R6: with nothing to report, no history is kept;
    /// the last timing (the status readout) still is.
    #[test]
    fn disabled_stages_keep_only_the_last_timing() {
        let mut st = Stages::new(0);
        for i in 1..=10_000 {
            st.push(sample(i));
            st.push_frame(Frame::default());
        }
        assert_eq!(st.len(), 0);
        assert_eq!(st.frames(), 0);
        assert_eq!(st.last().map(|t| t.total), Some(10_000));
        assert!(st.to_json("").is_none());
    }

    /// Recording keeps at most its cap: the most recent samples.
    #[test]
    fn recording_keeps_at_most_its_cap() {
        let mut st = Stages::new(100);
        for i in 1..=1_000 {
            st.push(sample(i));
            st.push_frame(Frame::default());
        }
        assert_eq!(st.len(), 100);
        assert_eq!(st.frames(), 100);
        let json = st.to_json("").unwrap();
        assert!(json.starts_with(r#"{"events":100,"p50_ns":951,"#), "{json}");
        assert_eq!(st.last().unwrap().total, 1_000);
    }

    /// Frames are counted once each, whether a batch of events or a
    /// worker's result (no event) caused them.
    #[test]
    fn frames_are_counted_once_each() {
        let mut st = Stages::new(MAX_SAMPLES);
        // A batch of four events, one frame of 900 bytes.
        for _ in 0..4 {
            st.push(sample(1));
        }
        st.push_frame(Frame {
            bytes: 900,
            ..Frame::default()
        });
        // A search result: a frame of 100 bytes, no event.
        st.push_frame(Frame {
            bytes: 100,
            ..Frame::default()
        });
        assert_eq!((st.len(), st.frames()), (4, 2));
        let json = st.to_json("").unwrap();
        assert!(json.starts_with(r#"{"events":4,"#), "{json}");
        // Two frames, 100 and 900 bytes: the median is 900 (index 1).
        assert!(
            json.contains(r#""frame_bytes":{"p50":900,"p95":900,"p99":900,"max":900}"#),
            "{json}"
        );
    }
}
