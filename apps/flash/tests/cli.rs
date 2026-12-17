//! The `flash` binary's non-interactive paths: usage, errors, and
//! `--replay`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_core::trace::{
    TRACE_VERSION, TraceEntry, TraceHeader, TraceSource, TraceWriter, content_hash,
};
use flash_core::{Event, KeyCode, KeyEvent, Text};

fn flash() -> Command {
    Command::new(env!("CARGO_BIN_EXE_flash"))
}

/// A fresh directory for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_trace(path: &PathBuf, header: &TraceHeader, events: &[Event]) {
    let mut w = TraceWriter::new(Vec::new(), header).unwrap();
    for (i, event) in events.iter().enumerate() {
        w.write(&TraceEntry {
            t_ns: i as u64 * 1_000,
            event: event.clone(),
        })
        .unwrap();
    }
    fs::write(path, w.into_inner().unwrap()).unwrap();
}

#[test]
fn usage_and_help() {
    let out = flash().arg("--help").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--replay") && stdout.contains("--tab-width"));
    assert!(stdout.contains("--config"));
    for bad in [
        &["--bogus"][..],
        &["--tab-width"],
        &["--tab-width", "0"],
        &["--tab-width", "300"],
        &["a", "b"],
        &["--replay"],
        &["--config"],
        &["--replay", "t.jsonl", "file.txt"],
        &["--replay", "t.jsonl", "--tab-width", "4"],
        &["--export-plugins", "file.txt"],
    ] {
        let out = flash().args(bad).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{bad:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("usage"));
    }
}

/// `--export-plugins` writes the built-in plugins to the plugin folder, and
/// keeps one already there.
#[test]
fn export_plugins_writes_the_plugin_folder_and_keeps_copies() {
    let dir = scratch("export_plugins");
    let root = dir.join("flash/plugins");
    fs::create_dir_all(root.join("git")).unwrap();
    fs::write(root.join("git/init.luau"), "-- mine\n").unwrap();
    let out = flash()
        .arg("--export-plugins")
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("kept") && stdout.contains("/git"),
        "{stdout}"
    );
    assert!(root.join("explorer/plugin.toml").is_file());
    assert!(
        root.join("trouble/scan.luau").is_file(),
        "shared modules too"
    );
    assert_eq!(
        fs::read_to_string(root.join("git/init.luau")).unwrap(),
        "-- mine\n"
    );
}

/// `--export-plugins` also writes the WASM plugins' sources as a cargo
/// workspace beside the plugin folder, keeping a plugin already there, and
/// installs no `.wasm` override (each built-in one stays in use until the
/// user builds their own).
#[test]
fn export_plugins_writes_wasm_sources_and_installs_nothing() {
    let dir = scratch("export_wasm_sources");
    let src = dir.join("flash/wasm-src");
    fs::create_dir_all(src.join("statusline/src")).unwrap();
    fs::write(src.join("statusline/src/lib.rs"), "// mine\n").unwrap();
    let out = flash()
        .arg("--export-plugins")
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("kept") && stdout.contains("wasm-src/statusline"),
        "{stdout}"
    );

    for file in [
        "Cargo.toml",
        "Cargo.lock",
        "build.sh",
        "README.md",
        "flash-wasm-sdk/Cargo.toml",
        "flash-wasm-sdk/src/lib.rs",
        "cmdline/Cargo.toml",
        "helix-mode/src/lib.rs",
        "workbench/src/lib.rs",
    ] {
        assert!(src.join(file).is_file(), "{file}");
    }
    // The same source the binary embeds, depending on the exported SDK.
    assert_eq!(
        fs::read_to_string(src.join("cmdline/src/lib.rs")).unwrap(),
        include_str!("../../../wasm-plugins/cmdline/src/lib.rs")
    );
    let manifest = fs::read_to_string(src.join("cmdline/Cargo.toml")).unwrap();
    assert!(
        manifest.contains(r#"path = "../flash-wasm-sdk""#),
        "{manifest}"
    );
    assert!(
        !fs::read_to_string(src.join("flash-wasm-sdk/Cargo.toml"))
            .unwrap()
            .contains("workspace = true"),
        "the SDK builds outside Flash's workspace"
    );
    assert_eq!(
        fs::read_to_string(src.join("statusline/src/lib.rs")).unwrap(),
        "// mine\n"
    );
    assert!(!dir.join("flash/wasm").exists(), "no override is installed");
}

