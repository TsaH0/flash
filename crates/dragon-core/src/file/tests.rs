//! Loading and saving in temp directories (PLAN Stage 6 tests).

use std::fs;
use std::io::{self, Cursor};
use std::path::Path;

use tempfile::TempDir;

use super::save::save_with;
use super::*;

fn dir() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn round_trip(bytes: &[u8]) {
    let d = dir();
    let p = d.path().join("f");
    fs::write(&p, bytes).unwrap();
    let loaded = load(&p).unwrap();
    assert_eq!(loaded.disk.size, bytes.len() as u64);
    let out = d.path().join("g");
    let saved = save(&out, &loaded.text, loaded.bom, None, false).unwrap();
    assert_eq!(fs::read(&out).unwrap(), bytes, "{bytes:?}");
    assert_eq!(saved.disk.hash, loaded.disk.hash);
    assert_eq!(saved.disk.size, loaded.disk.size);
}

#[test]
fn round_trips_are_byte_identical() {
    for bytes in [
        &b""[..],
        b"a",
        b"one\ntwo\n",
        b"one\r\ntwo\r\n",
        b"mixed\r\nends\nhere\r",
        b"no final newline",
        b"\xEF\xBB\xBFwith bom\r\n",
        b"\xEF\xBB\xBF",
        "h\u{e9}llo \u{1F468}\u{200D}\u{1F469} \u{8001}\u{864E}\n".as_bytes(),
    ] {
        round_trip(bytes);
    }
    // Large enough to span many reads and rope leaves.
    let big: Vec<u8> = "line \u{e9}\u{1F600}\r\n".repeat(20_000).into_bytes();
    round_trip(&big);
}

#[test]
fn load_strips_the_bom_and_detects_line_endings() {
    let loaded = load_from(Cursor::new(b"\xEF\xBB\xBFa\r\nb\r\nc\n"), 2).unwrap();
    assert!(loaded.bom);
    assert_eq!(loaded.text.to_string(), "a\r\nb\r\nc\n");
    assert_eq!(loaded.line_ending, LineEnding::Crlf);
    assert_eq!(loaded.disk.size, 11);
    let loaded = load_from(Cursor::new(b"a\nb\r\n"), 1).unwrap();
    assert!(!loaded.bom);
    assert_eq!(loaded.line_ending, LineEnding::Lf, "ties go to LF");
    // A BOM-like prefix that is not a BOM is content.
    let loaded = load_from(Cursor::new(&BOM[..2]), 1);
    assert_eq!(loaded.unwrap_err(), LoadError::InvalidUtf8 { offset: 0 });
    let loaded = load_from(Cursor::new("\u{feff}x".as_bytes()), 1).unwrap();
    assert!(loaded.bom);
    assert_eq!(loaded.text.to_string(), "x");
}

#[test]
fn every_chunk_size_loads_the_same() {
    let s = "\u{EF}\u{BB}\u{BF}?\u{1F468}\u{200D}\u{1F469}\r\n\u{8001}a\r\n\u{e9}\n";
    let bytes = [BOM, s.as_bytes()].concat();
    let reference = load_from(Cursor::new(&bytes), 1 << 20).unwrap();
    for chunk in 1..=12 {
        let l = load_from(Cursor::new(&bytes), chunk).unwrap();
        assert_eq!(l.text, reference.text, "chunk {chunk}");
        assert_eq!(l.bom, reference.bom);
        assert_eq!(l.line_ending, reference.line_ending);
        assert_eq!(l.disk, reference.disk);
    }
    assert_eq!(reference.disk.hash, {
        let mut h = Fnv::new();
        h.update(&bytes);
        h.finish()
    });
}

#[test]
fn invalid_utf8_is_refused_with_its_offset() {
    // A bad byte, a truncated sequence at the end, an overlong encoding,
    // and a lone continuation byte, each split across every read size.
    let cases: [(&[u8], u64); 5] = [
        (b"ab\xFFcd", 2),
        (b"abc\xE2\x82", 3),
        (b"x\xC0\xAFy", 1),
        (b"\x80", 0),
        (b"\xEF\xBB\xBFok\xFE", 5),
    ];
    for (bytes, offset) in cases {
        for chunk in 1..=6 {
            assert_eq!(
                load_from(Cursor::new(bytes), chunk).unwrap_err(),
                LoadError::InvalidUtf8 { offset },
                "{bytes:?} chunk {chunk}"
            );
        }
    }
    let d = dir();
    let p = d.path().join("bin");
    fs::write(&p, b"\x00\x01\xFF").unwrap();
    let e = load(&p).unwrap_err();
    assert_eq!(e, LoadError::InvalidUtf8 { offset: 2 });
    assert!(e.to_string().contains("refusing"));
}

