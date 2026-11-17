//! Latency summaries over per-event samples (nanoseconds), and event times.

use std::collections::VecDeque;
use std::time::Instant;

/// An input event's time for the editor and the trace: nanoseconds from
/// `session` to when the input thread *read* it (not when the main loop
/// got to it), so a stall on the main thread cannot change undo grouping
/// or key-sequence timeouts. An event read before the session started is
/// at 0.
pub fn event_time(session: Instant, read_at: Instant) -> u64 {
    u64::try_from(read_at.saturating_duration_since(session).as_nanos()).unwrap_or(u64::MAX)
}

/// Percentiles of a set of samples. Percentile `p` is the sorted sample at
/// index `floor(len · p)`, clamped, matching `flash-core`'s latency harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub events: usize,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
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

/// Per-event timings along the input path (PLAN Stage 6
/// instrumentation), in nanoseconds. Events handled in one batch share
/// the batch's layout and flush.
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
    /// Building the frame.
    pub layout: u64,
    /// Writing and flushing the frame.
    pub flush: u64,
    /// Bytes the frame wrote (0 without a frame): what the terminal still
    /// has to parse and repaint after `flush` returns (PLAN section 4).
    pub bytes: u64,
    /// Cells the frame wrote (0 without a frame).
    pub cells: u64,
    /// This sample carries its frame's `layout`, `flush`, `bytes` and
    /// `cells`: one sample per frame (events handled in one batch share a
    /// frame), so frame statistics count each frame once.
    pub frame: bool,
}

/// Samples a recording [`Stages`] keeps (16 MiB of [`Timing`]): a longer
/// session summarises its most recent `MAX_SAMPLES` events.
pub const MAX_SAMPLES: usize = 1 << 18;

/// Timings of many events, summarised per stage. Keeps at most its
/// capacity (the most recent samples) and always the last timing, so a
/// session that reports nothing keeps no history (Stage 7c review R6).
#[derive(Debug, Default)]
pub struct Stages {
    samples: VecDeque<Timing>,
    capacity: usize,
    last: Option<Timing>,
}

impl Stages {
    /// Keeps up to `capacity` samples for [`to_json`](Self::to_json); 0
    /// keeps only the last timing.
    pub fn new(capacity: usize) -> Stages {
        Stages {
            samples: VecDeque::new(),
            capacity,
            last: None,
        }
    }

    pub fn push(&mut self, t: Timing) {
        self.last = Some(t);
        if self.capacity == 0 {
            return;
        }
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(t);
    }

    /// The samples kept.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The last timing pushed (kept even without samples).
    pub fn last(&self) -> Option<&Timing> {
        self.last.as_ref()
    }