/// Without a terminal the editor refuses to start (it must never grab
/// the controlling terminal through /dev/tty), after loading the file.
#[test]
fn editing_needs_a_terminal() {
    let dir = scratch("editing_needs_a_terminal");
    let doc = dir.join("doc.txt");
    fs::write(&doc, "x").unwrap();
    for args in [vec![doc.clone()], vec![]] {
        let out = flash()
            .args(&args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("must be a terminal"));
    }
}

#[test]
fn refuses_invalid_utf8_and_directories() {
    let dir = scratch("refuses_invalid_utf8_and_directories");
    let bin = dir.join("bin");
    fs::write(&bin, b"ok\xff").unwrap();
    for (path, expect) in [(&bin, "not valid UTF-8"), (&dir, "not a regular file")] {
        let out = flash()
            .arg(path)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(expect), "{stderr}");
    }
    assert_eq!(fs::read(&bin).unwrap(), b"ok\xff");
}

#[test]
fn replay_prints_latency_summary() {
    let dir = scratch("replay_prints_latency_summary");
    let doc = dir.join("doc.txt");
    fs::write(&doc, "hello\nworld\n").unwrap();
    let header = TraceHeader {
        flash_trace: TRACE_VERSION,
        document: TraceSource::Path(doc.display().to_string()),
        len: 12,
        hash: content_hash(&Text::from("hello\nworld\n")),
        size: (80, 24),
        cursor: 0,
        config: None,
        init: None,
    };
    let events = [
        Event::Key(KeyEvent::plain(KeyCode::Char('x'))),
        Event::Key(KeyEvent::plain(KeyCode::Down)),
        Event::Key(KeyEvent::plain(KeyCode::Backspace)),
    ];
    let trace = dir.join("session.jsonl");
    write_trace(&trace, &header, &events);

    let out = flash().arg("--replay").arg(&trace).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let line = stdout.trim();
    assert!(
        line.starts_with(r#"{"source":"replay","events":3,"p50_ns":"#),
        "{line}"
    );
    assert_eq!(stdout.lines().count(), 1);
    // The document on disk is never modified by a replay.
    assert_eq!(fs::read_to_string(&doc).unwrap(), "hello\nworld\n");
}

/// Keys mean what the config binds them to: replaying with a different
/// config than the one recorded warns (and still replays).
#[test]
fn replay_warns_when_the_config_differs() {
    let dir = scratch("replay_warns_when_the_config_differs");
    let doc = dir.join("doc.txt");
    fs::write(&doc, "hello\n").unwrap();
    let config = dir.join("config.toml");
    let config_text = "[keys.normal]\nq = \"move-right\"\n";
    fs::write(&config, config_text).unwrap();
    let header = TraceHeader {
        flash_trace: TRACE_VERSION,
        document: TraceSource::Path(doc.display().to_string()),
        len: 6,
        hash: content_hash(&Text::from("hello\n")),
        size: (80, 24),
        cursor: 0,
        config: Some(content_hash(&Text::from(config_text))),
        init: None,
    };
    let trace = dir.join("session.jsonl");
    write_trace(
        &trace,
        &header,
        &[Event::Key(KeyEvent::plain(KeyCode::Char('q')))],
    );
    let without = flash().arg("--replay").arg(&trace).output().unwrap();
    assert!(without.status.success());
    assert!(
        String::from_utf8_lossy(&without.stderr)
            .contains("warning: the trace was recorded with config")
    );
    let with = flash()
        .args([
            Path::new("--replay"),
            &trace,
            Path::new("--config"),
            &config,
        ])
        .output()
        .unwrap();
    assert!(with.status.success());
    assert_eq!(
        String::from_utf8_lossy(&with.stderr),
        "",
        "the same config: no warning"
    );
}

/// Regression: a replay ran without the WebAssembly plugins a session
/// starts with, so keys bound to their commands did nothing.
#[test]
fn replay_runs_the_wasm_plugins_a_session_does() {
    let dir = scratch("replay_runs_the_wasm_plugins_a_session_does");
    let doc = dir.join("doc.txt");
    fs::write(&doc, "hello\n").unwrap();
    let config = dir.join("config.toml");
    let config_text = "[keys.normal]\nF7 = \"pick-commands\"\n";
    fs::write(&config, config_text).unwrap();
    let header = TraceHeader {
        flash_trace: TRACE_VERSION,
        document: TraceSource::Path(doc.display().to_string()),
        len: 6,
        hash: content_hash(&Text::from("hello\n")),
        size: (80, 24),
        cursor: 0,
        config: Some(content_hash(&Text::from(config_text))),
        init: None,
    };
    let trace = dir.join("session.jsonl");
    write_trace(
        &trace,
        &header,
        &[Event::Key(KeyEvent::plain(KeyCode::F(7)))],
    );
    let out = flash()
        .args([
            Path::new("--replay"),
            &trace,
            Path::new("--config"),
            &config,
        ])
        // No plugins or config of the machine's own.
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "",
        "the binding resolves"
    );
}