#[test]
fn only_regular_files_load() {
    let d = dir();
    assert_eq!(load(d.path()).unwrap_err(), LoadError::NotAFile);
    assert_eq!(
        load(&d.path().join("missing")).unwrap_err(),
        LoadError::NotFound
    );
    #[cfg(unix)]
    {
        assert_eq!(
            load(Path::new("/dev/null")).unwrap_err(),
            LoadError::NotAFile
        );
    }
}

#[test]
fn read_text_reads_as_load_does_and_stops_when_asked() {
    let d = dir();
    let p = d.path().join("f");
    let mut bytes = BOM.to_vec();
    bytes.extend("a\r\nb\n".repeat(50_000).as_bytes());
    fs::write(&p, &bytes).unwrap();
    let mut reads = 0;
    let text = read_text(&p, &mut |_| {
        reads += 1;
        true
    })
    .unwrap();
    assert_eq!(text.to_string(), load(&p).unwrap().text.to_string());
    assert!(reads > 1, "asked once per chunk: {reads}");
    let mut reads = 0;
    let stopped = read_text(&p, &mut |_| {
        reads += 1;
        reads < 2
    });
    assert_eq!(stopped.unwrap_err(), LoadError::Stopped);
    assert_eq!(reads, 2, "the read ended at the refused chunk");
    assert_eq!(
        read_text(d.path(), &mut |_| true).unwrap_err(),
        LoadError::NotAFile
    );
    #[cfg(unix)]
    assert_eq!(
        read_text(Path::new("/dev/null"), &mut |_| true).unwrap_err(),
        LoadError::NotAFile
    );
}

#[test]
fn load_records_mtime() {
    let d = dir();
    let p = d.path().join("f");
    fs::write(&p, "x").unwrap();
    let loaded = load(&p).unwrap();
    assert_eq!(
        loaded.disk.modified,
        Some(fs::metadata(&p).unwrap().modified().unwrap())
    );
}

// ---- saving ----

fn text(s: &str) -> Text {
    Text::from(s)
}

/// Writes `s` to `d/name` and loads it.
fn existing(d: &TempDir, name: &str, s: &str) -> (std::path::PathBuf, Loaded) {
    let p = d.path().join(name);
    fs::write(&p, s).unwrap();
    let loaded = load(&p).unwrap();
    (p, loaded)
}

/// The directory's entries other than `keep` (no temp or backup left).
fn leftovers(d: &TempDir, keep: &[&str]) -> Vec<String> {
    fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !keep.contains(&n.as_str()))
        .collect()
}

#[test]
fn save_creates_a_new_file() {
    let d = dir();
    let p = d.path().join("new.txt");
    let saved = save(&p, &text("hello\n"), false, None, false).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "hello\n");
    assert_eq!(saved.method, SaveMethod::Atomic);
    assert_eq!(saved.target, fs::canonicalize(&p).unwrap());
    assert_eq!(saved.disk.size, 6);
    assert!(saved.dir_synced);
    // The saved state is what a fresh load sees.
    let again = load(&p).unwrap();
    assert_eq!(again.disk, saved.disk);
    assert!(leftovers(&d, &["new.txt"]).is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_ne!(
            mode & 0o600,
            0,
            "readable and writable by the owner: {mode:o}"
        );
    }
}

#[test]
fn save_replaces_an_existing_file_keeping_its_permissions() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "old\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
    }
    // Re-load to record the mtime after chmod (chmod changes ctime only,
    // but be exact).
    let loaded = load(&p).unwrap_or(loaded);
    let saved = save(&p, &text("new\n"), false, Some(&loaded.disk), false).unwrap();
    assert_eq!(saved.method, SaveMethod::Atomic);
    assert_eq!(fs::read_to_string(&p).unwrap(), "new\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    assert!(leftovers(&d, &["f.txt"]).is_empty());
    // And saving again from the new state works without force.
    save(&p, &text("newer\n"), false, Some(&saved.disk), false).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "newer\n");
}

#[cfg(unix)]
#[test]
fn save_through_a_symlink_writes_the_target_and_keeps_the_link() {
    let d = dir();
    let (real, loaded) = existing(&d, "real.txt", "a\n");
    let link = d.path().join("link.txt");
    std::os::unix::fs::symlink("real.txt", &link).unwrap();
    let saved = save(&link, &text("b\n"), false, Some(&loaded.disk), false).unwrap();
    assert_eq!(saved.target, fs::canonicalize(&real).unwrap());
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "b\n");
    assert_eq!(fs::read_to_string(&link).unwrap(), "b\n");
    // A dangling link: the file it points to is created, the link kept.
    let dangling = d.path().join("dangling");
    std::os::unix::fs::symlink("sub/../made.txt", &dangling).unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    save(&dangling, &text("c"), false, None, false).unwrap();
    assert!(
        fs::symlink_metadata(&dangling)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(d.path().join("made.txt")).unwrap(), "c");
}

