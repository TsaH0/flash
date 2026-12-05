//! Plugin file watches (Stage 13d D3): one thread owns an inotify
//! descriptor and a wake pipe and `poll`s both. Watches are added and
//! removed through a queue and the pipe; every event read in one go is
//! grouped per watch and sent as one batch (so an editor's atomic save,
//! a create and a rename, is one call of the plugin's function).
//!
//! A file is watched through its directory, filtered to its name: a
//! save that renames a new file over it is seen, which a watch on the
//! file itself would lose. A directory watch sees its entries, not
//! deeper. Several watches of one directory share its kernel watch.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use dragon_core::Owner;
use dragon_core::fsjob::{WatchEvent, WatchKind, encode_path};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};

enum Cmd {
    Add {
        owner: Owner,
        id: u64,
        dir: PathBuf,
        name: Option<OsString>,
    },
    Remove(u64),
    RemoveOwner(Owner),
    Stop,
}

/// One watch on a kernel watch's directory.
struct Entry {
    owner: Owner,
    id: u64,
    /// Only this name in the directory (a file watch).
    name: Option<OsString>,
}

type Deliver = Box<dyn FnMut(Owner, u64, Vec<WatchEvent>) -> bool + Send>;

/// The watch thread.
pub struct Watcher {
    cmds: Arc<Mutex<Vec<Cmd>>>,
    wake: OwnedFd,
    thread: Option<thread::JoinHandle<()>>,
}

impl Watcher {
    /// Starts the thread; batches go to `deliver` (false: stop).
    pub fn spawn(
        deliver: impl FnMut(Owner, u64, Vec<WatchEvent>) -> bool + Send + 'static,
    ) -> io::Result<Watcher> {
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let (wake_read, wake) = rustix::pipe::pipe_with(
            rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK,
        )?;
        let cmds = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::clone(&cmds);
        let deliver: Deliver = Box::new(deliver);
        let thread = thread::Builder::new()
            .name("dragon-watch".to_owned())
            .spawn(move || run(fd, wake_read, queue, deliver))?;
        Ok(Watcher {
            cmds,
            wake,
            thread: Some(thread),
        })
    }

    fn send(&self, cmd: Cmd) {
        if let Ok(mut q) = self.cmds.lock() {
            q.push(cmd);
        }
        let _ = rustix::io::write(&self.wake, &[1]);
    }

    /// Watches `dir` (only its entry `name`, if given) for `owner`'s watch
    /// `id`. A failure comes back as the watch's error event.
    pub fn add(&self, owner: Owner, id: u64, dir: PathBuf, name: Option<OsString>) {
        self.send(Cmd::Add {
            owner,
            id,
            dir,
            name,
        });
    }

    /// Stops watch `id`.
    pub fn remove(&self, id: u64) {
        self.send(Cmd::Remove(id));
    }

