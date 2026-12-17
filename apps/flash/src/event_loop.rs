//! The event loop: one message, whatever else is queued, the editor's requests,
//! then one frame.

use std::io;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

use flash_app::io::Io;
use flash_app::latency::{
    Frame, LspTimes, PickCounts, RunCounts, Stages, Timing, WakeCount, event_time,
};
use flash_app::picker::PickerWorker;
use flash_app::plugins::Plugins;
use flash_app::requests;
use flash_app::requests::{Outcome, Settings};
use flash_app::runner::Runner;
use flash_app::schedule::{RunSchedule, deadline_due};
use flash_app::searcher::Searcher;
use flash_app::source::{Source, Waited};
use flash_app::wasm_plugins::WasmPlugins;
use flash_core::trace::TraceEntry;
use flash_core::{Editor, Effects, RUN_TAKE_MAX, Request, Timestamp};
use flash_lsp::{Lsp, LspEvent};
use flash_syntax::SyntaxWorker;
use flash_term::{Renderer, convert, terminal as term};
use signal_hook::consts::signal::{SIGCONT, SIGTSTP, SIGWINCH};

use super::session::{Exit, Msg, Recording, nanos, record, resync_size, suspend};
use super::strategy_from_env;

/// How long one batch may keep draining queued events before rendering.
const DRAIN_BUDGET: Duration = Duration::from_millis(8);

/// The loop: one message, then everything queued (within the budget),
/// then requests, then one frame. Every exit path records the events
/// already handled, so a trace ends with the key that quit.
pub(super) fn event_loop(
    editor: &mut Editor,
    source: &mut dyn Source<Msg>,
    workers: Workers<'_>,
    stages: &mut Stages,
    recording: &mut Recording,
    settings: &Settings,
) -> io::Result<Exit> {
    let mut entries: Vec<TraceEntry> = Vec::new();
    let result = run_loop(
        editor,
        source,
        workers,
        stages,
        &mut entries,
        recording,
        settings,
    );
    record(&mut entries, recording);
    result
}

/// The threads the main loop hands work to.
pub(super) struct Workers<'a> {
    pub(super) io: &'a mut Io,
    pub(super) searcher: &'a Searcher,
    pub(super) syntax: &'a SyntaxWorker,
    pub(super) lsp: &'a Lsp,
    pub(super) lsp_times: &'a mut LspTimes,
    pub(super) run_counts: &'a mut RunCounts,
    /// The runner's wakes sent and received.
    pub(super) wakes: &'a WakeCount,
    pub(super) runner: &'a mut Runner,
    pub(super) picker: &'a PickerWorker,
    pub(super) pick_counts: &'a mut PickCounts,
    pub(super) picker_wakes: &'a WakeCount,
    /// The plugin VM: serves plugin requests, and steps its collector after
    /// each frame.
    pub(super) plugins: &'a mut Plugins,
    /// Plugins' file operations.
    pub(super) files: &'a flash_app::files::Files,
    /// WASM plugins' interactive answers and timers (ABI v2).
    pub(super) wasm_plugins: &'a WasmPlugins,
}

/// What handling the editor's requests did.
#[derive(Default)]
struct Handled {
    redraw: bool,
    /// The process was suspended: the next frame redraws everything.
    suspended: bool,
    /// Time in `Editor::take_requests` (queueing syntax jobs, LSP syncs
    /// and picker jobs), for the latency log; the rest is dispatch.
    take_ns: u64,
}

/// Whether [`handle_requests`] builds syntax jobs (once a frame, before
/// drawing) or leaves them for that call (after each message a frame
/// drains: a 32-key typing burst built 32 jobs, about half of its 90–230 µs
/// of request handling).
#[derive(Clone, Copy)]
pub(super) enum Syntax {
    Build,
    Later,
}