#[cfg(unix)]
#[test]
fn save_with_hard_links_writes_in_place() {
    use std::os::unix::fs::MetadataExt;
    let d = dir();
    let (a, loaded) = existing(&d, "a.txt", "shared\n");
    let b = d.path().join("b.txt");
    fs::hard_link(&a, &b).unwrap();
    let inode = fs::metadata(&a).unwrap().ino();
    let loaded = load(&a).unwrap_or(loaded);
    let saved = save(
        &a,
        &text("both see this\n"),
        false,
        Some(&loaded.disk),
        false,
    )
    .unwrap();
    assert_eq!(saved.method, SaveMethod::InPlaceHardLinks(2));
    assert_eq!(fs::read_to_string(&b).unwrap(), "both see this\n");
    assert_eq!(fs::metadata(&a).unwrap().ino(), inode);
    assert_eq!(fs::metadata(&a).unwrap().nlink(), 2);
    assert!(
        leftovers(&d, &["a.txt", "b.txt"]).is_empty(),
        "backup removed"
    );
}

/// Stage 10b #3: a writable file in a directory that cannot take a new
/// file is written in place (its backup in the system temp directory),
/// instead of failing.
#[cfg(unix)]
#[test]
fn save_into_a_read_only_directory_writes_in_place() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let inode = fs::metadata(&p).unwrap().ino();
    fs::set_permissions(d.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let result = save(&p, &text("new\n"), false, Some(&loaded.disk), false);
    fs::set_permissions(d.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let saved = result.unwrap();
    assert_eq!(saved.method, SaveMethod::InPlaceDirectory);
    assert_eq!(fs::read_to_string(&p).unwrap(), "new\n");
    assert_eq!(fs::metadata(&p).unwrap().ino(), inode, "the same file");
    assert_eq!(saved.disk, load(&p).unwrap().disk, "the next check matches");
    assert!(leftovers(&d, &["f.txt"]).is_empty());
}

/// A read-only file in a read-only directory: refused, nothing changed,
/// no backup made.
#[cfg(unix)]
#[test]
fn save_of_a_read_only_file_in_a_read_only_directory_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(d.path(), fs::Permissions::from_mode(0o555)).unwrap();
    let result = save(&p, &text("new\n"), false, Some(&loaded.disk), false);
    fs::set_permissions(d.path(), fs::Permissions::from_mode(0o755)).unwrap();
    match result {
        Err(SaveError::Io { phase, kind, .. }) => {
            assert_eq!(phase, Phase::OpenInPlace);
            assert_eq!(kind, io::ErrorKind::PermissionDenied);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read_to_string(&p).unwrap(), "original\n");
    assert!(leftovers(&d, &["f.txt"]).is_empty());
}

/// Stage 10b #3: a rename the file system refuses (a bind-mounted single
/// file, as Docker mounts `/etc/hosts`, gives EBUSY; EXDEV likewise)
/// falls back to writing in place, with no temp file left.
#[test]
fn a_refused_rename_falls_back_to_in_place() {
    for kind in [io::ErrorKind::ResourceBusy, io::ErrorKind::CrossesDevices] {
        let d = dir();
        let (p, loaded) = existing(&d, "f.txt", "original\n");
        let mut hook = |at: Phase| {
            if at == Phase::Rename {
                Err(io::Error::from(kind))
            } else {
                Ok(())
            }
        };
        let saved = save_with(
            &p,
            &text("new\n"),
            false,
            Some(&loaded.disk),
            false,
            &mut hook,
        )
        .unwrap();
        assert_eq!(saved.method, SaveMethod::InPlaceDirectory, "{kind:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "new\n", "{kind:?}");
        assert!(leftovers(&d, &["f.txt"]).is_empty(), "{kind:?}");
    }
}

/// Stage 10b #4: a name near the 255-byte limit still saves: the temp and
/// backup names are cut to fit. New file, replacement, and in place.
#[test]
fn a_name_near_the_length_limit_saves() {
    for len in [200, 240, 255] {
        let d = dir();
        let name = "n".repeat(len - 4) + ".txt";
        let p = d.path().join(&name);
        save(&p, &text("one\n"), false, None, false).unwrap();
        let loaded = load(&p).unwrap();
        save(&p, &text("two\n"), false, Some(&loaded.disk), false).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two\n", "{len}");
        let link = d.path().join("link");
        fs::hard_link(&p, &link).unwrap();
        let loaded = load(&p).unwrap();
        let saved = save(&p, &text("three\n"), false, Some(&loaded.disk), false).unwrap();
        assert!(matches!(saved.method, SaveMethod::InPlaceHardLinks(2)));
        assert_eq!(fs::read_to_string(&link).unwrap(), "three\n", "{len}");
        assert!(leftovers(&d, &[&name, "link"]).is_empty(), "{len}");
    }
    // A name that is not UTF-8 is cut by bytes.
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let d = dir();
        let mut bytes = vec![0xff; 250];
        bytes.extend_from_slice(b".txt");
        let p = d.path().join(std::ffi::OsStr::from_bytes(&bytes));
        save(&p, &text("x\n"), false, None, false).unwrap();
        let loaded = load(&p).unwrap();
        save(&p, &text("y\n"), false, Some(&loaded.disk), false).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"y\n");
    }
}

