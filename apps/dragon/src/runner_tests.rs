//! The runner against real `sh`. Every wait is bounded by [`WAIT`]; a test
//! that fails drops its runner while unwinding, which kills the groups it
//! still runs.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dragon_core::{
    CompileJob, FILTER_OUTPUT_CAP, FilterDone, FilterError, FilterInput, FilterJob, FilterOutput,
    FilterUse, RUN_OUTPUT_CAP, RUN_TAKE_MAX, RunEnd, RunExit, RunId, STOP_GRACE,
};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use super::*;

const WAIT: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(5);

/// A runner whose `wake` counts its calls.
fn runner() -> (Runner, Arc<AtomicUsize>) {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    let runner = Runner::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        true
    });
    (runner, wakes)
}

fn here() -> PathBuf {
    PathBuf::from(".")
}

fn compile(runner: &mut Runner, id: u64, command: &str) -> RunId {
    let id = RunId(id);
    runner.compile(CompileJob {
        id,
        command: command.to_owned(),
        dir: here(),
    });
    id
}

/// Takes `runner`'s output with `max` per take until the end arrives.
fn finish_with(runner: &Runner, id: RunId, max: usize) -> (String, RunEnd) {
    let deadline = Instant::now() + WAIT;
    let mut text = String::new();
    loop {
        match runner.take(max).update {
            Some(update) => {
                assert_eq!(update.id, id);
                assert!(update.text.len() <= max, "a take is at most {max} bytes");
                text.push_str(&update.text);
                if let Some(end) = update.end {
                    return (text, end);
                }
            }
            None => {
                assert!(
                    Instant::now() < deadline,
                    "no end in {WAIT:?}; text {text:?}"
                );
                thread::sleep(TICK);
            }
        }
    }
}

fn finish(runner: &Runner, id: RunId) -> (String, RunEnd) {
    finish_with(runner, id, RUN_TAKE_MAX)
}

/// Takes output until it has `lines` whole lines (the end must not come).
fn lines(runner: &Runner, lines: usize) -> Vec<String> {
    let deadline = Instant::now() + WAIT;
    let mut text = String::new();
    while text.matches('\n').count() < lines {
        match runner.take(RUN_TAKE_MAX).update {
            Some(update) => {
                assert!(update.end.is_none(), "ended early: {text:?}{update:?}");
                text.push_str(&update.text);
            }
            None => {
                assert!(Instant::now() < deadline, "no {lines} lines in {WAIT:?}");
                thread::sleep(TICK);
            }
        }
    }
    text.lines().map(str::to_owned).collect()
}

fn pid(line: &str) -> Pid {
    Pid::from_raw(line.trim().parse().expect("a pid")).expect("a positive pid")
}

/// The state letter in `/proc/<pid>/stat` (`Z` for a zombie).
fn proc_state(pid: Pid) -> Option<char> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero())).ok()?;
    stat.rsplit_once(')')?.1.trim_start().chars().next()
}

/// The process no longer runs: it does not exist, or it is a zombie
/// waiting for its parent.
fn gone(pid: Pid) -> bool {
    match test_kill_process(pid) {
        Err(e) => e == Errno::SRCH,
        Ok(()) => proc_state(pid) == Some('Z'),
    }
}

fn gone_within(pid: Pid, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if gone(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(TICK);
    }
}

/// Kills a process a test left running on purpose.
fn cleanup(pid: Pid) {
    if !gone(pid) {
        let _ = kill_process(pid, Signal::KILL);
    }
}

#[test]
fn output_and_exit_status() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, r"printf 'a\nb\n'; exit 3");
    let (text, end) = finish(&runner, id);
    assert_eq!(text, "a\nb\n");
    assert_eq!(end.exit, RunExit::Code(3));
    assert_eq!(end.dropped, 0);
    assert!(end.elapsed < WAIT);
}

#[test]
fn stderr_is_merged() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "echo out; echo err >&2");
    let (text, end) = finish(&runner, id);
    assert_eq!(text, "out\nerr\n");
    assert_eq!(end.exit, RunExit::Code(0));
}

#[test]
fn a_signal_is_reported() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "kill -9 $$");
    let (_, end) = finish(&runner, id);
    assert_eq!(end.exit, RunExit::Signal(9));
}

#[test]
fn stop_ends_a_run_and_its_children() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "sleep 600 & echo $!; wait");
    let sleep = pid(&lines(&runner, 1)[0]);
    let stopped_at = Instant::now();
    runner.stop(id);
    let (_, end) = finish(&runner, id);
    assert_eq!(end.exit, RunExit::Stopped);
    assert!(stopped_at.elapsed() < STOP_GRACE + Duration::from_secs(1));
    assert!(
        gone_within(sleep, Duration::from_secs(1)),
        "sleep {sleep} runs"
    );
}

#[test]
fn a_term_ignoring_command_is_killed() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "trap '' TERM; echo $$; sleep 600");
    let shell = pid(&lines(&runner, 1)[0]);
    let stopped_at = Instant::now();
    runner.stop(id);
    let (_, end) = finish(&runner, id);
    let took = stopped_at.elapsed();
    assert_eq!(end.exit, RunExit::Stopped);
    assert!(took >= STOP_GRACE, "ended after {took:?}");
    assert!(
        took < STOP_GRACE + Duration::from_secs(1),
        "ended after {took:?}"
    );
    assert!(
        signal_log(shell).contains(&Logged::Signal(Signal::KILL, false)),
        "{:?}",
        signal_log(shell)
    );
}