/// Hands the editor's requests to the workers, or runs them here.
fn handle_requests(
    editor: &mut Editor,
    workers: &mut Workers<'_>,
    out: &mut impl Write,
    settings: &Settings,
    timed: bool,
    syntax: Syntax,
) -> io::Result<Handled> {
    let mut handled = Handled::default();
    // A plugin request served can queue more (a lazy plugin loaded, then
    // the command it stood for: a save): those in the same pass, so a key
    // typed next sees them (at most `ROUNDS`, as a replay).
    for _ in 0..flash_app::replay::ROUNDS {
        let taking = timed.then(Instant::now);
        let requests = match syntax {
            Syntax::Build => editor.take_requests(),
            Syntax::Later => editor.take_requests_except_syntax(),
        };
        handled.take_ns += taking.map_or(0, |t| nanos(t.elapsed()));
        if requests.is_empty() {
            break;
        }
        let mut served_plugin = false;
        for request in requests {
            let request = match request {
                Request::Search(job) => {
                    workers.searcher.submit(job);
                    continue;
                }
                Request::Syntax(job) => {
                    workers.syntax.submit(job);
                    continue;
                }
                Request::SyntaxClose(doc) => {
                    workers.syntax.close(doc);
                    continue;
                }
                Request::Compile(job) => {
                    workers.runner.compile(job);
                    continue;
                }
                Request::Filter(job) => {
                    workers.runner.filter(job);
                    continue;
                }
                Request::StopRun(id) => {
                    workers.runner.stop(id);
                    continue;
                }
                Request::PickerMatch(job) => {
                    workers.picker.submit_match(job);
                    continue;
                }
                Request::PickerWalk(job) => {
                    workers.picker.submit_walk(job);
                    continue;
                }
                Request::PickerPreview(job) => {
                    workers.picker.submit_preview(job);
                    continue;
                }
                Request::PickerSearch(job) => {
                    workers.picker.submit_search(job);
                    continue;
                }
                Request::TerminalInput { doc, bytes } => {
                    workers.plugins.terminal_write(doc, bytes);
                    continue;
                }
                Request::TerminalClose { doc } => {
                    workers.plugins.terminal_close(doc);
                    continue;
                }
                other => other,
            };
            // Language-server requests: queued, never waited for (syncs merge
            // per document; only a call can be refused).
            let call = match &request {
                Request::LspCall(c) => Some(c.id),
                _ => None,
            };
            let request = match workers.lsp.handle(request) {
                flash_lsp::Handled::Queued => {
                    if let Some(id) = call {
                        workers.lsp_times.sent(id, Instant::now());
                    }
                    continue;
                }
                flash_lsp::Handled::Busy { .. } => {
                    // A plugin's call is answered so its task resumes.
                    if let Some(id) = call {
                        editor.plugin_lsp_refused(id, "language server busy");
                    }
                    handled.redraw |= editor.notify("language server busy").needs_redraw();
                    continue;
                }
                flash_lsp::Handled::NotLsp(request) => request,
            };
            let request = match workers.io.submit(editor, request) {
                Ok(fx) => {
                    handled.redraw |= fx.needs_redraw();
                    continue;
                }
                Err(request) => request,
            };
            let request = match request {
                Request::Plugin { by, op } => {
                    served_plugin = true;
                    handled.redraw |= workers.plugins.serve(editor, by, op).needs_redraw();
                    continue;
                }
                Request::PluginIo { by, ticket, op } => {
                    let fx = workers
                        .plugins
                        .serve_io(editor, by, ticket, op, Some(workers.files));
                    handled.redraw |= fx.needs_redraw();
                    continue;
                }
                other => other,
            };
            let outcome = requests::execute(editor, request, out, settings)?;
            match outcome {
                Outcome::Done(fx) => handled.redraw |= fx.needs_redraw(),
                Outcome::Suspend => {
                    out.flush()?;
                    suspend()?;
                    handled.suspended = true;
                }
            }
        }
        if !served_plugin {
            break;
        }
    }
    // A `:set` or a config reload of a limit option applies before the
    // next plugin entry.
    workers.plugins.sync_limits(editor);
    workers.plugins.sync_working_dir(editor);
    Ok(handled)
}