#[test]
fn changed_on_disk_is_a_conflict_until_forced() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "mine\n");
    // Someone else changes it: different size.
    fs::write(&p, "theirs, longer\n").unwrap();
    assert_eq!(
        save(&p, &text("x"), false, Some(&loaded.disk), false),
        Err(SaveError::Conflict)
    );
    assert_eq!(fs::read_to_string(&p).unwrap(), "theirs, longer\n");
    // Same size and mtime, different bytes: the hash catches it.
    fs::write(&p, "MINE\n").unwrap();
    let f = fs::File::options().write(true).open(&p).unwrap();
    f.set_modified(loaded.disk.modified.unwrap()).unwrap();
    drop(f);
    assert_eq!(fs::metadata(&p).unwrap().len(), loaded.disk.size);
    assert_eq!(
        save(&p, &text("x"), false, Some(&loaded.disk), false),
        Err(SaveError::Conflict)
    );
    // Deleted since loading.
    fs::remove_file(&p).unwrap();
    assert_eq!(
        save(&p, &text("x"), false, Some(&loaded.disk), false),
        Err(SaveError::Conflict)
    );
    // Created since a new document was opened.
    fs::write(&p, "appeared").unwrap();
    assert_eq!(
        save(&p, &text("x"), false, None, false),
        Err(SaveError::Conflict)
    );
    // Force overwrites.
    save(&p, &text("forced"), false, None, true).unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "forced");
    assert!(leftovers(&d, &["f.txt"]).is_empty());
}

#[test]
fn saving_over_a_directory_is_refused() {
    let d = dir();
    fs::create_dir(d.path().join("sub")).unwrap();
    assert_eq!(
        save(&d.path().join("sub"), &text("x"), false, None, true),
        Err(SaveError::NotAFile)
    );
}

#[test]
fn every_failure_before_the_rename_leaves_the_original() {
    for phase in [
        Phase::Resolve,
        Phase::Check,
        Phase::CreateTemp,
        Phase::Write,
        Phase::Sync,
        Phase::Permissions,
        Phase::Rename,
    ] {
        let d = dir();
        let (p, loaded) = existing(&d, "f.txt", "original\n");
        let mut hook = |at: Phase| {
            if at == phase {
                Err(io::Error::other("injected"))
            } else {
                Ok(())
            }
        };
        let result = save_with(
            &p,
            &text("new\n"),
            false,
            Some(&loaded.disk),
            false,
            &mut hook,
        );
        match result {
            Err(SaveError::Io { phase: p2, .. }) => assert_eq!(p2, phase),
            other => panic!("{phase:?}: {other:?}"),
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), "original\n", "{phase:?}");
        assert!(
            leftovers(&d, &["f.txt"]).is_empty(),
            "{phase:?}: temp removed"
        );
    }
}

#[test]
fn a_failed_directory_sync_still_saves() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let mut hook = |at: Phase| {
        if at == Phase::SyncDir {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    };
    let saved = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    )
    .unwrap();
    assert!(!saved.dir_synced);
    assert_eq!(fs::read_to_string(&p).unwrap(), "new\n");
}

#[test]
fn ownership_that_cannot_be_kept_falls_back_to_in_place() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let mut hook = |at: Phase| {
        if at == Phase::Ownership {
            Err(io::Error::other(
                "pretend the owner differs and fchown fails",
            ))
        } else {
            Ok(())
        }
    };
    let saved = save_with(
        &p,
        &text("new\n"),
        true,
        Some(&loaded.disk),
        false,
        &mut hook,
    )
    .unwrap();
    assert_eq!(saved.method, SaveMethod::InPlaceOwnership);
    assert_eq!(fs::read(&p).unwrap(), b"\xEF\xBB\xBFnew\n");
    assert!(leftovers(&d, &["f.txt"]).is_empty());
}

