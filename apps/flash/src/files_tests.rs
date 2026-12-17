//! The plugin file worker.

use std::fs;
use std::path::{Path, PathBuf};

use flash_core::FsOp;
use flash_core::fsjob::{EntryKind, FsJob, FsOpKind, FsResult, decode_path, encode_path};

use super::*;

/// A temporary directory, its canonical path.
fn tmp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

fn job(op: FsOpKind, grants: &[(FsOp, &Path)], trash: &Path) -> FsJob {
    FsJob {
        op,
        grants: grants.iter().map(|&(o, p)| (o, p.to_owned())).collect(),
        plugin: "explorer".into(),
        trash: trash.to_owned(),
    }
}

/// Every grant on `root`.
fn all(root: &Path) -> Vec<(FsOp, &Path)> {
    vec![(FsOp::Read, root), (FsOp::Write, root), (FsOp::Trash, root)]
}

fn ok(result: FsResult) {
    assert_eq!(result, FsResult::Done);
}

fn err(result: FsResult) -> String {
    match result {
        FsResult::Err(e) => e,
        other => panic!("expected an error, got {other:?}"),
    }
}

#[test]
fn paths_outside_a_grant_are_refused() {
    let (_d, t) = tmp();
    fs::create_dir_all(t.join("a")).unwrap();
    fs::create_dir_all(t.join("b")).unwrap();
    std::os::unix::fs::symlink(t.join("b"), t.join("a/link")).unwrap();
    let a = t.join("a");
    let grants = [(FsOp::Write, a.as_path())];
    let write = |p: PathBuf| {
        run(&job(
            FsOpKind::Write {
                path: p,
                text: "x".into(),
            },
            &grants,
            &t,
        ))
    };
    ok(write(t.join("a/x")));
    for bad in [t.join("b/x"), t.join("a/../b/x"), t.join("a/link/x")] {
        let e = err(write(bad.clone()));
        assert!(
            e.starts_with(&format!("plugin explorer may not write {}", bad.display())),
            "{e}"
        );
        assert!(e.ends_with("to [plugins.explorer] allow"), "{e}");
        assert!(e.contains("add \"fs.write:"), "{e}");
    }
    assert!(!t.join("b/x").exists());
    // A read grant is not a write grant.
    let e = err(run(&job(
        FsOpKind::Mkdir(t.join("a/new")),
        &[(FsOp::Read, a.as_path())],
        &t,
    )));
    assert!(e.contains("may not write"), "{e}");
    // A link as the last part: reading through it is checked at its
    // target; trashing acts on the link itself.
    std::os::unix::fs::symlink(t.join("b"), t.join("a/out")).unwrap();
    let e = err(run(&job(
        FsOpKind::List {
            dir: t.join("a/out"),
            hidden: false,
        },
        &[(FsOp::Read, a.as_path())],
        &t,
    )));
    assert!(e.contains("may not read"), "{e}");
    let e = err(run(&job(FsOpKind::Stat("relative".into()), &all(&t), &t)));
    assert!(e.contains("not an absolute path"), "{e}");
}