#[test]
fn stop_continues_a_stopped_group_so_it_acts_on_sigterm() {
    // A command stopped by job control (as one reading Dragon's terminal
    // from the background is, by SIGTTIN) does not act on SIGTERM until
    // it is continued. The stop sends SIGCONT after SIGTERM, so the shell
    // dies of the SIGTERM at once instead of waiting for the SIGKILL.
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "echo $$; kill -STOP $$; echo resumed");
    let shell = pid(&lines(&runner, 1)[0]);
    let deadline = Instant::now() + WAIT;
    while proc_state(shell) != Some('T') {
        assert!(Instant::now() < deadline, "sh {shell} never stopped");
        thread::sleep(TICK);
    }
    let stopped_at = Instant::now();
    runner.stop(id);
    assert!(
        gone_within(shell, STOP_GRACE / 4),
        "sh {shell} still {:?} after {:?}",
        proc_state(shell),
        stopped_at.elapsed()
    );
    let (text, end) = finish(&runner, id);
    assert_eq!(end.exit, RunExit::Stopped);
    assert!(!text.contains("resumed"), "{text:?}");
    let log = signal_log(shell);
    assert_eq!(
        log,
        [
            Logged::Signal(Signal::TERM, false),
            Logged::Signal(Signal::CONT, false),
            // The group still holds the zombie shell at the deadline.
            Logged::Signal(Signal::KILL, false),
            Logged::Reaped,
        ],
        "SIGCONT follows SIGTERM, all before the reap"
    );
}

#[test]
fn stop_kills_a_descendant_the_shell_leaves_behind() {
    let (mut runner, _) = runner();
    let id = compile(
        &mut runner,
        1,
        "echo $$; (trap '' TERM; exec sleep 600) & echo $!; wait",
    );
    let pids = lines(&runner, 2);
    let (shell, sleep) = (pid(&pids[0]), pid(&pids[1]));
    let stopped_at = Instant::now();
    runner.stop(id);

    // The shell exits on SIGTERM at once; the sleep ignores it. While the
    // grace runs the shell is held unreaped, so its group stays ours.
    thread::sleep(STOP_GRACE / 2);
    assert_eq!(
        proc_state(shell),
        Some('Z'),
        "the shell is held as a zombie"
    );
    assert!(!gone(sleep), "the sleep ignores SIGTERM");
    let early = runner.take(RUN_TAKE_MAX).update;
    assert!(
        early.as_ref().is_none_or(|u| u.end.is_none()),
        "no end before the grace: {early:?}"
    );

    let (_, end) = finish(&runner, id);
    let took = stopped_at.elapsed();
    assert_eq!(end.exit, RunExit::Stopped);
    assert!(took >= STOP_GRACE, "the end came after {took:?}");
    assert!(
        gone_within(
            sleep,
            (STOP_GRACE + Duration::from_secs(1)).saturating_sub(took)
        ),
        "sleep {sleep} survived the stop"
    );
    let log = signal_log(shell);
    assert_eq!(
        log,
        [
            Logged::Signal(Signal::TERM, false),
            Logged::Signal(Signal::CONT, false),
            Logged::Signal(Signal::KILL, false),
            Logged::Reaped,
        ],
        "the group got SIGKILL before the shell was reaped"
    );
}

/// Every signal sent to `pgid` came before its leader's single reap.
fn assert_signals_before_reap(pgid: Pid) -> Vec<Logged> {
    let log = signal_log(pgid);
    let reaps: Vec<usize> = (0..log.len())
        .filter(|&i| log[i] == Logged::Reaped)
        .collect();
    assert_eq!(reaps.len(), 1, "one reap of {pgid}: {log:?}");
    for (i, entry) in log.iter().enumerate() {
        if let Logged::Signal(_, reaped) = entry {
            assert!(!reaped && i < reaps[0], "a signal after the reap: {log:?}");
        }
    }
    log
}

#[test]
fn escalation_never_signals_after_the_leader_is_reaped() {
    // A stopped run whose whole group exits on SIGTERM.
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "echo $$; exec sleep 600");
    let leader = pid(&lines(&runner, 1)[0]);
    runner.stop(id);
    let (_, end) = finish(&runner, id);
    assert_eq!(end.exit, RunExit::Stopped);
    let log = assert_signals_before_reap(leader);
    assert_eq!(log[0], Logged::Signal(Signal::TERM, false));
    runner.stop(id);
    assert_eq!(signal_log(leader), log, "a second stop sends nothing");

    // A run that finishes by itself while a stop races in: before its
    // exit, between its exit and its reap, or after the reap. A stop that
    // signalled makes the end `Stopped`; one that came late sends nothing.
    for (n, delay) in [0, 1, 2, 3, 5, 200].into_iter().enumerate() {
        let id = compile(&mut runner, 10 + n as u64, "exit 0");
        let leader = runner.pgid(id).expect("a running compile");
        thread::sleep(Duration::from_millis(delay));
        runner.stop(id);
        let (_, end) = finish(&runner, id);
        let log = assert_signals_before_reap(leader);
        let signalled = log.iter().any(|e| matches!(e, Logged::Signal(..)));
        assert_eq!(
            signalled,
            end.exit == RunExit::Stopped,
            "delay {delay} ms: {log:?}, {end:?}"
        );
    }

    // A stop after the end was reported.
    let id = compile(&mut runner, 20, "echo $$");
    let (text, end) = finish(&runner, id);
    assert_eq!(end.exit, RunExit::Code(0));
    runner.stop(id);
    assert_eq!(signal_log(pid(&text)), [Logged::Reaped]);
}