#[cfg(unix)]
#[test]
fn in_place_failures_keep_the_original_or_a_backup() {
    let d = dir();
    let (a, _) = existing(&d, "a.txt", "original\n");
    fs::hard_link(&a, d.path().join("b.txt")).unwrap();
    let loaded = load(&a).unwrap();
    // The backup cannot be made: nothing written, nothing left.
    let mut fail_backup = |at: Phase| {
        if at == Phase::Backup {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    };
    let r = save_with(
        &a,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut fail_backup,
    );
    assert!(
        matches!(
            r,
            Err(SaveError::Io {
                phase: Phase::Backup,
                ..
            })
        ),
        "{r:?}"
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "original\n");
    assert!(leftovers(&d, &["a.txt", "b.txt"]).is_empty());
    // The in-place write fails: the backup holds the original.
    let mut fail_write = |at: Phase| {
        if at == Phase::WriteInPlace {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    };
    let r = save_with(
        &a,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut fail_write,
    );
    let Err(SaveError::InPlace { backup, .. }) = r else {
        panic!("{r:?}");
    };
    assert_eq!(fs::read_to_string(&backup).unwrap(), "original\n");
    assert!(
        SaveError::InPlace {
            backup: backup.clone(),
            kind: io::ErrorKind::Other,
            message: "m".into()
        }
        .to_string()
        .contains(&backup.display().to_string())
    );
}

#[test]
fn save_writes_the_bom_back() {
    let d = dir();
    let p = d.path().join("bom.txt");
    save(&p, &text("x\r\n"), true, None, false).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"\xEF\xBB\xBFx\r\n");
}

#[test]
fn relative_paths_resolve_against_the_current_directory() {
    // `resolve` turns a bare name into the canonical current directory
    // plus the name (the binary passes paths as given).
    let p = Path::new("definitely-not-here-dragon-test.txt");
    let resolved = super::save::resolve(p).unwrap();
    assert_eq!(
        resolved,
        std::env::current_dir()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(p)
    );
}

/// Stage 7c review R9: before the original is truncated, the backup's
/// directory entry is flushed too; if it cannot be, nothing destructive
/// starts (the original is intact and the backup removed).
#[cfg(unix)]
#[test]
fn an_unflushed_backup_stops_the_in_place_write() {
    let d = dir();
    let (a, _) = existing(&d, "a.txt", "original\n");
    fs::hard_link(&a, d.path().join("b.txt")).unwrap();
    let loaded = load(&a).unwrap();
    let mut phases = Vec::new();
    let mut hook = |at: Phase| {
        phases.push(at);
        if at == Phase::BackupDir {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    };
    let r = save_with(
        &a,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    assert!(
        matches!(
            r,
            Err(SaveError::Io {
                phase: Phase::BackupDir,
                ..
            })
        ),
        "{r:?}"
    );
    assert!(!phases.contains(&Phase::WriteInPlace), "{phases:?}");
    assert_eq!(fs::read_to_string(&a).unwrap(), "original\n");
    assert!(leftovers(&d, &["a.txt", "b.txt"]).is_empty());
}

/// An in-place save reports whether the directory was flushed after its
/// backup was removed, not `true` unconditionally.
#[cfg(unix)]
#[test]
fn an_in_place_save_reports_the_directory_flush() {
    let d = dir();
    let (a, _) = existing(&d, "a.txt", "original\n");
    fs::hard_link(&a, d.path().join("b.txt")).unwrap();
    let loaded = load(&a).unwrap();
    let mut hook = |at: Phase| {
        if at == Phase::SyncDir {
            Err(io::Error::other("injected"))
        } else {
            Ok(())
        }
    };
    let saved = save_with(
        &a,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    )
    .unwrap();
    assert!(matches!(saved.method, SaveMethod::InPlaceHardLinks(2)));
    assert!(!saved.dir_synced);
    assert_eq!(fs::read_to_string(d.path().join("b.txt")).unwrap(), "new\n");
    let saved = save(&a, &text("again\n"), false, Some(&saved.disk), false).unwrap();
    assert!(saved.dir_synced);
}

/// The atomic path copies the permissions before flushing the temp file,
/// so the rename never publishes metadata that was not flushed.
#[test]
fn permissions_are_set_before_the_flush() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let mut phases = Vec::new();
    let mut hook = |at: Phase| {
        phases.push(at);
        Ok(())
    };
    save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    )
    .unwrap();
    let at = |ph: Phase| phases.iter().position(|&x| x == ph).unwrap();
    assert!(at(Phase::Permissions) < at(Phase::Sync), "{phases:?}");
    assert!(at(Phase::Sync) < at(Phase::Rename), "{phases:?}");
}

/// Stage 10b #9: a file replaced between `load`'s check of the path and
/// its open: the disk state recorded is the file actually read, so the
/// next save's conflict check compares against the right file.
#[test]
fn load_records_the_state_of_the_file_it_read() {
    let d = dir();
    let p = d.path().join("f.txt");
    fs::write(&p, "old\n").unwrap();
    let old = File::options().write(true).open(&p).unwrap();
    old.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000))
        .unwrap();
    drop(old);
    let replacement = d.path().join("new.txt");
    let loaded = super::load_with(&p, &mut || {
        // Another program replaces the file (a new inode, a new mtime).
        fs::write(&replacement, "replaced\n").unwrap();
        fs::rename(&replacement, &p).unwrap();
    })
    .unwrap();
    assert_eq!(loaded.text.to_string(), "replaced\n");
    let now = fs::metadata(&p).unwrap();
    assert_eq!(loaded.disk.size, now.len());
    assert_eq!(loaded.disk.modified, now.modified().ok(), "the file read");
    // So saving it is not a conflict.
    save(&p, &text("mine\n"), false, Some(&loaded.disk), false).unwrap();
}