fn run_loop(
    editor: &mut Editor,
    source: &mut dyn Source<Msg>,
    mut workers: Workers<'_>,
    stages: &mut Stages,
    entries: &mut Vec<TraceEntry>,
    recording: &mut Recording,
    settings: &Settings,
) -> io::Result<Exit> {
    let session = Instant::now();
    let mut out = BufWriter::with_capacity(1 << 16, io::stdout());
    let mut renderer = Renderer::new();
    renderer.set_strategy(strategy_from_env());
    // The first document's syntax job, before any key.
    // Clocks for the latency log's request stages only while it records.
    let timed = stages.recording();
    handle_requests(
        editor,
        &mut workers,
        &mut out,
        settings,
        timed,
        Syntax::Build,
    )?;
    renderer.render(editor, 0, &mut out)?;
    out.flush()?;
    #[cfg(debug_assertions)]
    if std::env::var_os("FLASH_DEBUG_PANIC").is_some() {
        panic!("FLASH_DEBUG_PANIC: testing terminal restore");
    }
    // A background thread that panics, as a worker might.
    #[cfg(debug_assertions)]
    if std::env::var_os("FLASH_DEBUG_WORKER_PANIC").is_some() {
        let worker = std::thread::Builder::new()
            .name("flash-debug".to_owned())
            .spawn(|| panic!("FLASH_DEBUG_WORKER_PANIC: testing a worker panic"))?;
        let _ = worker.join();
    }
    // Per batch: (read, dequeued, command done, commit ns) per event.
    let mut batch: Vec<(Instant, Instant, Instant, u64)> = Vec::new();
    // Whether a worker's panic has been reported.
    let mut panic_reported = false;
    // When to take from the runner: one take per frame, off the frames of
    // keys, but never more than RUN_DUE_MAX behind input.
    let mut schedule = RunSchedule::default();
    // The same for the picker worker's results and walk items: one take a
    // frame, at most PICKER_TAKE_ITEMS items each.
    let mut picks = RunSchedule::default();
    // The last take left output behind (counted for the latency log).
    let mut backlog = false;
    loop {
        // The editor's next deadline on the session's clock.
        let deadline = editor.deadline();
        let due_at = deadline.map(|t| session + Duration::from_nanos(t.as_nanos()));
        // Keys still come first: the wait returns a queued message before
        // it times out.
        let until = if schedule.is_due() || picks.is_due() || workers.plugins.has_work(editor) {
            Some(Instant::now())
        } else {
            due_at
        };
        let first = match source.wait(until)? {
            Waited::Msg(m) => Some(m),
            Waited::Closed => return Ok(Exit::Quit),
            Waited::Timeout => None,
        };
        let start = Instant::now();
        let mut redraw = false;
        let mut full_redraw = false;
        // Time in `handle_requests` this frame (requests taken from the
        // editor, then dispatched), for the latency log.
        let mut requests = 0;
        // Of which in `Editor::take_requests`.
        let mut take = 0;
        // The process was stopped and continued in this frame.
        let mut resumed = false;
        // Whether a take was due when the frame began, and whether the last
        // take left a backlog.
        let (due, backlogged) = (schedule.is_due(), backlog);
        // At the deadline's own time, as a replay of the trace (whose next
        // event fires it first) does; a wait cut short for the runner fires
        // nothing early, and a frame woken by a background message fires it
        // too (steady output held it back).
        let input_first = matches!(first, Some(Msg::Input(..)));
        if let Some(t) = deadline_due(input_first, deadline, due_at, Instant::now()) {
            redraw |= editor.tick_at(t).needs_redraw();
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
        }
        // A take due from the last frame: now if no input is waiting, or
        // if it has waited RUN_DUE_MAX behind input.
        if schedule.begin(Instant::now(), input_first) {
            let (fx, ended) = take_runs(editor, workers.runner, workers.run_counts);
            redraw |= fx.needs_redraw();
            full_redraw |= ended;
            backlog = took(&mut schedule, workers.runner, workers.run_counts);
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
        }
        if picks.begin(Instant::now(), input_first) {
            redraw |= take_picks(editor, workers.picker, workers.pick_counts, &mut picks);
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
        }
        let mut next = first;
        while let Some(msg) = next.take() {
            match msg {
                Msg::Input(raw, read_at) => {
                    let dequeued = Instant::now();
                    if let Some(event) = convert(&raw) {
                        // The time it was read, not now.
                        let t_ns = event_time(session, read_at);
                        let commits_before = editor.last_commit_ns();
                        let fx = editor.handle_at(&event, Timestamp::from_nanos(t_ns));
                        let commit = if fx.text && editor.last_commit_ns() != commits_before {
                            editor.last_commit_ns()
                        } else {
                            0
                        };
                        batch.push((read_at, dequeued, Instant::now(), commit));
                        redraw |= fx.needs_redraw();
                        // The terminal may have cut or reflowed what it
                        // showed, even if the size ends where it was (a
                        // shrink and a grow back in one batch): everything
                        // is written again.
                        full_redraw |= fx.resize;
                        entries.push(TraceEntry { t_ns, event });
                    }
                }
                Msg::InputError(e) => return Err(e),
                Msg::Signal(SIGTSTP) => {
                    out.flush()?;
                    suspend()?;
                    full_redraw = true;
                    resumed = true;
                }
                Msg::Signal(SIGCONT) => {
                    full_redraw = true;
                    resumed = true;
                }
                // Only a wake-up: the resize itself comes from crossterm.
                Msg::Signal(SIGWINCH) => {}
                Msg::Signal(sig) => return Ok(Exit::Signal(sig)),
                Msg::Io(done) => redraw |= workers.io.complete(editor, done).needs_redraw(),
                // Resumed with the frame's other plugin work.
                Msg::Files(done) => workers.plugins.deliver_for(
                    editor,
                    done.owner,
                    done.ticket,
                    flash_core::IoAnswer::Fs(done.result),
                ),
                Msg::Procs(done) => {
                    workers
                        .plugins
                        .deliver_for(editor, done.owner, done.ticket, done.answer)
                }
                Msg::Job(owner, id, event) => workers.plugins.job_event(owner, id, event),
                Msg::Watch(owner, id, events) => workers.plugins.watch_event(owner, id, events),
                // Drawn at the frame's refresh.
                Msg::Term(flash_app::terminals::TermMsg::Wakeup(_)) => {}
                Msg::Term(flash_app::terminals::TermMsg::Exit(doc, code)) => {
                    redraw |= workers
                        .plugins
                        .terminal_exit(editor, doc, code)
                        .needs_redraw();
                }
                Msg::Search(done) => redraw |= editor.search_done(done).needs_redraw(),
                Msg::Syntax(done) => redraw |= editor.syntax_done(done).needs_redraw(),
                Msg::Lsp(event) => {
                    let fx = lsp_event(editor, workers.lsp, workers.lsp_times, event);
                    redraw |= fx.needs_redraw();
                }
                // As a runner wake: taken now unless this frame handled
                // keys or already took, else at the next frame's start.
                Msg::Picker => {
                    workers.picker_wakes.received();
                    if picks.woken(Instant::now(), !batch.is_empty()) {
                        let counts = &mut *workers.pick_counts;
                        redraw |= take_picks(editor, workers.picker, counts, &mut picks);
                    }
                }
                // A frame that handled keys or already took leaves the take
                // to a later frame (`schedule`), so a flood's output never
                // delays a key's frame and a frame takes at most once. The
                // wake is received: the runner queues no other wake until a
                // take clears its flag.
                Msg::Run => {
                    workers.wakes.received();
                    workers.runner.received();
                    if schedule.woken(Instant::now(), !batch.is_empty()) {
                        let (fx, ended) = take_runs(editor, workers.runner, workers.run_counts);
                        redraw |= fx.needs_redraw();
                        full_redraw |= ended;
                        backlog = took(&mut schedule, workers.runner, workers.run_counts);
                    }
                }
            }
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Later,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
            resumed |= handled.suspended;
            if editor.should_quit() {
                out.flush()?;
                return Ok(Exit::Quit);
            }
            if start.elapsed() < DRAIN_BUDGET {
                next = source.try_next()?;
            }
        }
        // Once a frame, before drawing: plugin tasks resumed and timers
        // run, within their frame budget; what they ask for is served
        // below. WASM plugins first: they take only their own answers and
        // timers; Luau then takes the rest.
        redraw |= workers.wasm_plugins.pump(editor).needs_redraw();
        redraw |= workers.plugins.resume_due(editor).needs_redraw();
        // Terminals that drew since the last frame.
        redraw |= workers.plugins.refresh_terminals(editor).needs_redraw();
        // The syntax jobs for what the drained messages changed (and
        // anything they queued since).
        let requests_at = timed.then(Instant::now);
        let handled = handle_requests(
            editor,
            &mut workers,
            &mut out,
            settings,
            timed,
            Syntax::Build,
        )?;
        requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
        take += handled.take_ns;
        redraw |= handled.redraw;
        full_redraw |= handled.suspended;
        resumed |= handled.suspended;
        if editor.should_quit() {
            out.flush()?;
            return Ok(Exit::Quit);
        }
        if !panic_reported && term::worker_panicked() {
            panic_reported = true;
            redraw |= editor
                .notify("a background thread stopped; its message is printed on exit")
                .needs_redraw();
        }
        if resumed {
            redraw |= resync_size(editor, session, entries).needs_redraw();
            let requests_at = timed.then(Instant::now);
            let handled = handle_requests(
                editor,
                &mut workers,
                &mut out,
                settings,
                timed,
                Syntax::Build,
            )?;
            requests += requests_at.map_or(0, |t| nanos(t.elapsed()));
            take += handled.take_ns;
            redraw |= handled.redraw;
            full_redraw |= handled.suspended;
        }
        if full_redraw {
            // After a suspend the screen is the shell's, and a run that
            // ended may have written on it: the next frame clears it and
            // writes everything.
            renderer.invalidate();
        }
        let (mut layout, mut flush, mut bytes, mut cells) = (0, 0, 0, 0);
        if redraw || full_redraw {
            let last = stages.last().map_or(0, |t| t.total);
            let t0 = Instant::now();
            let frame = renderer.frame(editor, last);
            let t1 = Instant::now();
            bytes = frame.len() as u64;
            out.write_all(frame)?;
            cells = renderer.stats().cells as u64;
            out.flush()?;
            layout = nanos(t1 - t0);
            flush = nanos(t1.elapsed());
        } else {
            out.flush()?;
        }
        let done = Instant::now();
        if redraw || full_redraw {
            // After the frame is out: no key waits on this step.
            workers.plugins.gc_step();
            // Each terminal's program sized to the pane laid out.
            workers.plugins.sync_terminal_sizes(editor);
        }
        if redraw || full_redraw {
            // Every frame written, once, with or without input events.
            stages.push_frame(Frame {
                layout,
                flush,
                bytes,
                cells,
                requests: Some(requests),
                take: Some(take),
                keys: batch.len() as u64,
            });
        }
        // Output waited at the frame's start, was taken in it, or is
        // still due after it (a wake deferred by this frame's keys).
        if due || schedule.took_this_frame() || schedule.is_due() {
            workers.run_counts.events_while_waiting += batch.len() as u64;
        }
        if backlogged {
            workers.run_counts.events_while_backlogged += batch.len() as u64;
        }
        for (read, dequeued, handled, commit) in batch.drain(..) {
            stages.push(Timing {
                total: nanos(done - read),
                queue: nanos(dequeued - read),
                command: nanos(handled - dequeued),
                commit,
            });
        }
        record(entries, recording);
    }
}