#[test]
fn the_output_is_capped() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, r"head -c 20000000 /dev/zero | tr '\0' x");
    let (text, end) = finish(&runner, id);
    assert_eq!(text.len(), RUN_OUTPUT_CAP);
    assert!(text.bytes().all(|b| b == b'x'));
    assert_eq!(end.dropped, (20_000_000 - RUN_OUTPUT_CAP) as u64);
    assert_eq!(end.exit, RunExit::Code(0));
}

#[test]
fn a_character_cut_by_the_cap_is_dropped() {
    let (mut runner, _) = runner();
    let fill = RUN_OUTPUT_CAP - 1;
    let command = format!(r"head -c {fill} /dev/zero | tr '\0' x; printf '\303\251abc'");
    let id = compile(&mut runner, 1, &command);
    let (text, end) = finish(&runner, id);
    assert_eq!(text.len(), fill, "the cut 'é' is not shown");
    assert!(text.bytes().all(|b| b == b'x'));
    assert_eq!(end.dropped, 5, "both bytes of 'é', and 'abc'");
}

#[test]
fn review_the_cap_bounds_the_decoded_text() {
    // The owner's reproducer: bytes that are not UTF-8 each become a
    // three-byte U+FFFD, so a cap on bytes read kept 48 MiB of text. The
    // cap counts the text kept; `dropped` still counts bytes read.
    let (mut runner, _) = runner();
    let id = compile(
        &mut runner,
        1,
        &format!(r"head -c {RUN_OUTPUT_CAP} /dev/zero | tr '\0' '\377'"),
    );
    let (text, end) = finish(&runner, id);
    let shown = RUN_OUTPUT_CAP / 3;
    assert_eq!(text.len(), shown * 3, "whole characters up to the cap");
    assert!(text.chars().all(|c| c == char::REPLACEMENT_CHARACTER));
    assert_eq!(end.dropped, (RUN_OUTPUT_CAP - shown) as u64);
}

#[test]
fn a_character_cut_short_at_the_end_still_fits_the_cap() {
    // A run that ends in the start of a character shows U+FFFD for it,
    // unless that would go past the cap.
    let (mut full, _) = runner();
    let fill = RUN_OUTPUT_CAP - 1;
    let command = format!(r"head -c {fill} /dev/zero | tr '\0' x; printf '\303'");
    let id = compile(&mut full, 1, &command);
    let (text, end) = finish(&full, id);
    assert_eq!(text.len(), fill);
    assert_eq!(end.dropped, 1);
    let (mut short, _) = runner();
    let id = compile(&mut short, 1, r"printf 'a\303'");
    let (text, end) = finish(&short, id);
    assert_eq!(text, "a\u{fffd}");
    assert_eq!(end.dropped, 0);
}

#[test]
fn one_wake_while_output_waits() {
    let (mut runner, wakes) = runner();
    let id = compile(&mut runner, 1, "seq 1 200000");
    let deadline = Instant::now() + WAIT;
    while !runner.end_waiting() {
        assert!(Instant::now() < deadline, "no end in {WAIT:?}");
        thread::sleep(TICK);
    }
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(runner.waiting());
    runner.received();
    let (text, _) = finish(&runner, id);
    assert_eq!(text.lines().count(), 200_000);
    assert!(!runner.has_more());
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "taking does not wake");

    // Drained, so the next output wakes again.
    let id = compile(&mut runner, 2, "echo again");
    let deadline = Instant::now() + WAIT;
    while wakes.load(Ordering::SeqCst) < 2 {
        assert!(Instant::now() < deadline, "no second wake in {WAIT:?}");
        thread::sleep(TICK);
    }
    assert_eq!(finish(&runner, id).0, "again\n");
}

#[test]
fn take_respects_max() {
    let (mut runner, _) = runner();
    let line = "aé€😀\n";
    let id = compile(&mut runner, 1, "yes 'aé€😀' | head -n 100000");
    let (text, _) = finish(&runner, id);
    assert_eq!(text, line.repeat(100_000));

    // A small max lands inside characters; each take stays whole.
    let id = compile(&mut runner, 2, "yes 'aé€😀' | head -n 1000");
    let (text, _) = finish_with(&runner, id, 7);
    assert_eq!(text, line.repeat(1000));
}

#[test]
fn a_split_character_is_decoded_once() {
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, r"printf '\303'; sleep 0.2; printf '\251\n'");
    assert_eq!(finish(&runner, id).0, "é\n");

    let id = compile(&mut runner, 2, r"printf '\377a\n'");
    assert_eq!(finish(&runner, id).0, "\u{FFFD}a\n");
}

/// Waits until compile output's end is waiting to be taken.
fn wait_end_waiting(runner: &Runner) {
    let deadline = Instant::now() + WAIT;
    while !runner.end_waiting() {
        assert!(Instant::now() < deadline, "no end in {WAIT:?}");
        thread::sleep(TICK);
    }
}

