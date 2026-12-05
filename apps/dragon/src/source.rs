//! Where the main loop's messages come from (PLAN 2.8; the Stage 7c
//! input-thread experiment, DECISIONS 045).
//!
//! - [`Threaded`] (the Stage 6 design): an input thread blocks in
//!   crossterm's `read` and sends each event down the channel the workers
//!   and the signal thread also send to; the main loop blocks on the
//!   channel. A key costs a thread wake-up and a channel hand-off before
//!   the main loop sees it.
//! - [`Polled`] (the default since Stage 7c): no input thread. The main loop blocks in one `poll(2)`
//!   over the terminal and a wake pipe; workers and the signal thread send
//!   down the channel and then write a byte to the pipe ([`Waker`]). When
//!   the terminal is readable, crossterm parses what is there on the main
//!   thread. Resizes reach crossterm through its own `SIGWINCH` pipe, which
//!   this `poll` does not watch, so the signal thread also forwards
//!   `SIGWINCH` as a wake-up.
//!
//! A terminal that hangs up (its emulator quits, an ssh connection drops)
//! reads as end of file or EIO forever, and crossterm 0.29 retries such a
//! read in a loop inside `poll`, never returning (Stage 10b #1). So
//! [`Polled`] asks the kernel whether the terminal has hung up before each
//! call into crossterm, and reports a hang-up as a read error instead.
//! A hang-up in the microseconds between that check and crossterm's read
//! still spins, and no signal can end it then; closing that window needs
//! crossterm changed. [`Threaded`]'s input thread waits inside crossterm's
//! read and cannot check first: it spins too, but the main loop serves the
//! `SIGHUP` a controlling terminal sends and exits.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crossterm::event as ct;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::pipe::{PipeFlags, pipe_with};

/// What [`Source::wait`] got.
#[derive(Debug)]
pub enum Waited<M> {
    Msg(M),
    /// The deadline passed with no message.
    Timeout,
    /// Every sender is gone.
    Closed,
}

/// The time left until `until` (zero once passed), for a wait.
fn left(until: Instant) -> Duration {
    until.saturating_duration_since(Instant::now())
}

/// A message source for the main loop. `M` is the loop's message type.
pub trait Source<M> {
    /// The next message, waiting for one, but not past `until` (the
    /// editor's [`deadline`](dragon_core::Editor::deadline); `None`: no
    /// limit).
    fn wait(&mut self, until: Option<Instant>) -> io::Result<Waited<M>>;
    /// The next message if one is ready.
    fn try_next(&mut self) -> io::Result<Option<M>>;
    /// The next message from the channel, never the terminal, waiting
    /// until `until`: for exit, after the terminal is the shell's again
    /// (its keys must not be read).
    fn recv_until(&mut self, until: Instant) -> Option<M>;
}

/// Messages from the channel only (an input thread sends the keys).
pub struct Threaded<M> {
    pub rx: Receiver<M>,
}

impl<M> Source<M> for Threaded<M> {
    fn recv_until(&mut self, until: Instant) -> Option<M> {
        self.rx.recv_timeout(left(until)).ok()
    }

    fn wait(&mut self, until: Option<Instant>) -> io::Result<Waited<M>> {
        Ok(match until {
            None => self.rx.recv().map_or(Waited::Closed, Waited::Msg),
            Some(until) => match self.rx.recv_timeout(left(until)) {
                Ok(m) => Waited::Msg(m),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Waited::Timeout,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Waited::Closed,
            },
        })
    }

    fn try_next(&mut self) -> io::Result<Option<M>> {
        match self.rx.try_recv() {
            Ok(m) => Ok(Some(m)),
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => Ok(None),
        }
    }
}

/// Terminal events taken in a row before the channel is looked at, so a
/// terminal that stays readable cannot starve signals and worker results
/// (Stage 7c review R5). Keys keep priority otherwise.
const INPUT_RUN: u32 = 16;

/// The next message: input first, but after `INPUT_RUN` inputs in a row
/// the channel first. `run` counts the inputs taken in a row.
fn next_fairly<M>(
    run: &mut u32,
    mut input: impl FnMut() -> io::Result<Option<M>>,
    mut channel: impl FnMut() -> Option<M>,
) -> io::Result<Option<M>> {
    if *run >= INPUT_RUN {
        *run = 0;
        if let Some(m) = channel() {
            return Ok(Some(m));
        }
    }
    if let Some(m) = input()? {
        *run += 1;
        return Ok(Some(m));
    }
    *run = 0;
    Ok(channel())
}