#[test]
fn replay_rejects_bad_traces() {
    let dir = scratch("replay_rejects_bad_traces");
    let doc = dir.join("doc.txt");
    fs::write(&doc, "abc").unwrap();
    let header = TraceHeader {
        flash_trace: TRACE_VERSION,
        document: TraceSource::Path(doc.display().to_string()),
        len: 3,
        hash: 0,
        size: (80, 24),
        cursor: 0,
        config: None,
        init: None,
    };
    let mismatch = dir.join("mismatch.jsonl");
    write_trace(&mismatch, &header, &[]);
    let fixture = dir.join("fixture.jsonl");
    write_trace(
        &fixture,
        &TraceHeader {
            document: TraceSource::Fixture("medium".to_owned()),
            ..header.clone()
        },
        &[],
    );
    let garbage = dir.join("garbage.jsonl");
    fs::write(&garbage, "not json\n").unwrap();
    for (path, expect) in [
        (&mismatch, "does not match"),
        (&fixture, "fixture"),
        (&garbage, "line 1"),
        (&dir.join("missing.jsonl"), "missing.jsonl"),
    ] {
        let out = flash().arg("--replay").arg(path).output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{}: {stderr}", path.display());
        assert!(stderr.contains(expect), "{}: {stderr}", path.display());
    }
}

/// `FLASH_TRACE` or `FLASH_LATENCY_LOG` naming the document itself (or a
/// symlink to it) must not truncate or append to it: the skeleton cannot
/// save, so the file would be lost.
#[test]
fn output_files_never_clobber_the_document() {
    let dir = scratch("output_files_never_clobber_the_document");
    let doc = dir.join("doc.txt");
    let link = dir.join("link.txt");
    fs::write(&doc, "precious\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&doc, &link).unwrap();
    #[cfg(not(unix))]
    let link = doc.clone();
    for var in ["FLASH_TRACE", "FLASH_LATENCY_LOG"] {
        for target in [&doc, &link] {
            let out = flash()
                .arg(&doc)
                .env(var, target)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(1),
                "{var}={}: {stderr}",
                target.display()
            );
            assert!(stderr.contains("is the document"), "{var}: {stderr}");
            assert_eq!(fs::read_to_string(&doc).unwrap(), "precious\n", "{var}");
        }
    }
}

/// Regression: an output file is never the init script or the config, whose
/// contents it would replace.
#[test]
fn outputs_never_overwrite_the_init_script_or_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    let init = dir.path().join("init.luau");
    let config = dir.path().join("config.toml");
    fs::write(&doc, "abc\n").unwrap();
    fs::write(&init, "local ed = ...\n").unwrap();
    fs::write(&config, "[options]\n").unwrap();
    for var in ["FLASH_TRACE", "FLASH_LATENCY_LOG"] {
        for (target, what) in [(&init, "the init script"), (&config, "the config")] {
            let out = flash()
                .arg("--config")
                .arg(&config)
                .arg("--init")
                .arg(&init)
                .arg(&doc)
                .env(var, target)
                .env("XDG_CONFIG_HOME", "/nonexistent/flash-test-config")
                .output()
                .unwrap();
            assert!(!out.status.success(), "{var} = {what}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains(&format!("is {what}")), "{var}: {stderr}");
        }
    }
    assert_eq!(fs::read_to_string(&init).unwrap(), "local ed = ...\n");
    assert_eq!(fs::read_to_string(&config).unwrap(), "[options]\n");
}