#[test]
fn a_new_compile_over_untaken_output_keeps_one_wake() {
    // The first wake may still be in the channel when a new compile
    // replaces the output it announced: no second wake until a take.
    let (mut runner, wakes) = runner();
    compile(&mut runner, 1, "echo old");
    wait_end_waiting(&runner);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    let id = compile(&mut runner, 2, "echo new");
    wait_end_waiting(&runner);
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake outstanding");
    assert!(
        runner.waiting(),
        "the outstanding wake has something to take"
    );
    runner.received();
    assert_eq!(finish(&runner, id).0, "new\n");
    assert!(!runner.has_more());

    // Taken: the next output wakes again.
    let id = compile(&mut runner, 3, "echo again");
    let deadline = Instant::now() + WAIT;
    while wakes.load(Ordering::SeqCst) < 2 {
        assert!(Instant::now() < deadline, "no wake for the next run");
        thread::sleep(TICK);
    }
    assert_eq!(finish(&runner, id).0, "again\n");
}

#[test]
fn a_take_waits_for_a_wake_being_sent() {
    // The flag is set and the wake sent under one lock: a take cannot
    // clear the flag before the wake it stands for is in the channel.
    let entered = Arc::new(AtomicUsize::new(0));
    let sent_at = Arc::new(Mutex::new(None));
    let (wake_entered, wake_sent) = (Arc::clone(&entered), Arc::clone(&sent_at));
    let mut runner = Runner::new(move || {
        wake_entered.fetch_add(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(300));
        *lock(&wake_sent) = Some(Instant::now());
        true
    });
    let id = compile(&mut runner, 1, "echo x");
    let deadline = Instant::now() + WAIT;
    while entered.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no wake in {WAIT:?}");
        thread::sleep(Duration::from_millis(1));
    }
    let first = runner.take(RUN_TAKE_MAX).update;
    let took_at = Instant::now();
    let sent = *lock(&sent_at);
    assert!(
        sent.is_some_and(|sent| sent <= took_at),
        "the take returned while the wake was being sent"
    );
    // The end may have come with the first take.
    let text = match first {
        Some(RunUpdate {
            text, end: Some(_), ..
        }) => text,
        first => first.map(|u| u.text).unwrap_or_default() + &finish(&runner, id).0,
    };
    assert_eq!(text, "x\n");
}

/// The app's channel as a wake sees it: messages waiting, and the most
/// that were ever waiting at once.
#[derive(Default)]
struct Channel {
    queued: AtomicUsize,
    most: AtomicUsize,
}

#[test]
fn at_most_one_wake_is_queued() {
    // A main loop that takes only after it receives a wake, then until
    // nothing is left. Output, filter results and a compile that replaces
    // a run whose wake is still queued interleave with its takes.
    let channel = Arc::new(Channel::default());
    let tx = Arc::clone(&channel);
    let mut runner = Runner::new(move || {
        // A slow send widens any gap between the flag and the message.
        thread::sleep(Duration::from_micros(200));
        let queued = tx.queued.fetch_add(1, Ordering::SeqCst) + 1;
        tx.most.fetch_max(queued, Ordering::SeqCst);
        true
    });
    compile(&mut runner, 1, "seq 1 50000");
    let deadline = Instant::now() + WAIT;
    let (mut takes, mut replaced, mut ended, mut filters) = (0, false, false, 0);
    while !(ended && filters == 3) {
        assert!(Instant::now() < deadline, "not done in {WAIT:?}");
        if channel.queued.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_micros(500));
            continue;
        }
        if !replaced {
            // A key press handled before the first wake is received: a
            // new compile replaces the output that wake announced.
            replaced = true;
            compile(&mut runner, 2, "seq 1 50000");
            for n in 0..3 {
                runner.filter(FilterJob {
                    id: RunId(100 + n),
                    command: "echo f".to_owned(),
                    dir: here(),
                    input: FilterInput::Once,
                    output: FilterUse::Text,
                });
            }
            // A slow frame: the new runs produce before the wake is
            // received.
            thread::sleep(Duration::from_millis(100));
        }
        receive(&runner, &channel);
        while runner.has_more() {
            let taken = runner.take(4096);
            if let Some(update) = taken.update {
                takes += 1;
                ended |= update.id == RunId(2) && update.end.is_some();
            }
            filters += taken.filters.len();
        }
    }
    assert!(takes > 10, "output came in pieces ({takes} takes)");
    assert_eq!(channel.most.load(Ordering::SeqCst), 1);
}

/// Waits until `channel` holds `n` wakes.
fn queued(channel: &Channel, n: usize) {
    let deadline = Instant::now() + WAIT;
    while channel.queued.load(Ordering::SeqCst) != n {
        assert!(
            Instant::now() < deadline,
            "not {n} wakes queued in {WAIT:?}"
        );
        thread::sleep(TICK);
    }
}

/// The main loop dequeues one wake.
fn receive(runner: &Runner, channel: &Channel) {
    channel.queued.fetch_sub(1, Ordering::SeqCst);
    runner.received();
}

