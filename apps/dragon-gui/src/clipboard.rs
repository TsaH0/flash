//! Reading the system clipboard for the GUI (`"+p`, `space p`,
//! `Ctrl+Shift+V`). The read runs on a thread of its own and is waited
//! for at most [`READ_TIMEOUT`]: the application holding the clipboard
//! sends the text, and one that never answers must not freeze the window.
//! Writing stays on the backend's own `arboard::Clipboard`, which keeps
//! serving what it set.

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use dragon_core::ClipboardReader;

/// How long a read waits for the clipboard's owner to send its text.
pub const READ_TIMEOUT: Duration = Duration::from_millis(500);

type Reply = mpsc::Sender<Result<String, String>>;

/// A reader backed by the system clipboard (`arboard`).
pub fn system() -> ClipboardReader {
    reader(
        || match arboard::Clipboard::new() {
            Ok(mut cb) => Box::new(move || match cb.get_text() {
                Ok(text) => Ok(text),
                // Nothing there, or nothing as text: an empty register.
                Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
                Err(e) => Err(format!("reading the system clipboard: {e}")),
            }) as Box<dyn FnMut() -> Result<String, String>>,
            Err(e) => {
                let e = format!("the system clipboard is not available: {e}");
                Box::new(move || Err(e.clone()))
            }
        },
        READ_TIMEOUT,
    )
}

/// A reader that runs `get` (made on the worker thread by `make`, as
/// `arboard`'s clipboard is made where it is used) and waits `timeout`
/// for each answer. A read that times out keeps the thread until the
/// owner answers; reads made meanwhile time out too, and those still
/// waiting then are answered together by one read.
pub fn reader<M, G>(make: M, timeout: Duration) -> ClipboardReader
where
    M: FnOnce() -> Box<G> + Send + 'static,
    G: FnMut() -> Result<String, String> + ?Sized,
{
    let (tx, rx) = mpsc::channel::<Reply>();
    let spawned = thread::Builder::new()
        .name("dragon-clipboard".into())
        .spawn(move || {
            let mut get = make();
            // Ends when the editor drops the reader (its sender).
            while let Ok(first) = rx.recv() {
                // Reads that queued meanwhile (behind one that timed out)
                // share one read: each could stall as long again.
                let waiting: Vec<Reply> = std::iter::once(first).chain(rx.try_iter()).collect();
                let answer = get();
                for reply in waiting {
                    let _ = reply.send(answer.clone());
                }
            }
        });
    if let Err(e) = spawned {
        let e = format!("the system clipboard is not available: {e}");
        return Arc::new(move || Err(e.clone()));
    }
    Arc::new(move || {
        let (reply, answer) = mpsc::channel();
        tx.send(reply)
            .map_err(|_| "the system clipboard reader stopped".to_owned())?;
        answer.recv_timeout(timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => format!(
                "the system clipboard did not answer within {} ms",
                timeout.as_millis()
            ),
            mpsc::RecvTimeoutError::Disconnected => {
                "the system clipboard reader stopped".to_owned()
            }
        })?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn answers_come_back() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let read = reader(
            move || {
                Box::new(move || {
                    let n = seen.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        Ok("text".to_owned())
                    } else {
                        Err("no".to_owned())
                    }
                })
            },
            Duration::from_secs(5),
        );
        assert_eq!(read(), Ok("text".to_owned()));
        assert_eq!(read(), Err("no".to_owned()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// An owner that never answers costs one timeout, not a frozen window.
    #[test]
    fn a_stuck_clipboard_times_out() {
        let (release, wait) = mpsc::channel::<()>();
        let read = reader(
            move || {
                Box::new(move || {
                    let _ = wait.recv();
                    Ok("late".to_owned())
                })
            },
            Duration::from_millis(50),
        );
        let started = std::time::Instant::now();
        assert_eq!(
            read(),
            Err("the system clipboard did not answer within 50 ms".to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        release.send(()).unwrap();
    }

    /// Reads that queued behind a stuck one are answered together by one
    /// read once it returns, not one clipboard read each.
    #[test]
    fn reads_queued_behind_a_stuck_one_share_one_read() {
        let (release, wait) = mpsc::channel::<()>();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let read = reader(
            move || {
                Box::new(move || {
                    // Only the first blocks: then `release` is gone.
                    let _ = wait.recv();
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok("text".to_owned())
                })
            },
            Duration::from_millis(20),
        );
        for _ in 0..4 {
            assert!(read().is_err(), "stuck: each read times out");
        }
        drop(release);
        let answered = (0..100).any(|_| read().is_ok());
        assert!(answered, "reads work again once the owner answers");
        assert!(
            calls.load(Ordering::SeqCst) <= 3,
            "the stuck read, one for those queued, maybe one more: {}",
            calls.load(Ordering::SeqCst)
        );
    }
}