    /// Stops every watch of `owner` (it unloaded).
    pub fn remove_owner(&self, owner: Owner) {
        self.send(Cmd::RemoveOwner(owner));
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const MASK: WatchFlags = WatchFlags::CREATE
    .union(WatchFlags::DELETE)
    .union(WatchFlags::MODIFY)
    .union(WatchFlags::CLOSE_WRITE)
    .union(WatchFlags::ATTRIB)
    .union(WatchFlags::MOVED_FROM)
    .union(WatchFlags::MOVED_TO)
    .union(WatchFlags::DELETE_SELF)
    .union(WatchFlags::MOVE_SELF)
    .union(WatchFlags::ONLYDIR);

struct State {
    fd: OwnedFd,
    /// Kernel watch → its directory and the watches on it.
    by_wd: HashMap<i32, (PathBuf, Vec<Entry>)>,
    deliver: Deliver,
    alive: bool,
}

impl State {
    fn send(&mut self, owner: Owner, id: u64, events: Vec<WatchEvent>) {
        if self.alive && !(self.deliver)(owner, id, events) {
            self.alive = false;
        }
    }

    fn add(&mut self, owner: Owner, id: u64, dir: PathBuf, name: Option<OsString>) {
        match inotify::add_watch(&self.fd, &dir, MASK) {
            Ok(wd) => {
                let slot = self
                    .by_wd
                    .entry(wd)
                    .or_insert_with(|| (dir.clone(), Vec::new()));
                slot.1.push(Entry { owner, id, name });
            }
            Err(e) => {
                let shown = encode_path(dir.as_os_str().as_bytes());
                let error = WatchKind::Error(format!("watch {shown}: {}", io::Error::from(e)));
                self.send(
                    owner,
                    id,
                    vec![WatchEvent {
                        path: shown,
                        kind: error,
                    }],
                );
            }
        }
    }

    /// Drops the watches `gone` matches; a kernel watch with none left is
    /// removed.
    fn remove(&mut self, gone: impl Fn(&Entry) -> bool) {
        let mut empty = Vec::new();
        for (wd, (_, entries)) in &mut self.by_wd {
            entries.retain(|e| !gone(e));
            if entries.is_empty() {
                empty.push(*wd);
            }
        }
        for wd in empty {
            self.by_wd.remove(&wd);
            let _ = inotify::remove_watch(&self.fd, wd);
        }
    }

    /// Reads every event waiting and sends one batch per watch.
    fn read(&mut self) {
        let mut buf = [MaybeUninit::<u8>::uninit(); 16 << 10];
        let mut batches: Vec<(Owner, u64, Vec<WatchEvent>)> = Vec::new();
        let push = |batches: &mut Vec<(Owner, u64, Vec<WatchEvent>)>,
                    owner: Owner,
                    id: u64,
                    event: WatchEvent| {
            let at = match batches.iter().position(|(_, i, _)| *i == id) {
                Some(at) => at,
                None => {
                    batches.push((owner, id, Vec::new()));
                    batches.len() - 1
                }
            };
            let list = &mut batches[at].2;
            // A write's several events: one change.
            if list.last() != Some(&event) {
                list.push(event);
            }
        };
        let mut gone_wds = Vec::new();
        let mut reader = inotify::Reader::new(&self.fd, &mut buf);
        // Until the descriptor would block (it is non-blocking).
        while let Ok(event) = reader.next() {
            let flags = event.events();
            if flags.contains(ReadFlags::QUEUE_OVERFLOW) {
                for (dir, entries) in self.by_wd.values() {
                    for e in entries {
                        let path = encode_path(dir.as_os_str().as_bytes());
                        push(
                            &mut batches,
                            e.owner,
                            e.id,
                            WatchEvent {
                                path,
                                kind: WatchKind::Overflow,
                            },
                        );
                    }
                }
                continue;
            }
            let Some((dir, entries)) = self.by_wd.get(&event.wd()) else {
                continue;
            };
            if flags.intersects(ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF | ReadFlags::IGNORED)
            {
                let path = encode_path(dir.as_os_str().as_bytes());
                for e in entries {
                    push(
                        &mut batches,
                        e.owner,
                        e.id,
                        WatchEvent {
                            path: path.clone(),
                            kind: WatchKind::Error(format!("watch {path}: the directory went")),
                        },
                    );
                }
                gone_wds.push((event.wd(), !flags.contains(ReadFlags::IGNORED)));
                continue;
            }
            let Some(name) = event.file_name() else {
                continue;
            };
            let name = std::ffi::OsStr::from_bytes(name.to_bytes());
            let kind = if flags.intersects(ReadFlags::CREATE | ReadFlags::MOVED_TO) {
                WatchKind::Create
            } else if flags.intersects(ReadFlags::DELETE | ReadFlags::MOVED_FROM) {
                WatchKind::Remove
            } else {
                WatchKind::Change
            };
            let path = encode_path(dir.join(name).as_os_str().as_bytes());
            for e in entries {
                if e.name.as_deref().is_none_or(|n| n == name) {
                    push(
                        &mut batches,
                        e.owner,
                        e.id,
                        WatchEvent {
                            path: path.clone(),
                            kind: kind.clone(),
                        },
                    );
                }
            }
        }
        for (wd, remove_kernel) in gone_wds {
            if self.by_wd.remove(&wd).is_some() && remove_kernel {
                let _ = inotify::remove_watch(&self.fd, wd);
            }
        }
        for (owner, id, events) in batches {
            self.send(owner, id, events);
        }
    }
}

fn run(fd: OwnedFd, wake: OwnedFd, cmds: Arc<Mutex<Vec<Cmd>>>, deliver: Deliver) {
    use rustix::event::{PollFd, PollFlags, poll};
    let mut state = State {
        fd,
        by_wd: HashMap::new(),
        deliver,
        alive: true,
    };
    while state.alive {
        let (inotify_ready, wake_ready) = {
            let mut fds = [
                PollFd::new(&state.fd, PollFlags::IN),
                PollFd::new(&wake, PollFlags::IN),
            ];
            if poll(&mut fds, None).is_err() {
                continue;
            }
            (!fds[0].revents().is_empty(), !fds[1].revents().is_empty())
        };
        if wake_ready {
            let mut sink = [0u8; 64];
            while matches!(rustix::io::read(wake.as_fd(), &mut sink), Ok(n) if n > 0) {}
            let queued = cmds
                .lock()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();
            for cmd in queued {
                match cmd {
                    Cmd::Add {
                        owner,
                        id,
                        dir,
                        name,
                    } => state.add(owner, id, dir, name),
                    Cmd::Remove(id) => state.remove(|e| e.id == id),
                    Cmd::RemoveOwner(owner) => state.remove(|e| e.owner == owner),
                    Cmd::Stop => return,
                }
            }
        }
        if inotify_ready {
            state.read();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;
    use std::time::Duration;

    type Got = Arc<Mutex<Vec<(u64, Vec<WatchEvent>)>>>;

    fn state() -> (State, Got) {
        let got: Got = Arc::default();
        let sink = Arc::clone(&got);
        let state = State {
            fd: inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).unwrap(),
            by_wd: HashMap::new(),
            deliver: Box::new(move |_, id, events| {
                sink.lock().unwrap().push((id, events));
                true
            }),
            alive: true,
        };
        (state, got)
    }

    fn kinds(events: &[WatchEvent]) -> Vec<(String, WatchKind)> {
        events
            .iter()
            .map(|e| {
                let name = std::path::Path::new(&e.path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                (name, e.kind.clone())
            })
            .collect()
    }

    #[test]
    fn burst_is_one_batch() {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, got) = state();
        state.add(Owner::BUILTIN, 7, dir.path().to_owned(), None);
        // An editor's atomic save: write a temporary file, rename it over.
        fs::write(dir.path().join("f.tmp"), "x").unwrap();
        fs::rename(dir.path().join("f.tmp"), dir.path().join("f")).unwrap();
        fs::remove_file(dir.path().join("f")).unwrap();
        state.read();
        let got = got.lock().unwrap();
        assert_eq!(got.len(), 1, "one batch: {got:?}");
        let (id, events) = &got[0];
        assert_eq!(*id, 7);
        assert_eq!(
            kinds(events),
            vec![
                ("f.tmp".into(), WatchKind::Create),
                ("f.tmp".into(), WatchKind::Change),
                ("f.tmp".into(), WatchKind::Remove),
                ("f".into(), WatchKind::Create),
                ("f".into(), WatchKind::Remove),
            ]
        );
    }

    #[test]
    fn a_file_watch_sees_only_its_name_and_survives_a_rename_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("palette.lua");
        fs::write(&file, "a").unwrap();
        let (mut state, got) = state();
        state.add(
            Owner::BUILTIN,
            1,
            dir.path().to_owned(),
            Some("palette.lua".into()),
        );
        fs::write(dir.path().join("other"), "x").unwrap();
        fs::write(dir.path().join("p.tmp"), "b").unwrap();
        fs::rename(dir.path().join("p.tmp"), &file).unwrap();
        state.read();
        fs::write(&file, "c").unwrap();
        state.read();
        let got = got.lock().unwrap();
        let all: Vec<_> = got.iter().flat_map(|(_, e)| kinds(e)).collect();
        assert_eq!(
            all,
            vec![
                ("palette.lua".into(), WatchKind::Create),
                ("palette.lua".into(), WatchKind::Change),
            ],
            "only the file's events, the rename over it as a create"
        );
    }

    #[test]
    fn a_missing_directory_is_an_error_and_removal_stops_the_kernel_watch() {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, got) = state();
        state.add(Owner::BUILTIN, 1, dir.path().join("nope"), None);
        assert!(matches!(
            &got.lock().unwrap()[0].1[0].kind,
            WatchKind::Error(why) if why.contains("nope")
        ));
        state.add(Owner::BUILTIN, 2, dir.path().to_owned(), None);
        state.add(Owner::BUILTIN, 3, dir.path().to_owned(), None);
        assert_eq!(state.by_wd.len(), 1, "one kernel watch for one directory");
        state.remove(|e| e.id == 2);
        assert_eq!(state.by_wd.len(), 1);
        state.remove(|e| e.id == 3);
        assert!(state.by_wd.is_empty());
    }

    #[test]
    fn the_thread_delivers_and_stops_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::spawn(move |_, id, events| tx.send((id, events)).is_ok()).unwrap();
        watcher.add(Owner::BUILTIN, 5, dir.path().to_owned(), None);
        // The add is applied before the write is seen only after the wake;
        // retry until it is.
        let mut seen = None;
        for _ in 0..50 {
            fs::write(dir.path().join("x"), "1").unwrap();
            if let Ok(got) = rx.recv_timeout(Duration::from_millis(100)) {
                seen = Some(got);
                break;
            }
        }
        let (id, events) = seen.expect("an event");
        assert_eq!(id, 5);
        assert!(events.iter().any(|e| e.path.ends_with("/x")));
        watcher.remove(5);
        std::thread::sleep(Duration::from_millis(100));
        while rx.try_recv().is_ok() {}
        fs::write(dir.path().join("y"), "1").unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "removed: no more"
        );
        drop(watcher);
    }
}
