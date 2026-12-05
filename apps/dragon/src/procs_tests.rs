//! Stage 13b T1: plugin programs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dragon_core::procjob::{DEFAULT_OUTPUT, RunJob};
use dragon_core::{Editor, Owner, Text};

use super::*;
use crate::files::Places;

/// An editor whose plugin `p` (from `/cfg/p.luau`) has `allow`.
fn granted(allow: &[&str]) -> (Editor, Owner) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(""), None);
    ed.open_view(doc).unwrap();
    let list: Vec<String> = allow.iter().map(|a| format!("{a:?}")).collect();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [{}]\n",
            list.join(", ")
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let p = ed.new_owner("p").unwrap();
    ed.set_plugin_source(p, "/cfg/p.luau");
    (ed, p)
}

fn places(dir: &Path) -> Places {
    Places {
        home: dir.to_owned(),
        start: dir.to_owned(),
        trash: dir.join("trash"),
    }
}

fn job(cmd: &[&str]) -> RunJob {
    RunJob {
        cmd: cmd.iter().map(|s| (*s).to_owned()).collect(),
        cwd: None,
        stdin: None,
        timeout: Duration::from_secs(10),
        max_output: DEFAULT_OUTPUT,
    }
}

fn tmp() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = std::fs::canonicalize(d.path()).unwrap();
    (d, p)
}

#[test]
fn a_program_runs_only_through_its_grant() {
    let (_d, t) = tmp();
    let read = format!("fs.read:{}", t.display());
    let (ed, p) = granted(&["run:sh", &read]);
    let pl = places(&t);
    let mut which = HashMap::new();
    let ok = check(&ed, p, job(&["sh", "-c", "echo hi"]), &pl, &mut which).unwrap();
    let out = run_now(&ok, |_| {}).unwrap();
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "hi\n"));
    // Not granted: a refusal naming the line to add.
    let e = check(&ed, p, job(&["ls"]), &pl, &mut which).unwrap_err();
    assert_eq!(
        e,
        "plugin p may not run ls: add \"run:ls\" to [plugins.p] allow"
    );
    // The absolute path of a granted name is the same program.
    let sh = find_on_path("sh").unwrap();
    assert!(
        check(
            &ed,
            p,
            job(&[sh.to_str().unwrap(), "-c", "true"]),
            &pl,
            &mut which
        )
        .is_ok()
    );
    // Any other absolute path is not; nor a relative path.
    assert!(
        check(&ed, p, job(&["/bin/true"]), &pl, &mut which).is_err()
            || sh == Path::new("/bin/true")
    );
    assert!(
        check(&ed, p, job(&["./sh"]), &pl, &mut which)
            .unwrap_err()
            .contains("absolute")
    );
    assert!(
        check(&ed, p, job(&[]), &pl, &mut which)
            .unwrap_err()
            .contains("empty")
    );
    // An absolute grant.
    let abs = format!("run:{}", sh.display());
    let (ed2, p2) = granted(&[&abs, &read]);
    assert!(
        check(
            &ed2,
            p2,
            job(&[sh.to_str().unwrap(), "-c", "true"]),
            &pl,
            &mut which
        )
        .is_ok()
    );
    assert!(
        check(&ed2, p2, job(&["sh"]), &pl, &mut which).is_err(),
        "the name is not granted"
    );
}

#[test]
fn the_working_directory_needs_a_read_grant() {
    let (_d, t) = tmp();
    std::fs::create_dir_all(t.join("in")).unwrap();
    std::fs::create_dir_all(t.join("out")).unwrap();
    let read = format!("fs.read:{}/in", t.display());
    let (ed, p) = granted(&["run:sh", &read]);
    let pl = places(&t.join("in"));
    let mut which = HashMap::new();
    let mut j = job(&["sh", "-c", "pwd"]);
    let ok = check(&ed, p, j.clone(), &pl, &mut which).unwrap();
    assert_eq!(
        run_now(&ok, |_| {}).unwrap().stdout.trim(),
        t.join("in").display().to_string()
    );
    j.cwd = Some(t.join("out"));
    let e = check(&ed, p, j, &pl, &mut which).unwrap_err();
    assert!(
        e.contains("may not run in") && e.contains("fs.read:"),
        "{e}"
    );
}