/// Stage 10b D8: loading and `LineEnding::detect` share one counter, so
/// they agree, including a CRLF split across reads.
#[test]
fn load_and_detect_agree_on_the_line_ending() {
    for s in [
        "",
        "a",
        "a\n",
        "a\r\n",
        "a\r\nb\n",
        "a\r\nb\r\nc\n",
        "\r\n\n\r\n",
        "x\r",
        "\r\r\n",
    ] {
        let expected = LineEnding::detect(&Text::from(s));
        for chunk in 1..6 {
            let loaded = super::load_from(Cursor::new(s.as_bytes()), chunk).unwrap();
            assert_eq!(loaded.line_ending, expected, "{s:?} in reads of {chunk}");
        }
    }
}

/// Replaces `p` with a new file holding "replacement\n" (another program
/// saving it atomically).
fn replace_externally(p: &Path) {
    let r = p.with_extension("external");
    fs::write(&r, "replacement\n").unwrap();
    fs::rename(&r, p).unwrap();
}

/// Stage 10b owner review P1: an in-place save whose target is replaced
/// by another program during the save reports a conflict, never success,
/// and leaves the replacement alone. Replaced before the save opens the
/// file, or after it (while the backup is made).
#[test]
fn an_in_place_save_of_a_file_replaced_meanwhile_is_a_conflict() {
    for at in [Phase::OpenInPlace, Phase::Backup] {
        let d = dir();
        let (p, loaded) = existing(&d, "f.txt", "original\n");
        // A second link forces the in-place save.
        fs::hard_link(&p, d.path().join("link")).unwrap();
        let mut hook = |phase: Phase| {
            if phase == at {
                replace_externally(&p);
            }
            Ok(())
        };
        let result = save_with(
            &p,
            &text("new\n"),
            false,
            Some(&loaded.disk),
            false,
            &mut hook,
        );
        assert_eq!(result, Err(SaveError::Conflict), "{at:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "replacement\n", "{at:?}");
        assert!(leftovers(&d, &["f.txt", "link"]).is_empty(), "{at:?}");
    }
}

/// Stage 10b owner review P1: a failed in-place write reports a backup
/// that holds the original. (A path replaced before the write is now a
/// conflict that changes nothing: `a_replacement_during_the_backup_changes_nothing`.)
#[test]
fn an_in_place_write_failure_keeps_the_original_in_its_backup() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    fs::hard_link(&p, d.path().join("link")).unwrap();
    let mut hook = |phase: Phase| match phase {
        Phase::WriteInPlace => Err(io::Error::other("disk full")),
        _ => Ok(()),
    };
    let result = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    let Err(SaveError::InPlace { backup, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(fs::read_to_string(&backup).unwrap(), "original\n");
}

/// Owner's review of 10b (second round, P1): an in-place save checks the
/// file it opened against the conflict check's state before truncating
/// it, so an external edit to the same file (same inode, same size) in
/// between is a conflict and is not overwritten.
#[test]
fn an_in_place_save_does_not_overwrite_an_edit_made_after_the_check() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    fs::hard_link(&p, d.path().join("link")).unwrap();
    let mut hook = |phase: Phase| {
        if phase == Phase::Backup {
            // Same length, written into the same file.
            fs::OpenOptions::new()
                .write(true)
                .open(&p)
                .and_then(|mut f| io::Write::write_all(&mut f, b"ORIGINAL\n"))
                .unwrap();
        }
        Ok(())
    };
    let result = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    assert_eq!(result, Err(SaveError::Conflict));
    assert_eq!(fs::read_to_string(&p).unwrap(), "ORIGINAL\n");
    assert!(leftovers(&d, &["f.txt", "link"]).is_empty());
}

/// Owner's review of 10b (second round, P1): a path replaced while the
/// backup is made is found before anything is truncated: the old file
/// (still reachable through its other link) is unchanged.
#[test]
fn a_replacement_during_the_backup_changes_nothing() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let link = d.path().join("link");
    fs::hard_link(&p, &link).unwrap();
    let mut hook = |phase: Phase| {
        if phase == Phase::BackupDir {
            replace_externally(&p);
        }
        Ok(())
    };
    let result = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    assert_eq!(result, Err(SaveError::Conflict));
    assert_eq!(fs::read_to_string(&p).unwrap(), "replacement\n");
    assert_eq!(fs::read_to_string(&link).unwrap(), "original\n");
    assert!(leftovers(&d, &["f.txt", "link"]).is_empty());
}