#[test]
fn each_operation_does_what_it_says() {
    let (_d, t) = tmp();
    let trash = t.join("data/Trash");
    let g = all(&t);
    let r = |op| run(&job(op, &g, &trash));
    ok(r(FsOpKind::Mkdir(t.join("a/b"))));
    assert!(t.join("a/b").is_dir(), "parents too");
    ok(r(FsOpKind::Create(t.join("f"))));
    assert!(err(r(FsOpKind::Create(t.join("f")))).contains("exists"));
    ok(r(FsOpKind::Write {
        path: t.join("f"),
        text: "x".into(),
    }));
    assert_eq!(fs::read_to_string(t.join("f")).unwrap(), "x");
    let leftovers: Vec<_> = fs::read_dir(&t)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains("flash-tmp"))
        .collect();
    assert!(leftovers.is_empty(), "no temporary file left");
    assert_eq!(
        r(FsOpKind::Read {
            path: t.join("f"),
            max: 10
        }),
        FsResult::Text("x".into())
    );
    fs::write(t.join("bin"), b"a\0b").unwrap();
    assert_eq!(
        r(FsOpKind::Read {
            path: t.join("bin"),
            max: 10
        }),
        FsResult::Binary
    );
    assert_eq!(
        r(FsOpKind::Read {
            path: t.join("bin"),
            max: 2
        }),
        FsResult::TooLarge
    );
    ok(r(FsOpKind::Rename {
        from: t.join("f"),
        to: t.join("g"),
        overwrite: false,
    }));
    fs::write(t.join("h"), "h").unwrap();
    assert!(
        err(r(FsOpKind::Rename {
            from: t.join("h"),
            to: t.join("g"),
            overwrite: false,
        }))
        .contains("exists")
    );
    ok(r(FsOpKind::Rename {
        from: t.join("h"),
        to: t.join("g"),
        overwrite: true,
    }));
    assert_eq!(fs::read_to_string(t.join("g")).unwrap(), "h");
    fs::write(t.join("a/b/leaf"), "leaf").unwrap();
    ok(r(FsOpKind::Copy {
        from: t.join("a"),
        to: t.join("c"),
        overwrite: false,
    }));
    assert_eq!(fs::read_to_string(t.join("c/b/leaf")).unwrap(), "leaf");
    ok(r(FsOpKind::Trash(t.join("g"))));
    assert!(!t.join("g").exists());
    assert_eq!(fs::read_to_string(trash.join("files/g")).unwrap(), "h");
    let info = fs::read_to_string(trash.join("info/g.trashinfo")).unwrap();
    assert!(info.starts_with("[Trash Info]\nPath="), "{info}");
    assert!(
        info.contains(&format!("Path={}/g\n", t.display())),
        "{info}"
    );
    assert!(info.contains("DeletionDate=2"), "{info}");
    // A second `g` gets another name.
    fs::write(t.join("g"), "again").unwrap();
    ok(r(FsOpKind::Trash(t.join("g"))));
    assert_eq!(
        fs::read_to_string(trash.join("files/g.1")).unwrap(),
        "again"
    );
    assert!(
        err(r(FsOpKind::Remove {
            path: t.join("c"),
            recursive: false
        }))
        .contains(&t.join("c").display().to_string())
    );
    ok(r(FsOpKind::Remove {
        path: t.join("c"),
        recursive: true,
    }));
    assert!(!t.join("c").exists());
    match r(FsOpKind::Stat(t.join("a"))) {
        FsResult::Stat(Some(e)) => assert_eq!((e.name.as_str(), e.kind), ("a", EntryKind::Dir)),
        other => panic!("{other:?}"),
    }
    assert_eq!(r(FsOpKind::Stat(t.join("none"))), FsResult::Stat(None));
}