#[test]
fn stdin_output_caps_and_the_exit() {
    let (_d, t) = tmp();
    let read = format!("fs.read:{}", t.display());
    let (ed, p) = granted(&["run:sh", &read]);
    let pl = places(&t);
    let mut which = HashMap::new();
    let mut j = job(&["sh", "-c", "tr a-z A-Z; echo oops >&2; exit 3"]);
    j.stdin = Some("hello".into());
    let out = run_now(&check(&ed, p, j, &pl, &mut which).unwrap(), |_| {}).unwrap();
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(3), "HELLO", "oops\n")
    );
    let mut j = job(&["sh", "-c", "yes | head -c 100000"]);
    j.max_output = 1000;
    let out = run_now(&check(&ed, p, j, &pl, &mut which).unwrap(), |_| {}).unwrap();
    assert_eq!(out.stdout.len(), 1000);
    assert!(out.truncated && !out.timed_out);
}

#[test]
fn the_timeout_kills_the_whole_group() {
    let (_d, t) = tmp();
    let read = format!("fs.read:{}", t.display());
    let (ed, p) = granted(&["run:sh", &read]);
    let pl = places(&t);
    let mut which = HashMap::new();
    // A grandchild holding the pipe, and the program waiting on it.
    let mut j = job(&["sh", "-c", "sleep 30 & sleep 30"]);
    j.timeout = Duration::from_millis(200);
    let start = Instant::now();
    let out = run_now(&check(&ed, p, j, &pl, &mut which).unwrap(), |_| {}).unwrap();
    assert!(out.timed_out);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    // A program that exits leaving a child on the pipe: killed at the
    // deadline too.
    let mut j = job(&["sh", "-c", "sleep 30 & echo started"]);
    j.timeout = Duration::from_millis(300);
    let start = Instant::now();
    let out = run_now(&check(&ed, p, j, &pl, &mut which).unwrap(), |_| {}).unwrap();
    assert_eq!(out.stdout, "started\n");
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn unloading_kills_the_runs_and_caps_hold() {
    let (_d, t) = tmp();
    let read = format!("fs.read:{}", t.display());
    let (ed, p) = granted(&["run:sh", &read]);
    let pl = places(&t);
    let mut which = HashMap::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let procs = Procs::new(move |done| tx.send(done).is_ok());
    for i in 0..MAX_PER_PLUGIN {
        let run = check(&ed, p, job(&["sh", "-c", "sleep 30"]), &pl, &mut which).unwrap();
        procs.submit(p, i as u64, run).unwrap();
    }
    let run = check(&ed, p, job(&["sh", "-c", "true"]), &pl, &mut which).unwrap();
    let refused = procs.submit(p, 99, run).unwrap_err().unwrap_err();
    assert!(refused.contains("at most 8"), "{refused}");
    let start = Instant::now();
    while procs.running(p) < MAX_PER_PLUGIN {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    procs.kill_owner(p);
    for _ in 0..MAX_PER_PLUGIN {
        let done = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("killed, so answered");
        let dragon_core::IoAnswer::Run(result) = done.answer else {
            panic!("{:?}", done.answer)
        };
        assert_eq!(result.unwrap().signal, Some(9));
    }
}

#[test]
fn chunks_are_cut_on_utf8_boundaries() {
    let mut pending = "aé".as_bytes()[..2].to_vec();
    assert_eq!(take_utf8(&mut pending), "a");
    assert_eq!(pending, [0xc3]);
    pending.push(0xa9);
    assert_eq!(take_utf8(&mut pending), "é");
    assert!(pending.is_empty());
    let mut bad = vec![b'x', 0xff, b'y'];
    assert_eq!(take_utf8(&mut bad), "x\u{fffd}y");
}

#[test]
fn a_run_directory_grant_covers_the_programs_under_it() {
    let (_d, t) = tmp();
    std::fs::create_dir_all(t.join("problems/a")).unwrap();
    let bin = t.join("problems/a/main");
    std::fs::write(&bin, "#!/bin/sh\necho ran\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let other = t.join("other");
    std::fs::copy(&bin, &other).unwrap();
    let read = format!("fs.read:{}", t.display());
    let (ed, p) = granted(&["run:./problems/", &read]);
    let pl = places(&t);
    let mut which = HashMap::new();
    let run = check(&ed, p, job(&[bin.to_str().unwrap()]), &pl, &mut which).unwrap();
    let out = run_now(&run, |_| {}).unwrap();
    assert_eq!(out.stdout, "ran\n");
    assert!(out.ms < 10_000);
    assert!(check(&ed, p, job(&[other.to_str().unwrap()]), &pl, &mut which).is_err());
}