/// Owner's review of 10b (second round, P1): a path replaced after the
/// write (during the final directory flush) is not a success, and the
/// backup of what the written file held is kept and named.
#[test]
fn a_replacement_after_the_write_keeps_the_backup() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let link = d.path().join("link");
    fs::hard_link(&p, &link).unwrap();
    let mut hook = |phase: Phase| {
        if phase == Phase::SyncDir {
            replace_externally(&p);
        }
        Ok(())
    };
    let result = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    let Err(SaveError::InPlace { backup, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(fs::read_to_string(&backup).unwrap(), "original\n");
    assert_eq!(fs::read_to_string(&p).unwrap(), "replacement\n");
    assert_eq!(fs::read_to_string(&link).unwrap(), "new\n");
}

/// Owner's review of 10b (third round, P1): an atomic save rechecks the
/// destination just before the rename: a file another program put there
/// after the conflict check is not overwritten, and the temp file is
/// removed.
#[test]
fn an_atomic_save_does_not_replace_a_file_replaced_before_the_rename() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let mut hook = |phase: Phase| {
        if phase == Phase::Rename {
            replace_externally(&p);
        }
        Ok(())
    };
    let result = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    assert_eq!(result, Err(SaveError::Conflict));
    assert_eq!(fs::read_to_string(&p).unwrap(), "replacement\n");
    assert!(leftovers(&d, &["f.txt"]).is_empty());
}

/// Owner's review of 10b (third round, P1): a new file's save does not
/// replace a file another program created at the path meanwhile.
#[test]
fn an_atomic_save_of_a_new_file_does_not_replace_one_created_meanwhile() {
    let d = dir();
    let p = d.path().join("new.txt");
    let mut hook = |phase: Phase| {
        if phase == Phase::Rename {
            fs::write(&p, "theirs\n").unwrap();
        }
        Ok(())
    };
    let result = save_with(&p, &text("mine\n"), false, None, false, &mut hook);
    assert_eq!(result, Err(SaveError::Conflict));
    assert_eq!(fs::read_to_string(&p).unwrap(), "theirs\n");
    assert!(leftovers(&d, &["new.txt"]).is_empty());
}

/// Owner's review of 10b (third round, P1): a path replaced after the
/// rename (during the directory flush) is not reported as saved.
#[test]
fn an_atomic_save_replaced_after_the_rename_is_not_a_success() {
    let d = dir();
    let (p, loaded) = existing(&d, "f.txt", "original\n");
    let mut hook = |phase: Phase| {
        if phase == Phase::SyncDir {
            replace_externally(&p);
        }
        Ok(())
    };
    let result = save_with(
        &p,
        &text("new\n"),
        false,
        Some(&loaded.disk),
        false,
        &mut hook,
    );
    assert_eq!(result, Err(SaveError::Conflict));
    assert_eq!(fs::read_to_string(&p).unwrap(), "replacement\n");
}

/// Points the symlink `link` at `to` (a sibling name) in one step, as
/// another program retargeting it would.
#[cfg(unix)]
fn retarget(link: &Path, to: &str) {
    let tmp = link.with_extension("retarget");
    std::os::unix::fs::symlink(to, &tmp).unwrap();
    fs::rename(&tmp, link).unwrap();
}

/// Owner's review of 10b (fourth round, P2): a save through a symlink that
/// another program retargets during the save is not reported as saved,
/// atomic or in place, before publishing or after.
#[cfg(unix)]
#[test]
fn a_symlink_retargeted_during_a_save_is_not_a_success() {
    // (phase it is retargeted at, hard-link the target to force in place)
    for (at, in_place) in [
        (Phase::Rename, false),
        (Phase::SyncDir, false),
        (Phase::BackupDir, true),
        (Phase::SyncDir, true),
    ] {
        let d = dir();
        let real = d.path().join("real.txt");
        fs::write(&real, "original\n").unwrap();
        fs::write(d.path().join("other.txt"), "other\n").unwrap();
        if in_place {
            fs::hard_link(&real, d.path().join("hard")).unwrap();
        }
        let link = d.path().join("link.txt");
        std::os::unix::fs::symlink("real.txt", &link).unwrap();
        let loaded = load(&link).unwrap();
        let mut hook = |phase: Phase| {
            if phase == at {
                retarget(&link, "other.txt");
            }
            Ok(())
        };
        let result = save_with(
            &link,
            &text("new\n"),
            false,
            Some(&loaded.disk),
            false,
            &mut hook,
        );
        assert!(result.is_err(), "{at:?} in place {in_place}: {result:?}");
        assert_eq!(
            fs::read_to_string(&link).unwrap(),
            "other\n",
            "{at:?} in place {in_place}: the path shows the other file, untouched"
        );
    }
}