/// Takes what the runner has for the editor: at most [`RUN_TAKE_MAX`] bytes
/// of compile output, then every finished filter. Called at most once a
/// frame, when [`RunSchedule`] says: for a [`Msg::Run`] (in its frame, or a
/// later one when its frame handled keys or already took) or while
/// [`Runner::has_more`] holds after such a take. The runner's one-wake
/// bound depends on it (a take clears the wake flag only once compile
/// output, its end and the filter results are all taken).
///
/// Also returns whether a run ended (a compile's end or a filter's
/// result): its frame then redraws everything, because a run shares
/// Flash's terminal and may have written over the screen (`/dev/tty`).
fn take_runs(editor: &mut Editor, runner: &Runner, counts: &mut RunCounts) -> (Effects, bool) {
    counts.takes += 1;
    let mut ended = false;
    let taken = runner.take(RUN_TAKE_MAX);
    if let Some(waited) = taken.waited {
        let waited = nanos(waited);
        counts.output_waits += 1;
        counts.output_wait_total_ns += waited;
        counts.output_wait_max_ns = counts.output_wait_max_ns.max(waited);
    }
    let mut fx = taken.update.map_or_else(Effects::default, |update| {
        counts.bytes += update.text.len() as u64;
        ended |= update.end.is_some();
        editor.run_output(update)
    });
    for done in taken.filters {
        ended = true;
        fx = fx.or(editor.filter_done(done));
    }
    (fx, ended)
}