#[test]
fn review_a_take_before_its_wake_is_received_keeps_the_flag() {
    // The owner's reproducer (11c-1 review): a take that empties the
    // outbox while its wake is still queued must not clear the flag, or
    // the next result queues a second wake.
    let channel = Arc::new(Channel::default());
    let tx = Arc::clone(&channel);
    let mut runner = Runner::new(move || {
        let queued = tx.queued.fetch_add(1, Ordering::SeqCst) + 1;
        tx.most.fetch_max(queued, Ordering::SeqCst);
        true
    });
    let job = |id| FilterJob {
        id: RunId(id),
        command: "true".to_owned(),
        dir: here(),
        input: FilterInput::Once,
        output: FilterUse::Text,
    };
    // A wake, received; its take empties the outbox.
    let id = compile(&mut runner, 1, "true");
    queued(&channel, 1);
    receive(&runner, &channel);
    finish(&runner, id);
    // A filter's wake is queued when a take (a filter result taken
    // between compile output and filters, or a frame taking while
    // `has_more`) consumes its result.
    runner.filter(job(2));
    queued(&channel, 1);
    let deadline = Instant::now() + WAIT;
    let mut taken = 0;
    while taken == 0 {
        assert!(Instant::now() < deadline, "no filter result in {WAIT:?}");
        taken = runner.take(RUN_TAKE_MAX).filters.len();
    }
    // Another result before that wake is received: no second wake.
    runner.filter(job(3));
    let deadline = Instant::now() + WAIT;
    while !runner.waiting() {
        assert!(Instant::now() < deadline, "no filter result in {WAIT:?}");
        thread::sleep(TICK);
    }
    assert_eq!(channel.most.load(Ordering::SeqCst), 1, "two wakes queued");
    // Received: its take clears the flag, and the next result wakes.
    receive(&runner, &channel);
    assert_eq!(runner.take(RUN_TAKE_MAX).filters.len(), 1);
    assert!(!runner.has_more());
    runner.filter(job(4));
    queued(&channel, 1);
}

/// A runner holding small output up to `coalesce`, and the times of its
/// wakes.
fn timed_runner(coalesce: Duration) -> (Runner, Arc<Mutex<Vec<Instant>>>) {
    let times = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&times);
    let runner = Runner::with_coalesce(
        move || {
            lock(&log).push(Instant::now());
            true
        },
        coalesce,
    );
    (runner, times)
}

/// The time of the first wake.
fn first_wake(times: &Mutex<Vec<Instant>>) -> Instant {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(&t) = lock(times).first() {
            return t;
        }
        assert!(Instant::now() < deadline, "no wake in {WAIT:?}");
        thread::sleep(TICK);
    }
}

#[test]
fn small_output_waits_for_the_coalesce_delay() {
    let (mut runner, times) = timed_runner(Duration::from_secs(1));
    let start = Instant::now();
    compile(&mut runner, 1, "echo x; sleep 5");
    let woken = first_wake(&times) - start;
    assert!(woken >= Duration::from_secs(1), "woken after {woken:?}");
    runner.received();
    let taken = runner.take(RUN_TAKE_MAX).update.expect("the output");
    assert_eq!((taken.text.as_str(), taken.end), ("x\n", None));
}

#[test]
fn a_take_says_how_long_its_oldest_output_waited() {
    let (mut runner, times) = timed_runner(Duration::from_millis(300));
    compile(&mut runner, 1, "echo x; sleep 5");
    first_wake(&times);
    runner.received();
    let taken = runner.take(RUN_TAKE_MAX);
    let waited = taken.waited.expect("output was taken");
    assert!(
        waited >= Duration::from_millis(300) && waited < WAIT,
        "waited {waited:?}"
    );
    assert_eq!(taken.update.map(|u| u.text), Some("x\n".to_owned()));
    // Nothing left: the next take waited for nothing.
    assert_eq!(runner.take(RUN_TAKE_MAX).waited, None);
}

#[test]
fn review_owed_output_wakes_before_the_exit_when_the_pipe_closes() {
    // The owner's reproducer: a line, stdout and stderr closed, then a
    // long sleep. The line's wake is owed; it must not wait for the exit.
    let (mut runner, times) = timed_runner(Duration::from_millis(300));
    let start = Instant::now();
    compile(&mut runner, 1, "echo x; exec >&- 2>&-; sleep 5");
    let woken = first_wake(&times) - start;
    assert!(woken < Duration::from_secs(3), "woken after {woken:?}");
    runner.received();
    let taken = runner.take(RUN_TAKE_MAX).update.expect("the line");
    assert_eq!((taken.text.as_str(), taken.end), ("x\n", None));
}

#[test]
fn review_a_split_character_keeps_the_wake_owed_for_earlier_text() {
    // The owner's reproducer: a line, then the first byte of a two-byte
    // character in a later write. That read decodes nothing new, and the
    // line's wake must still come.
    let (mut runner, times) = timed_runner(Duration::from_millis(300));
    let start = Instant::now();
    compile(&mut runner, 1, r"echo x; sleep 0.1; printf '\303'; sleep 5");
    let woken = first_wake(&times) - start;
    assert!(woken < Duration::from_secs(3), "woken after {woken:?}");
    runner.received();
    let taken = runner.take(RUN_TAKE_MAX).update.expect("the line");
    assert_eq!(taken.text, "x\n");
}

#[test]
fn a_full_take_and_the_end_wake_at_once() {
    // A take's worth of output.
    let (mut runner, times) = timed_runner(Duration::from_secs(60));
    let start = Instant::now();
    let fill = RUN_TAKE_MAX + 10;
    compile(
        &mut runner,
        1,
        &format!(r"head -c {fill} /dev/zero | tr '\0' x; sleep 5"),
    );
    let woken = first_wake(&times) - start;
    assert!(woken < Duration::from_secs(5), "woken after {woken:?}");

    // The end, after small output.
    let (mut runner, times) = timed_runner(Duration::from_secs(60));
    let start = Instant::now();
    let id = compile(&mut runner, 1, "echo x");
    let woken = first_wake(&times) - start;
    assert!(woken < Duration::from_secs(5), "woken after {woken:?}");
    runner.received();
    let (text, end) = finish(&runner, id);
    assert_eq!((text.as_str(), end.exit), ("x\n", RunExit::Code(0)));
}