/// Known bug (audit 2026-11-18): `:w` to another spelling of the open
/// file (`d/./a`, `d/sub/../a`, a symlink to it) was a conflict, since
/// the expected state was chosen by exact path. The spellings name one
/// file, so its loaded state is what the check compares against.
#[test]
fn a_document_saved_under_another_spelling_of_its_path_is_not_a_conflict() {
    let d = dir();
    let (p, loaded) = existing(&d, "a", "old\n");
    fs::create_dir(d.path().join("sub")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&p, d.path().join("link")).unwrap();
    let mut spellings = vec![
        d.path().join(".").join("a"),
        d.path().join("sub").join("..").join("a"),
    ];
    #[cfg(unix)]
    spellings.push(d.path().join("link"));
    for (i, other) in spellings.iter().enumerate() {
        assert!(same_path_target(&p, other), "{}", other.display());
        let body = format!("new {i}\n");
        let own = (p.as_path(), &loaded.disk);
        // The state on disk changes with each save: read it back.
        let current = load(&p).unwrap().disk;
        let own = (own.0, &current);
        let saved = save_document(other, &text(&body), false, Some(own), false)
            .unwrap_or_else(|e| panic!("{}: {e:?}", other.display()));
        assert_eq!(fs::read_to_string(&p).unwrap(), body);
        let _ = saved;
    }
    // A different file is still checked as a new path: it exists, so it
    // is a conflict unless forced.
    let (q, _) = existing(&d, "b", "b\n");
    assert!(!same_path_target(&p, &q));
    let current = load(&p).unwrap().disk;
    assert!(matches!(
        save_document(&q, &text("x"), false, Some((&p, &current)), false),
        Err(SaveError::Conflict)
    ));
    // The open file changed on disk behind the editor: still a conflict,
    // under any spelling.
    fs::write(&p, "changed behind\n").unwrap();
    let stale = loaded.disk;
    assert!(matches!(
        save_document(&spellings[0], &text("x"), false, Some((&p, &stale)), false),
        Err(SaveError::Conflict)
    ));
    // A path that does not exist yet is not the same file.
    assert!(!same_path_target(&p, &d.path().join("nope")));
}

/// Review of `8fb3eda` (Low): a hard link to the open file is the same
/// file without resolving to the same path; saving through it was a
/// conflict. It is written in place (it has two links) with no question.
#[cfg(unix)]
#[test]
fn review_a_hard_link_to_the_open_file_is_the_same_file() {
    let d = dir();
    let (original, loaded) = existing(&d, "original", "before");
    let alias = d.path().join("alias");
    fs::hard_link(&original, &alias).unwrap();
    assert!(same_path_target(&original, &alias));
    let saved = save_document(
        &alias,
        &text("after"),
        false,
        Some((&original, &loaded.disk)),
        false,
    )
    .unwrap();
    assert_eq!(saved.method, SaveMethod::InPlaceHardLinks(2));
    assert_eq!(fs::read_to_string(&original).unwrap(), "after");
    // A separate file with the same content is not the same file.
    let (copy, _) = existing(&d, "copy", "after");
    assert!(!same_path_target(&original, &copy));
}

/// Review: loading counts lone CRs as it streams, so opening a file needs
/// no second pass; a CR at the end of one read is decided by the next.
#[test]
fn loading_counts_lone_crs_across_reads() {
    let raw = b"a\r\nb\rc\r\r\nd\r";
    let want = crate::lsp::lone_crs(&Text::from("a\r\nb\rc\r\r\nd\r"), 0..raw.len());
    assert_eq!(want, 3);
    for chunk in 1..=raw.len() {
        let loaded = load_from(Cursor::new(&raw[..]), chunk).unwrap();
        assert_eq!((loaded.lone_crs, loaded.crs), (want, 5), "reads of {chunk}");
    }
    let bom = load_from(Cursor::new(b"\xEF\xBB\xBF\ra"), 1).unwrap();
    assert_eq!(bom.lone_crs, 1);
}

/// A FIFO swapped in between the path check and the open: refused, not
/// waited on (the open is non-blocking, then checked on the file).
#[cfg(unix)]
#[test]
fn a_fifo_swapped_in_after_the_check_is_refused_without_waiting() {
    use std::sync::mpsc;
    use std::time::Duration;
    let d = dir();
    let p = d.path().join("f");
    fs::write(&p, "text").unwrap();
    let (tx, rx) = mpsc::channel();
    let swap_path = p.clone();
    std::thread::spawn(move || {
        let swap = || {
            fs::remove_file(&swap_path).unwrap();
            rustix::fs::mknodat(
                rustix::fs::CWD,
                &swap_path,
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::from_raw_mode(0o600),
                0,
            )
            .unwrap();
        };
        let mut swap = Some(swap);
        let opened = open_regular_with(&swap_path, &mut || (swap.take().unwrap())());
        tx.send(opened.map(|_| ()).unwrap_err()).unwrap();
    });
    let err = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the open waited for a FIFO writer");
    assert_eq!(err, LoadError::NotAFile);
    // And `load` itself goes through it.
    assert_eq!(load(&p).unwrap_err(), LoadError::NotAFile);
}