/// Takes what the picker worker has: its match result, at most
/// [`flash_core::picker::PICKER_TAKE_ITEMS`] walk items and a preview; the
/// schedule learns whether items were left. Whether the frame must redraw.
/// An accept waiting for the match queues its open, handled in the same
/// step.
fn take_picks(
    editor: &mut Editor,
    worker: &PickerWorker,
    counts: &mut PickCounts,
    schedule: &mut RunSchedule,
) -> bool {
    let taken = worker.take();
    counts.takes += 1;
    counts.items += taken
        .items
        .iter()
        .map(|b| b.items.len() as u64)
        .sum::<u64>();
    counts.backlogged_takes += u64::from(taken.more);
    let mut fx = taken
        .matched
        .map_or_else(Effects::default, |done| editor.picker_matched(done));
    for batch in taken.items {
        fx = fx.or(editor.picker_items(batch.picker, batch.source, batch.items));
        if batch.cut {
            fx = fx.or(editor.picker_cut(batch.picker, batch.source));
        }
        if batch.done {
            fx = fx.or(editor.picker_listed(batch.picker, batch.source));
        }
    }
    if let Some(done) = taken.preview {
        fx = fx.or(editor.picker_preview(done));
    }
    schedule.took(Instant::now(), taken.more);
    fx.needs_redraw()
}