#[test]
fn a_passed_deadline_is_met_while_data_never_pauses() {
    // A pipe that holds several reads' worth: every poll finds data, so
    // none times out, and the deadline is still met between reads.
    let (rx, tx) = pipe_with(PipeFlags::CLOEXEC).unwrap();
    let (reaped, _reaped_tx) = pipe_with(PipeFlags::CLOEXEC).unwrap();
    let size = rustix::pipe::fcntl_setpipe_size(&tx, 8 * READ_CHUNK).unwrap();
    assert!(size >= 4 * READ_CHUNK, "pipe of {size} bytes");
    rustix::io::write(&tx, &vec![b'x'; 4 * READ_CHUNK]).unwrap();
    drop(tx);
    let mut calls = Vec::new();
    read_until_reaped_or(rx.as_fd(), reaped.as_fd(), |bytes| {
        calls.push(bytes.map(<[u8]>::len));
        // A deadline that has passed, after data only.
        bytes.map(|_| Instant::now())
    });
    assert_eq!(
        calls.get(..2),
        Some(&[Some(READ_CHUNK), None][..]),
        "the deadline is met before the next read: {calls:?}"
    );
}

#[test]
fn a_flood_of_small_writes_is_taken_in_batches() {
    // A main loop that takes after each wake until nothing is left, as
    // the app does. Without coalescing, each small write is a take.
    let channel = Arc::new(Channel::default());
    let tx = Arc::clone(&channel);
    let mut runner = Runner::new(move || {
        let queued = tx.queued.fetch_add(1, Ordering::SeqCst) + 1;
        tx.most.fetch_max(queued, Ordering::SeqCst);
        true
    });
    let span = Duration::from_millis(500);
    compile(&mut runner, 1, "while :; do echo 'a.rs:1:1: flood'; done");
    let (start, mut takes, mut bytes) = (Instant::now(), 0_u64, 0);
    while start.elapsed() < span {
        if channel.queued.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_micros(200));
            continue;
        }
        receive(&runner, &channel);
        loop {
            let taken = runner.take(RUN_TAKE_MAX);
            if let Some(update) = taken.update {
                takes += 1;
                bytes += update.text.len();
            }
            if !runner.has_more() {
                break;
            }
        }
    }
    assert!(bytes > 0, "no output in {span:?}");
    // One take per delay, plus the takes a full batch brings.
    let most =
        (span.as_millis() / RUN_COALESCE.as_millis()) as u64 * 2 + (bytes / RUN_TAKE_MAX) as u64;
    assert!(
        takes <= most,
        "{takes} takes of {bytes} bytes in {span:?} (at most {most})"
    );
    assert_eq!(channel.most.load(Ordering::SeqCst), 1);
}

#[test]
fn a_spawn_error_is_an_end() {
    let (mut runner, wakes) = runner();
    let id = RunId(1);
    runner.compile(CompileJob {
        id,
        command: "true".to_owned(),
        dir: PathBuf::from("/nonexistent/dragon-runner-test"),
    });
    let (text, end) = finish(&runner, id);
    assert_eq!(text, "");
    assert!(matches!(end.exit, RunExit::SpawnFailed(_)), "{end:?}");
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn dropping_the_runner_kills_the_group() {
    let (mut runner, _) = runner();
    compile(&mut runner, 1, "echo $$; sleep 600 & echo $!; wait");
    let pids = lines(&runner, 2);
    let (shell, sleep) = (pid(&pids[0]), pid(&pids[1]));
    drop(runner);
    assert!(
        gone_within(sleep, Duration::from_secs(1)),
        "sleep {sleep} runs"
    );
    assert!(
        gone_within(shell, Duration::from_secs(1)),
        "sh {shell} runs"
    );
    // Drop does not wait: the waiter reaps (and logs it) on its own.
    let deadline = Instant::now() + WAIT;
    while !signal_log(shell).contains(&Logged::Reaped) {
        assert!(
            Instant::now() < deadline,
            "sh {shell} not reaped in {WAIT:?}"
        );
        thread::sleep(TICK);
    }
    assert_signals_before_reap(shell);
}

#[test]
fn a_new_compile_stops_the_old_one() {
    let (mut runner, _) = runner();
    compile(&mut runner, 1, "sleep 600 & echo $!; wait");
    let sleep = pid(&lines(&runner, 1)[0]);
    let id = compile(&mut runner, 2, "echo two");
    let (text, end) = finish(&runner, id);
    assert_eq!((text.as_str(), end.exit), ("two\n", RunExit::Code(0)));
    assert!(gone_within(sleep, STOP_GRACE + Duration::from_secs(1)));
}

/// A compile of `command` in `dir`.
fn compile_in(runner: &mut Runner, id: u64, command: &str, dir: &std::path::Path) -> RunId {
    let id = RunId(id);
    runner.compile(CompileJob {
        id,
        command: command.to_owned(),
        dir: dir.to_owned(),
    });
    id
}

#[test]
fn review_a_recompile_starts_once_the_old_run_has_stopped() {
    // The owner's reproducer: the old run's SIGTERM cleanup (a trap) was
    // still running when its replacement started, so two builds could
    // touch the same files at once.
    let dir = tempfile::tempdir().unwrap();
    let (mut runner, _) = runner();
    let old = "trap 'sleep 0.3; echo cleaned > old; exit 0' TERM; \
               echo ready; while :; do sleep 0.01; done";
    compile_in(&mut runner, 1, old, dir.path());
    assert_eq!(lines(&runner, 1), ["ready"]);
    let start = Instant::now();
    let id = compile_in(&mut runner, 2, "cat old || echo not cleaned", dir.path());
    let queued = start.elapsed();
    assert!(
        queued < Duration::from_millis(200),
        "compile blocked {queued:?}"
    );
    let (text, end) = finish(&runner, id);
    assert_eq!((text.as_str(), end.exit), ("cleaned\n", RunExit::Code(0)));
}

#[test]
fn review_a_queued_compile_that_is_stopped_or_dropped_never_starts() {
    let dir = tempfile::tempdir().unwrap();
    // The old run ignores SIGTERM, so it stops only at STOP_GRACE.
    let old = "trap '' TERM; echo ready; sleep 600";
    let (mut runner, _) = runner();
    compile_in(&mut runner, 1, old, dir.path());
    assert_eq!(lines(&runner, 1), ["ready"]);
    let id = compile_in(&mut runner, 2, "touch stopped", dir.path());
    runner.stop(id);
    let start = Instant::now();
    let (text, end) = finish(&runner, id);
    assert_eq!((text.as_str(), end.exit), ("", RunExit::Stopped));
    assert!(
        start.elapsed() < STOP_GRACE,
        "the stop waited for the old run"
    );

    let (mut second, _) = self::runner();
    compile_in(&mut second, 1, old, dir.path());
    assert_eq!(lines(&second, 1), ["ready"]);
    compile_in(&mut second, 2, "touch dropped", dir.path());
    drop(second);

    thread::sleep(STOP_GRACE + Duration::from_millis(500));
    assert!(
        !dir.path().join("stopped").exists(),
        "the stopped compile ran"
    );
    assert!(
        !dir.path().join("dropped").exists(),
        "the dropped compile ran"
    );
}

/// This process's threads named `name` (`/proc/self/task/*/comm`).
fn threads_named(name: &str) -> usize {
    fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|t| fs::read_to_string(t.ok()?.path().join("comm")).ok())
        .filter(|comm| comm.trim_end() == name)
        .count()
}