#[test]
fn list_is_capped_and_sorted() {
    let (_d, t) = tmp();
    let g = all(&t);
    for name in ["b", "A", "c"] {
        fs::write(t.join(name), "").unwrap();
    }
    fs::create_dir(t.join("z")).unwrap();
    fs::write(t.join(".hidden"), "").unwrap();
    let names = |hidden| match run(&job(
        FsOpKind::List {
            dir: t.clone(),
            hidden,
        },
        &g,
        &t,
    )) {
        FsResult::Entries { entries, truncated } => {
            assert!(!truncated);
            entries.into_iter().map(|e| e.name).collect::<Vec<_>>()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(names(false), ["z", "A", "b", "c"], "directories first");
    assert!(names(true).contains(&".hidden".to_owned()));
    let big = t.join("big");
    fs::create_dir(&big).unwrap();
    for i in 0..flash_core::fsjob::MAX_LIST + 5 {
        fs::File::create(big.join(i.to_string())).unwrap();
    }
    match run(&job(
        FsOpKind::List {
            dir: big,
            hidden: false,
        },
        &g,
        &t,
    )) {
        FsResult::Entries { entries, truncated } => {
            assert_eq!(entries.len(), flash_core::fsjob::MAX_LIST);
            assert!(truncated);
        }
        other => panic!("{other:?}"),
    }
}

/// Review Focus 1: a name that is not UTF-8 is listed lossily and acted
/// on exactly, never through its lossy spelling.
#[test]
fn a_non_utf8_name_is_listed_and_acted_on_exactly() {
    use std::os::unix::ffi::OsStrExt;
    let (_d, t) = tmp();
    let g = all(&t);
    let raw = t.join(std::ffi::OsStr::from_bytes(b"a\xff"));
    fs::write(&raw, "raw").unwrap();
    let lossy = t.join("a\u{fffd}");
    fs::write(&lossy, "lossy").unwrap();
    let FsResult::Entries { entries, .. } = run(&job(
        FsOpKind::List {
            dir: t.clone(),
            hidden: false,
        },
        &g,
        &t,
    )) else {
        panic!()
    };
    let exact = entries.iter().find(|e| e.raw == b"a\xff").expect("listed");
    assert_eq!(exact.name, "a\u{fffd}");
    let path = encode_path(&exact.path);
    assert!(path.starts_with(flash_core::fsjob::RAW), "{path:?}");
    let trash = t.join("trash");
    ok(run(&job(
        FsOpKind::Trash(decode_path(&path).unwrap()),
        &g,
        &trash,
    )));
    assert!(!raw.exists(), "that exact file went");
    assert_eq!(
        fs::read_to_string(&lossy).unwrap(),
        "lossy",
        "its look-alike stays"
    );
}

/// Review Focus 5: `y` on `a/`, `p` inside `a/b/`.
#[test]
fn copying_a_directory_into_itself_is_refused() {
    let (_d, t) = tmp();
    fs::create_dir_all(t.join("a/b")).unwrap();
    let e = err(run(&job(
        FsOpKind::Copy {
            from: t.join("a"),
            to: t.join("a/b/a"),
            overwrite: false,
        },
        &all(&t),
        &t,
    )));
    assert!(e.contains("into itself"), "{e}");
    assert!(!t.join("a/b/a").exists(), "nothing created");
}

/// Regression: opening the destination truncated the source, so a file
/// copied onto itself under another name was emptied.
#[cfg(unix)]
#[test]
fn copying_a_file_onto_itself_is_refused_and_keeps_it() {
    let (_d, t) = tmp();
    let file = t.join("data");
    fs::write(&file, "contents").unwrap();
    fs::hard_link(&file, t.join("hard")).unwrap();
    std::os::unix::fs::symlink(&file, t.join("soft")).unwrap();
    let copy = |from: &str, to: &str| {
        run(&job(
            FsOpKind::Copy {
                from: t.join(from),
                to: t.join(to),
                overwrite: true,
            },
            &all(&t),
            &t,
        ))
    };
    for (from, to) in [
        ("data", "data"),
        ("data", "hard"),
        ("data", "soft"),
        ("soft", "data"),
    ] {
        let e = err(copy(from, to));
        assert!(e.contains("onto itself"), "{from} to {to}: {e}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "contents");
        assert!(fs::symlink_metadata(&file).unwrap().is_file());
    }
}

/// Regression: a file inside a copied directory that is already the
/// destination's (a hard link) was emptied.
#[cfg(unix)]
#[test]
fn copying_a_directory_over_links_to_its_own_files_keeps_them() {
    let (_d, t) = tmp();
    fs::create_dir_all(t.join("a")).unwrap();
    fs::create_dir_all(t.join("b")).unwrap();
    fs::write(t.join("a/data"), "contents").unwrap();
    fs::hard_link(t.join("a/data"), t.join("b/data")).unwrap();
    let e = err(run(&job(
        FsOpKind::Copy {
            from: t.join("a"),
            to: t.join("b"),
            overwrite: true,
        },
        &all(&t),
        &t,
    )));
    assert!(e.contains("onto itself"), "{e}");
    assert_eq!(fs::read_to_string(t.join("a/data")).unwrap(), "contents");
}

/// A link copied over the file it points to would leave only a link to
/// itself; over a link like it, it is replaced.
#[cfg(unix)]
#[test]
fn copying_a_directory_of_links_keeps_the_files_they_point_to() {
    let (_d, t) = tmp();
    fs::create_dir_all(t.join("a")).unwrap();
    fs::create_dir_all(t.join("b")).unwrap();
    fs::write(t.join("b/data"), "contents").unwrap();
    std::os::unix::fs::symlink(t.join("b/data"), t.join("a/data")).unwrap();
    let copy = |to: &str| {
        run(&job(
            FsOpKind::Copy {
                from: t.join("a"),
                to: t.join(to),
                overwrite: true,
            },
            &all(&t),
            &t,
        ))
    };
    let e = err(copy("b"));
    assert!(e.contains("onto itself"), "{e}");
    assert!(fs::symlink_metadata(t.join("b/data")).unwrap().is_file());
    assert_eq!(fs::read_to_string(t.join("b/data")).unwrap(), "contents");
    ok(copy("c"));
    ok(copy("c"));
    assert_eq!(fs::read_to_string(t.join("c/data")).unwrap(), "contents");
}

#[cfg(unix)]
#[test]
fn copying_a_directory_into_itself_through_a_link_is_refused() {
    let (_d, t) = tmp();
    fs::create_dir_all(t.join("a")).unwrap();
    std::os::unix::fs::symlink(t.join("a"), t.join("link")).unwrap();
    let e = err(run(&job(
        FsOpKind::Copy {
            from: t.join("a"),
            to: t.join("link/copy"),
            overwrite: false,
        },
        &all(&t),
        &t,
    )));
    assert!(e.contains("into itself"), "{e}");
    assert!(!t.join("a/copy").exists(), "nothing created");
}

#[cfg(unix)]
#[test]
fn copying_a_directory_onto_a_link_to_its_own_child_is_refused() {
    let (_d, t) = tmp();
    let child = t.join("a/child");
    fs::create_dir_all(&child).unwrap();
    let link = t.join("link");
    std::os::unix::fs::symlink(&child, &link).unwrap();
    for overwrite in [false, true] {
        let e = err(run(&job(
            FsOpKind::Copy {
                from: t.join("a"),
                to: link.clone(),
                overwrite,
            },
            &all(&t),
            &t,
        )));
        assert!(e.contains("into itself"), "{e}");
        assert!(!child.join("child").exists(), "nothing created");
    }
}

#[cfg(unix)]
#[test]
fn copying_a_dangling_symlink_onto_itself_is_refused() {
    let (_d, t) = tmp();
    let link = t.join("link");
    let target = Path::new("missing");
    std::os::unix::fs::symlink(target, &link).unwrap();
    let e = err(run(&job(
        FsOpKind::Copy {
            from: link.clone(),
            to: link.clone(),
            overwrite: true,
        },
        &all(&t),
        &t,
    )));
    assert!(e.contains("onto itself"), "{e}");
    assert_eq!(fs::read_link(link).unwrap(), target);
}

#[test]
fn the_worker_delivers_in_order() {
    let (_d, t) = tmp();
    let (tx, rx) = std::sync::mpsc::channel();
    let files = Files::spawn(move |done| tx.send(done).is_ok()).unwrap();
    let owner = flash_core::Owner::BUILTIN;
    for (i, name) in ["x", "y"].into_iter().enumerate() {
        files
            .submit(
                owner,
                i as u64,
                job(FsOpKind::Create(t.join(name)), &all(&t), &t),
            )
            .unwrap();
    }
    let got: Vec<(u64, FsResult)> = (0..2)
        .map(|_| {
            let d = rx.recv().unwrap();
            (d.ticket, d.result)
        })
        .collect();
    assert_eq!(got, [(0, FsResult::Done), (1, FsResult::Done)]);
}