/// After a take: the schedule learns whether it left output behind (a
/// take is then due again), counted as a backlog; returns that.
fn took(schedule: &mut RunSchedule, runner: &Runner, counts: &mut RunCounts) -> bool {
    let backlog = runner.has_more();
    schedule.took(Instant::now(), backlog);
    counts.backlogged_takes += u64::from(backlog);
    backlog
}

/// Hands a language-server event to the editor (which drops anything
/// stale).
fn lsp_event(editor: &mut Editor, lsp: &Lsp, times: &mut LspTimes, event: LspEvent) -> Effects {
    match event {
        LspEvent::Attached { doc, session } => editor.lsp_attached(doc, session),
        LspEvent::Capabilities {
            doc,
            session,
            trigger_characters,
            resolve_provider,
        } => editor.lsp_capabilities(doc, session, trigger_characters, resolve_provider),
        LspEvent::DiagnosticsReady => {
            let batches = lsp.take_diagnostics();
            times.diagnostics(batches.len());
            batches.into_iter().fold(Effects::default(), |fx, batch| {
                fx.or(editor.lsp_diagnostics(batch))
            })
        }
        LspEvent::Reply(reply) => {
            let (id, at) = (reply.id, Instant::now());
            let (fx, outcome) = editor.lsp_reply_outcome(reply);
            times.answered(id, at, outcome);
            fx
        }
        LspEvent::Stopped { doc, session } => editor.lsp_stopped(doc, session),
        LspEvent::Status(message) => editor.notify(message),
        LspEvent::Failed { doc, why } => editor.lsp_failed(doc, why),
    }
}