#[test]
fn review_queued_compiles_share_one_waiting_thread() {
    // The owner's reproducer: 64 recompiles, each stopped while queued
    // behind a run that ignores SIGTERM, left 64 threads waiting for it.
    let dir = tempfile::tempdir().unwrap();
    let (mut runner, _) = runner();
    compile_in(
        &mut runner,
        1,
        "trap '' TERM; echo ready; sleep 600",
        dir.path(),
    );
    assert_eq!(lines(&runner, 1), ["ready"]);
    let before = threads_named("dragon-run-queue");
    for n in 2..66 {
        let id = compile_in(&mut runner, n, "touch ran", dir.path());
        runner.stop(id);
    }
    let last = compile_in(&mut runner, 66, "echo last", dir.path());
    let waiting = threads_named("dragon-run-queue") - before;
    assert!(waiting <= 1, "{waiting} threads wait for the old run");
    let (text, end) = finish(&runner, last);
    assert_eq!((text.as_str(), end.exit), ("last\n", RunExit::Code(0)));
    assert!(!dir.path().join("ran").exists(), "a stopped compile ran");
}

#[test]
fn the_end_does_not_wait_for_a_descendant_holding_the_pipe() {
    // A run that was never stopped leaves its descendants alone (they are
    // not known to be ours once the shell is reaped); its end still comes.
    let (mut runner, _) = runner();
    let id = compile(&mut runner, 1, "sleep 30 & echo $!");
    let (text, end) = finish(&runner, id);
    let sleep = pid(&text);
    let alive = !gone(sleep);
    cleanup(sleep);
    assert_eq!(end.exit, RunExit::Code(0));
    assert!(alive, "the descendant was not signalled");
}

fn filter(runner: &mut Runner, command: &str, input: FilterInput, output: FilterUse) -> RunId {
    let id = RunId(1);
    runner.filter(FilterJob {
        id,
        command: command.to_owned(),
        dir: here(),
        input,
        output,
    });
    id
}

fn each(texts: &[&str]) -> FilterInput {
    FilterInput::Each(texts.iter().map(|&t| t.to_owned()).collect())
}

fn filter_done(runner: &Runner) -> FilterDone {
    let deadline = Instant::now() + WAIT;
    loop {
        let mut done = runner.take(RUN_TAKE_MAX).filters;
        if let Some(first) = done.pop() {
            assert!(done.is_empty(), "one filter, one result");
            return first;
        }
        assert!(Instant::now() < deadline, "no filter result in {WAIT:?}");
        thread::sleep(TICK);
    }
}

#[test]
fn filters_pipe_each_input() {
    let (mut runner, wakes) = runner();
    let id = filter(
        &mut runner,
        "tr a-z A-Z",
        each(&["ab", "cd\n"]),
        FilterUse::Text,
    );
    let done = filter_done(&runner);
    assert_eq!(done.id, id);
    assert_eq!(
        done.result,
        Ok(FilterOutput::Texts(vec!["AB".into(), "CD\n".into()]))
    );
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(!runner.has_more());
}