    /// One JSON object: `fields`, then the total's counts and percentiles
    /// at the top level (as before Stage 6), then `"stages"` with each
    /// stage's percentiles. Event stages (`queue`, `command`, `commit`, the
    /// total) are per event; `layout`, `flush`, `frame_bytes` and
    /// `frame_cells` per frame (zeros if no frame was written). `None`
    /// without samples.
    pub fn to_json(&self, fields: &str) -> Option<String> {
        let pick = |f: fn(&Timing) -> u64| -> Vec<u64> { self.samples.iter().map(f).collect() };
        let frames: Vec<&Timing> = self.samples.iter().filter(|t| t.frame).collect();
        let per_frame = |f: fn(&Timing) -> u64| -> Summary {
            let v: Vec<u64> = frames.iter().map(|t| f(t)).collect();
            summarize(&v).unwrap_or(Summary {
                events: 0,
                p50: 0,
                p95: 0,
                p99: 0,
                max: 0,
            })
        };
        let total = summarize(&pick(|t| t.total))?;
        let mut json = total.to_json(fields);
        json.pop();
        json.push_str(",\"stages\":{");
        type Stage = (&'static str, fn(&Timing) -> u64, bool);
        let stages: [Stage; 5] = [
            ("queue", |t| t.queue, false),
            ("command", |t| t.command, false),
            ("commit", |t| t.commit, false),
            ("layout", |t| t.layout, true),
            ("flush", |t| t.flush, true),
        ];
        // Not times: summarised in their own objects after "stages".
        let bytes = per_frame(|t| t.bytes);
        let cells = per_frame(|t| t.cells);
        for (i, (name, f, frame)) in stages.into_iter().enumerate() {
            let s = if frame {
                per_frame(f)
            } else {
                summarize(&pick(f))?
            };
            if i > 0 {
                json.push(',');
            }
            json.push_str(&format!(
                r#""{name}":{{"p50_ns":{},"p95_ns":{},"p99_ns":{},"max_ns":{}}}"#,
                s.p50, s.p95, s.p99, s.max
            ));
        }
        json.push_str(&format!(
            r#"}},"frame_bytes":{{"p50":{},"p95":{},"p99":{},"max":{}}},"frame_cells":{{"p50":{},"p95":{},"p99":{},"max":{}}}}}"#,
            bytes.p50, bytes.p95, bytes.p99, bytes.max, cells.p50, cells.p95, cells.p99, cells.max
        ));
        Some(json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                frame: true,
                total: 100 * i,
                queue: i,
                command: 10 * i,
                commit: 0,
                layout: 20,
                flush: 30,
                bytes: 1000 * i,
                cells: 10 * i,
            });
        }
        let json = st.to_json(r#""source":"t""#).unwrap();
        assert!(
            json.starts_with(r#"{"source":"t","events":4,"p50_ns":300,"#),
            "{json}"
        );
        assert!(json.contains(r#""stages":{"queue":{"p50_ns":3,"#), "{json}");
        assert!(
            json.contains(r#""flush":{"p50_ns":30,"p95_ns":30,"p99_ns":30,"max_ns":30}}"#),
            "{json}"
        );
        assert!(
            json.ends_with(r#","frame_bytes":{"p50":3000,"p95":4000,"p99":4000,"max":4000},"frame_cells":{"p50":30,"p95":40,"p99":40,"max":40}}"#),
            "{json}"
        );
        assert_eq!(st.len(), 4);
        assert_eq!(st.last().unwrap().total, 400);
    }

    fn sample(total: u64) -> Timing {
        Timing {
            total,
            frame: true,
            bytes: total,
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
        }
        assert_eq!(st.len(), 0);
        assert_eq!(st.last().map(|t| t.total), Some(10_000));
        assert!(st.to_json("").is_none());
    }

    /// Recording keeps at most its cap: the most recent samples.
    #[test]
    fn recording_keeps_at_most_its_cap() {
        let mut st = Stages::new(100);
        for i in 1..=1_000 {
            st.push(sample(i));
        }
        assert_eq!(st.len(), 100);
        let json = st.to_json("").unwrap();
        assert!(json.starts_with(r#"{"events":100,"p50_ns":951,"#), "{json}");
        assert_eq!(st.last().unwrap().total, 1_000);
    }

    /// Events handled in one batch share one frame: frame statistics
    /// count it once, not once per event.
    #[test]
    fn a_batch_frame_is_counted_once() {
        let mut st = Stages::new(MAX_SAMPLES);
        st.push(Timing {
            frame: true,
            bytes: 900,
            cells: 9,
            ..Timing::default()
        });
        for i in 0..3 {
            st.push(Timing {
                frame: i == 2,
                bytes: 100,
                cells: 1,
                ..Timing::default()
            });
        }
        let json = st.to_json("").unwrap();
        assert!(json.starts_with(r#"{"events":4,"#), "{json}");
        // Two frames, 100 and 900 bytes: the median is 900 (index 1).
        assert!(
            json.contains(r#""frame_bytes":{"p50":900,"p95":900,"p99":900,"max":900}"#),
            "{json}"
        );
    }
}