/// Whether the terminal on standard input has hung up: `poll` reports
/// `POLLHUP` (or an error) for it. One `poll(2)` with no wait.
fn terminal_hung_up() -> bool {
    let stdin = io::stdin();
    let stdin = stdin.as_fd();
    let mut fds = [PollFd::new(&stdin, PollFlags::empty())];
    match poll(&mut fds, Some(&rustix::event::Timespec::default())) {
        Ok(_) => fds[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL),
        Err(_) => false,
    }
}

/// The error a hang-up is reported as.
fn hung_up_error() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the terminal hung up")
}

/// Wakes a [`Polled`] source: after sending a message, write a byte.
#[derive(Clone)]
pub struct Waker(Arc<OwnedFd>);

impl Waker {
    /// Never blocks: a full pipe already means "wake up".
    pub fn wake(&self) {
        let _ = rustix::io::write(&*self.0, &[1]);
    }
}

/// The terminal read on the main thread, the channel for the rest.
pub struct Polled<M> {
    rx: Receiver<M>,
    wake_read: OwnedFd,
    /// Builds the message for a terminal event read at an instant.
    input: fn(ct::Event, Instant) -> M,
    /// Builds the message for a read error.
    error: fn(io::Error) -> M,
    /// Terminal events taken in a row ([`INPUT_RUN`]).
    run: u32,
    /// Whether standard input is the terminal read (false only in tests).
    terminal: bool,
    /// Every sender is gone: once nothing is left, `wait` says `Closed`.
    closed: bool,
    /// Every [`Waker`] is gone: the pipe reads as hung up forever, so it
    /// is no longer polled (it would spin).
    wakers_gone: bool,
}

impl<M> Polled<M> {
    /// A source over `rx`, and the [`Waker`] its senders use.
    pub fn new(
        rx: Receiver<M>,
        input: fn(ct::Event, Instant) -> M,
        error: fn(io::Error) -> M,
    ) -> io::Result<(Polled<M>, Waker)> {
        let (read, write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
        Ok((
            Polled {
                rx,
                wake_read: read,
                input,
                error,
                run: 0,
                terminal: true,
                closed: false,
                wakers_gone: false,
            },
            Waker(Arc::new(write)),
        ))
    }

    /// A source that reads no terminal: only the channel and the wake
    /// pipe (tests, which must not read the test runner's stdin).
    #[cfg(test)]
    fn without_terminal(rx: Receiver<M>) -> io::Result<(Polled<M>, Waker)> {
        fn no_input<M>(_: ct::Event, _: Instant) -> M {
            unreachable!("no terminal")
        }
        fn no_error<M>(_: io::Error) -> M {
            unreachable!("no terminal")
        }
        let (mut source, waker) = Polled::new(rx, no_input, no_error)?;
        source.terminal = false;
        Ok((source, waker))
    }

    /// Empties the wake pipe (it only says "look").
    fn drain_wakes(&self) {
        let mut buf = [0u8; 64];
        while matches!(rustix::io::read(&self.wake_read, &mut buf), Ok(n) if n > 0) {}
    }
}

impl<M> Source<M> for Polled<M> {
    fn recv_until(&mut self, until: Instant) -> Option<M> {
        self.rx.recv_timeout(left(until)).ok()
    }

    fn wait(&mut self, until: Option<Instant>) -> io::Result<Waited<M>> {
        loop {
            if let Some(m) = self.try_next()? {
                return Ok(Waited::Msg(m));
            }
            // As `Threaded`: no sender and nothing queued is the end
            // (owner audit: it spun here at full CPU).
            if self.closed {
                return Ok(Waited::Closed);
            }
            let timeout = match until.map(left) {
                Some(d) if d.is_zero() => return Ok(Waited::Timeout),
                Some(d) => Some(rustix::event::Timespec {
                    tv_sec: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
                    tv_nsec: rustix::event::Nsecs::from(d.subsec_nanos()),
                }),
                None => None,
            };
            let stdin = io::stdin();
            let stdin = stdin.as_fd();
            let mut fds = [
                PollFd::new(&self.wake_read, PollFlags::IN),
                PollFd::new(&stdin, PollFlags::IN),
            ];
            let watched = match (self.wakers_gone, self.terminal) {
                (false, true) => &mut fds[..],
                (false, false) => &mut fds[..1],
                (true, true) => &mut fds[1..],
                // Nothing can wake it: only the deadline.
                (true, false) => &mut fds[..0],
            };
            match poll(watched, timeout.as_ref()) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
            if !self.wakers_gone {
                let woken = fds[0].revents();
                if woken.intersects(PollFlags::HUP | PollFlags::ERR)
                    && !woken.contains(PollFlags::IN)
                {
                    self.wakers_gone = true;
                } else if !woken.is_empty() {
                    self.drain_wakes();
                }
            }
        }
    }