#[test]
fn a_filter_spawn_error_is_reported() {
    let (mut runner, _) = runner();
    runner.filter(FilterJob {
        id: RunId(1),
        command: "true".to_owned(),
        dir: PathBuf::from("/nonexistent/dragon-runner-test"),
        input: FilterInput::Once,
        output: FilterUse::Text,
    });
    let done = filter_done(&runner);
    assert!(
        matches!(done.result, Err(FilterError::Spawn(_))),
        "{done:?}"
    );
}

#[test]
fn filter_once_runs_once() {
    let (mut runner, _) = runner();
    filter(&mut runner, "echo $$", FilterInput::Once, FilterUse::Text);
    match filter_done(&runner).result {
        Ok(FilterOutput::Texts(texts)) => {
            assert_eq!(texts.len(), 1);
            pid(&texts[0]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn filter_nonzero_fails_with_stderr() {
    let (mut runner, _) = runner();
    filter(
        &mut runner,
        "echo bad >&2; exit 1",
        FilterInput::Once,
        FilterUse::Text,
    );
    assert_eq!(
        filter_done(&runner).result,
        Err(FilterError::Exit {
            index: 0,
            exit: RunExit::Code(1),
            stderr_line: "bad".into(),
        })
    );
}

#[test]
fn status_only_reports_each() {
    let (mut runner, _) = runner();
    filter(
        &mut runner,
        "grep -q a",
        each(&["a", "b"]),
        FilterUse::Status,
    );
    assert_eq!(
        filter_done(&runner).result,
        Ok(FilterOutput::Statuses(vec![true, false]))
    );
}

#[test]
fn review_pipe_to_discards_stdout_and_runs_every_input() {
    // The owner's reproducer: two selections and a command that exits 0
    // with stdout that is not UTF-8; only the first input reached the
    // command. `A-|` uses no output, so none is kept or checked.
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let (mut runner, _) = runner();
    let command = format!(r"cat >> {}; printf '\377'", log.display());
    filter(&mut runner, &command, each(&["a", "b"]), FilterUse::Discard);
    assert_eq!(filter_done(&runner).result, Ok(FilterOutput::Discarded));
    assert_eq!(fs::read_to_string(&log).unwrap(), "ab");
}

#[test]
fn pipe_to_keeps_no_output_and_stops_at_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    // Output past the cap is not a cut: it is not kept at all.
    let (mut first, _) = runner();
    let over = FILTER_OUTPUT_CAP + 1;
    let command = format!(r"head -c {over} /dev/zero");
    filter(&mut first, &command, each(&["a", "b"]), FilterUse::Discard);
    assert_eq!(filter_done(&first).result, Ok(FilterOutput::Discarded));
    // The first failure stops the rest, as `|` does.
    let (mut second, _) = runner();
    let command = format!("cat >> {}; echo no >&2; exit 3", log.display());
    filter(&mut second, &command, each(&["a", "b"]), FilterUse::Discard);
    assert_eq!(
        filter_done(&second).result,
        Err(FilterError::Exit {
            index: 0,
            exit: RunExit::Code(3),
            stderr_line: "no".into(),
        })
    );
    assert_eq!(fs::read_to_string(&log).unwrap(), "a");
}

#[test]
fn filter_truncated() {
    // The cap counts across the filter's selections.
    let half = FILTER_OUTPUT_CAP / 2 + 1;
    let (mut runner, _) = runner();
    let command = format!(r"head -c {half} /dev/zero | tr '\0' x");
    filter(&mut runner, &command, each(&["", ""]), FilterUse::Text);
    assert_eq!(filter_done(&runner).result, Err(FilterError::Truncated));
}

#[test]
fn review_a_failing_filter_over_the_cap_reports_its_failure() {
    // The owner's reproducer: past the cap, an error on stderr, exit 7.
    // The failure is what the user needs; the cut only matters for
    // output that would be applied.
    let (mut runner, _) = runner();
    let over = FILTER_OUTPUT_CAP + 1;
    let command = format!(r"head -c {over} /dev/zero | tr '\0' x; echo oops >&2; exit 7");
    filter(&mut runner, &command, FilterInput::Once, FilterUse::Text);
    assert_eq!(
        filter_done(&runner).result,
        Err(FilterError::Exit {
            index: 0,
            exit: RunExit::Code(7),
            stderr_line: "oops".into(),
        })
    );
}

#[test]
fn filter_not_utf8() {
    let (mut runner, _) = runner();
    filter(
        &mut runner,
        r"printf '\377'",
        FilterInput::Once,
        FilterUse::Text,
    );
    assert_eq!(
        filter_done(&runner).result,
        Err(FilterError::NotUtf8 { index: 0 })
    );
}

#[test]
fn filter_stop() {
    let (mut runner, _) = runner();
    let id = filter(&mut runner, "sleep 600", FilterInput::Once, FilterUse::Text);
    thread::sleep(Duration::from_millis(200));
    let stopped_at = Instant::now();
    runner.stop(id);
    assert_eq!(filter_done(&runner).result, Err(FilterError::Stopped));
    assert!(stopped_at.elapsed() < STOP_GRACE + Duration::from_secs(1));
}

#[test]
fn a_filter_input_larger_than_the_pipe_does_not_block() {
    let input: String = (0..110_000).map(|i| format!("{i:09}\n")).collect();
    assert!(input.len() >= 1 << 20);
    let (mut runner, _) = runner();
    filter(&mut runner, "cat", each(&[&input]), FilterUse::Text);
    assert_eq!(
        filter_done(&runner).result,
        Ok(FilterOutput::Texts(vec![input]))
    );
}