    fn try_next(&mut self) -> io::Result<Option<M>> {
        // Input first: crossterm may hold parsed events from an earlier
        // read, and a key is what latency is about; but never more than
        // `INPUT_RUN` in a row while the channel waits.
        let (input, error, terminal) = (self.input, self.error, self.terminal);
        let rx = &self.rx;
        let closed = &mut self.closed;
        next_fairly(
            &mut self.run,
            || {
                if !terminal {
                    return Ok(None);
                }
                // Never into crossterm on a hung-up terminal: it would
                // spin there (module docs).
                if terminal_hung_up() {
                    return Ok(Some(error(hung_up_error())));
                }
                match ct::poll(Duration::ZERO) {
                    Ok(true) => Ok(Some(match ct::read() {
                        Ok(event) => input(event, Instant::now()),
                        Err(e) => error(e),
                    })),
                    Ok(false) => Ok(None),
                    Err(e) => Ok(Some(error(e))),
                }
            },
            || match rx.try_recv() {
                Ok(m) => Some(m),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    *closed = true;
                    None
                }
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// A deadline ends the wait with `Timeout`; a message before it wins;
    /// no sender: `Closed` (the editor's deadline, auto-completion).
    #[test]
    fn a_threaded_wait_stops_at_its_deadline() {
        let (tx, rx) = mpsc::channel::<u8>();
        let mut source = Threaded { rx };
        let start = Instant::now();
        let until = start + Duration::from_millis(30);
        assert!(matches!(source.wait(Some(until)).unwrap(), Waited::Timeout));
        assert!(start.elapsed() >= Duration::from_millis(30));
        // Already passed: at once.
        assert!(matches!(source.wait(Some(start)).unwrap(), Waited::Timeout));
        tx.send(7).unwrap();
        let far = Instant::now() + Duration::from_secs(60);
        assert!(matches!(source.wait(Some(far)).unwrap(), Waited::Msg(7)));
        drop(tx);
        assert!(matches!(source.wait(None).unwrap(), Waited::Closed));
    }

    /// Stage 7c review R5: with a terminal that never stops being
    /// readable, a queued channel message (a signal, a save or search
    /// result) is still taken within `INPUT_RUN + 1` calls, and input is
    /// taken again right after it.
    #[test]
    fn endless_input_does_not_starve_the_channel() {
        let mut run = 0;
        let mut queued = Some("signal");
        let mut taken = Vec::new();
        for _ in 0..(INPUT_RUN as usize + 2) {
            let next = next_fairly(&mut run, || Ok(Some("key")), || queued.take()).unwrap();
            taken.push(next.unwrap());
        }
        let at = taken.iter().position(|&m| m == "signal");
        assert!(at.is_some(), "{taken:?}");
        assert!(at.unwrap() <= INPUT_RUN as usize, "{taken:?}");
        assert_eq!(taken[at.unwrap() + 1], "key");
        // Without input, the channel is taken at once.
        let mut run = 0;
        let next = next_fairly(&mut run, || Ok(None::<&str>), || Some("done")).unwrap();
        assert_eq!(next, Some("done"));
    }

    /// Owner audit: with every sender and waker gone, the wake pipe reads
    /// as hung up at once and `try_recv().ok()` hid the disconnection, so
    /// `wait` spun at full CPU instead of returning `Closed` as
    /// `Threaded` does.
    #[test]
    fn review_a_closed_channel_ends_the_wait() {
        let (tx, rx) = mpsc::channel::<u8>();
        let (mut source, waker) = Polled::without_terminal(rx).unwrap();
        tx.send(5).unwrap();
        drop(tx);
        drop(waker);
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let first = source.wait(None).map(|w| matches!(w, Waited::Msg(5)));
            let then = source.wait(None).map(|w| matches!(w, Waited::Closed));
            let _ = done_tx.send((first.unwrap_or(false), then.unwrap_or(false)));
        });
        assert_eq!(
            done_rx.recv_timeout(Duration::from_secs(5)),
            Ok((true, true)),
            "the queued message, then Closed"
        );
    }

    #[test]
    fn a_waker_wakes_and_never_blocks() {
        let (tx, rx) = mpsc::channel::<u8>();
        let (source, waker) = Polled::new(rx, |_, _| 0, |_| 0).unwrap();
        // Far more wakes than the pipe holds: none blocks.
        for _ in 0..100_000 {
            waker.wake();
        }
        let mut fds = [PollFd::new(&source.wake_read, PollFlags::IN)];
        assert_eq!(
            poll(&mut fds, Some(&rustix::event::Timespec::default())).unwrap(),
            1
        );
        source.drain_wakes();
        let mut fds = [PollFd::new(&source.wake_read, PollFlags::IN)];
        assert_eq!(
            poll(&mut fds, Some(&rustix::event::Timespec::default())).unwrap(),
            0
        );
        tx.send(7).unwrap();
        assert_eq!(source.rx.try_recv(), Ok(7));
    }
}
