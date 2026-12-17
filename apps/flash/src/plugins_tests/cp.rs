//! The competitive programming plugin.

use super::*;

const CP_ALLOW: &str = "allow = [\"fs.read:~/cp\", \"fs.write:~/cp\", \"open:~/cp\", \"save\", \"fs.read:~/.cache/cptui\", \"fs.write:~/.cache/cptui\", \"run:~/.cache/cptui/bin/\", \"run:g++\", \"run:python3\"]";

/// A home with a cptui workspace (`~/cp`) holding problem `Sum` (Python,
/// cptui's layout) with `tests`; the editor showing its source, the CP
/// plugin granted (or `config` instead).
fn cp_session(
    source: &str,
    tests: &[(&str, &str)],
    config: Option<&str>,
) -> (tempfile::TempDir, PathBuf, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(dir.path()).unwrap();
    let p = home.join("cp/Sum");
    fs::create_dir_all(p.join("tests")).unwrap();
    fs::create_dir_all(p.join(".cptui")).unwrap();
    fs::write(
        p.join(".cptui/problem.toml"),
        "id = \"SUM\"\nname = \"Sum\"\ngroup = \"\"\nurl = \"https://example.com/sum\"\ninteractive = false\nmemory_limit_mb = 256\ntime_limit_ms = 1000\nstatus = \"Unopened\"\nsource = \"main.py\"\nbatch_id = \"\"\n",
    )
    .unwrap();
    fs::write(p.join("main.py"), source).unwrap();
    for (n, (input, output)) in tests.iter().enumerate() {
        fs::write(p.join(format!("tests/{}.in", n + 1)), input).unwrap();
        fs::write(p.join(format!("tests/{}.out", n + 1)), output).unwrap();
    }
    let mut ed = Editor::new(140, 44);
    crate::bundled::register(&mut ed);
    let config = config.map_or_else(|| format!("[plugins.cp]\n{CP_ALLOW}\n"), str::to_owned);
    ed.load_config("config.toml", Some(&config));
    assert_eq!(ed.config_errors(), []);
    // Loaded from disk, as Flash opens a file.
    let loaded = flash_core::file::load(&p.join("main.py")).unwrap();
    ed.open_document(flash_core::Document::from_loaded(loaded, p.join("main.py")));
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: home.clone(),
        start: home.clone(),
        trash: home.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (dir, home, p, ed, plugins)
}

/// The verdict column of the results view's test rows.
fn cp_verdicts(ed: &Editor) -> Vec<String> {
    pane(ed, 1)
        .lines()
        // The title, a blank line, then the rows up to the next blank one.
        .skip(2)
        .take_while(|l| !l.is_empty())
        .filter_map(|l| {
            let rest = l.strip_prefix("> ").or_else(|| l.strip_prefix("  "))?;
            let mut w = rest.split_whitespace();
            w.next()?.parse::<usize>().ok()?;
            w.next().map(str::to_owned)
        })
        .collect()
}

const SUM: &str = "import sys, time\na, b = map(int, sys.stdin.read().split())\nif a == 7: time.sleep(10)\nif a == 0: sys.exit(3)\nprint(3 if a == 1 else a + b)\n";

#[test]
fn cp_judges_a_problem_ac_wa_tle_re_and_q_closes_the_results() {
    let (_d, _home, _p, mut ed, mut plugins) = cp_session(
        SUM,
        &[
            ("2 3\n", "5\n"),
            ("1 1\n", "2\n"),
            ("7 7\n", "14\n"),
            ("0 0\n", "0\n"),
        ],
        None,
    );
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(
        cp_verdicts(&ed),
        ["AC", "WA", "TLE", "RE"],
        "{}\n{}",
        ed.message(),
        pane(&ed, 1)
    );
    let shown = pane(&ed, 1);
    assert!(shown.starts_with("Sum\n"), "{shown}");
    assert!(shown.contains("INPUT #1\n2 3"), "{shown}");
    // The results view has the focus: j selects the next test, q closes.
    keys(&mut ed, &mut plugins, "j");
    assert!(pane(&ed, 1).contains("INPUT #2\n1 1"));
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
    // space c p v shows it again; esc closes it too.
    keys(&mut ed, &mut plugins, "space c p v");
    assert_eq!(ed.panels().count(), 1);
    keys(&mut ed, &mut plugins, "esc");
    assert_eq!(ed.panels().count(), 0);
}

/// The Sum session with its source opened by a relative path, as `flash
/// main.py` opens it: through `..` from the start directory (the process's
/// working directory, where a save writes it), the original view closed.
/// The buffer is then edited so its answer is wrong.
fn cp_relative_session(
    tests: &[(&str, &str)],
) -> (
    tempfile::TempDir,
    PathBuf,
    Editor,
    Plugins,
    flash_core::ViewId,
) {
    let (d, home, p, mut ed, mut plugins) = cp_session(SUM, tests, None);
    let cwd = std::env::current_dir().unwrap();
    plugins.set_places(crate::files::Places {
        home: home.clone(),
        start: cwd.clone(),
        trash: home.join(".trash"),
    });
    let up = "../".repeat(cwd.components().count() - 1);
    let rel = PathBuf::from(format!(
        "{up}{}",
        p.join("main.py").to_str().unwrap().trim_start_matches('/')
    ));
    let old = ed.focus().unwrap();
    let old_doc = ed.view(old).unwrap().doc();
    let loaded = flash_core::file::load(&rel).unwrap();
    let v = ed.open_document(flash_core::Document::from_loaded(loaded, rel));
    let doc = ed.view(v).unwrap().doc();
    ed.close_document(old_doc).unwrap();
    assert_eq!(ed.focus(), Some(v));
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = flash_core::ChangeSet::from_edits(len, [(len..len, "print(0)\n")]).unwrap();
    ed.commit(v, flash_core::Transaction::new(c, None)).unwrap();
    (d, p, ed, plugins, v)
}

/// Regression: cp-run compared the view's path, as it was opened
/// (`main.py`, `./main.py`, `../x/main.py`), with the problem's absolute
/// one, so it never saved such a source and judged the file on disk.
#[test]
fn cp_run_saves_a_source_opened_by_a_relative_path() {
    let (_d, p, mut ed, mut plugins, v) = cp_relative_session(&[("2 3\n", "5\n")]);
    ed.run_named("cp-run", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(
        fs::read_to_string(p.join("main.py"))
            .unwrap()
            .ends_with("print(0)\n"),
        "saved first: {}",
        ed.message()
    );
    assert!(
        !ed.document(ed.view(v).unwrap().doc())
            .unwrap()
            .is_modified()
    );
    assert_eq!(cp_verdicts(&ed), ["WA"], "{}", ed.message());
}

/// Regression: a cp-run whose save failed stayed pending, and a later save
/// of the buffer (after more edits) started that old run unasked.
#[test]
fn cp_a_run_whose_save_failed_is_not_started_by_a_later_save() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, p, mut ed, mut plugins, v) = cp_relative_session(&[("2 3\n", "5\n")]);
    let source = p.join("main.py");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o555)).unwrap();
    ed.run_named("cp-run", &Context::default());
    pump(&mut ed, &mut plugins);
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        ed.document(ed.view(v).unwrap().doc())
            .unwrap()
            .is_modified(),
        "the save failed: {}",
        ed.message()
    );
    assert_eq!(ed.panels().count(), 0);
    // More edits, then a plain save: no run.
    let doc = ed.view(v).unwrap().doc();
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = flash_core::ChangeSet::from_edits(len, [(len..len, "\n")]).unwrap();
    ed.commit(v, flash_core::Transaction::new(c, None)).unwrap();
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(!ed.document(doc).unwrap().is_modified(), "{}", ed.message());
    assert_eq!(ed.panels().count(), 0, "no run started");
}

/// Regression: `:cp-delete two` fell back to the selected testcase (or 1)
/// and asked to delete it.
#[test]
fn cp_a_testcase_argument_that_is_not_a_number_is_refused() {
    let (_d, _home, _p, mut ed, mut plugins) = cp_session(SUM, &[("2 3\n", "5\n")], None);
    for cmd in ["cp-delete", "cp-run", "cp-edit", "cp-duplicate"] {
        ed.run_named(
            cmd,
            &Context {
                arg: Some("two"),
                ..Context::default()
            },
        );
        pump(&mut ed, &mut plugins);
        assert!(
            ed.message().contains("Enter a valid testcase number"),
            "{cmd}: {}",
            ed.message()
        );
        assert_eq!(ed.panels().count(), 0, "{cmd}");
    }
}

#[test]
fn cp_without_its_grants_says_what_to_allow() {
    let (_d, _home, _p, mut ed, mut plugins) = cp_session(SUM, &[("2 3\n", "5\n")], Some(""));
    keys(&mut ed, &mut plugins, "space t");
    assert!(
        ed.message().contains("may not") && ed.message().contains("[plugins.cp] allow"),
        "{}",
        ed.message()
    );
}

#[test]
fn cp_compiles_cpp_and_reports_a_compile_error() {
    if crate::procs::find_on_path("g++").is_none() {
        eprintln!("skipped: no g++");
        return;
    }
    let (_d, _home, p, mut ed, mut plugins) = cp_session("x", &[("1\n", "1\n")], None);
    // The problem's source is C++ now.
    let meta = fs::read_to_string(p.join(".cptui/problem.toml"))
        .unwrap()
        .replace("main.py", "main.cpp");
    fs::write(p.join(".cptui/problem.toml"), meta).unwrap();
    fs::write(
        p.join("main.cpp"),
        "#include <iostream>\nint main(){int n;std::cin>>n;std::cout<<n;}\n",
    )
    .unwrap();
    // Run from the source itself: main.py beside it is not this problem's.
    let cpp = p.join("main.cpp");
    ed.open_document(flash_core::Document::from_loaded(
        flash_core::file::load(&cpp).unwrap(),
        cpp,
    ));
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(
        cp_verdicts(&ed),
        ["AC"],
        "{}\n{}",
        ed.message(),
        pane(&ed, 1)
    );
    fs::write(p.join("main.cpp"), "int main( {\n").unwrap();
    keys(&mut ed, &mut plugins, "q space t");
    assert_eq!(cp_verdicts(&ed), ["CE"]);
    assert!(pane(&ed, 1).contains("COMPILE ERROR"), "{}", pane(&ed, 1));
}

#[test]
fn cp_testcases_are_added_edited_duplicated_and_deleted_in_cptuis_files() {
    let (_d, _home, p, mut ed, mut plugins) = cp_session(SUM, &[("2 3\n", "5\n")], None);
    // A new testcase in the editor: input, C-tab, expected, C-q.
    keys(&mut ed, &mut plugins, "space c p a");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    keys(&mut ed, &mut plugins, "4 space 4 C-tab 8 C-q");
    assert_eq!(ed.panels().count(), 0, "{}", ed.message());
    assert_eq!(fs::read_to_string(p.join("tests/2.in")).unwrap(), "4 4");
    assert_eq!(fs::read_to_string(p.join("tests/2.out")).unwrap(), "8");
    let index = fs::read_to_string(p.join("tests/tests.json")).unwrap();
    assert!(index.contains("\"custom\""), "{index}");
    // Run all; in the results view, y duplicates the selected one.
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(cp_verdicts(&ed), ["AC", "AC"], "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "j y");
    assert_eq!(cp_verdicts(&ed).len(), 3, "{}", pane(&ed, 1));
    assert_eq!(fs::read_to_string(p.join("tests/3.in")).unwrap(), "4 4");
    // d deletes the selected one, once confirmed.
    keys(&mut ed, &mut plugins, "d y");
    assert_eq!(
        cp_verdicts(&ed).len(),
        2,
        "{} {}",
        ed.message(),
        pane(&ed, 1)
    );
    assert!(!p.join("tests/3.in").exists());
}

#[test]
fn cp_convert_runs_the_original_file_without_moving_it() {
    let (_d, home, _, mut ed, mut plugins) = cp_session(SUM, &[], None);
    for (name, source) in [
        ("solve.py", "print(int(input()) * 2)\n"),
        (
            "solve.cpp",
            "#include <iostream>\nint main(){int x;std::cin>>x;std::cout<<2*x;}\n",
        ),
    ] {
        let path = home.join(name);
        fs::write(&path, source).unwrap();
        ed.open_document(flash_core::Document::from_loaded(
            flash_core::file::load(&path).unwrap(),
            path.clone(),
        ));
        keys(&mut ed, &mut plugins, "space c p c space c p a");
        assert_eq!(ed.panels().count(), 1, "{}", ed.message());
        keys(&mut ed, &mut plugins, "3 C-tab 6 C-q space c p c space t");
        assert_eq!(cp_verdicts(&ed), ["AC"], "{}", pane(&ed, 1));
        keys(&mut ed, &mut plugins, "q");
        assert_eq!(fs::read_to_string(path).unwrap(), source);
    }
    assert!(!home.join("tests").exists());
}

/// Regression: `space c p o` from a file outside the workspace (Flash's own
/// repository) failed: the open file was looked up for its problem to sort
/// by, and `cp` may not read there.
#[test]
fn cp_open_picks_a_problem_from_a_file_outside_the_workspace() {
    let (_d, home, p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let elsewhere = home.join("proj/src/main.rs");
    fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    fs::write(&elsewhere, "fn main() {}\n").unwrap();
    ed.open_document(flash_core::Document::from_loaded(
        flash_core::file::load(&elsewhere).unwrap(),
        elsewhere.clone(),
    ));
    keys(&mut ed, &mut plugins, "space c p o");
    assert_eq!(ed.picker_title(), "CP problems", "{}", ed.message());
    let opened = keys(&mut ed, &mut plugins, "ret");
    assert_eq!(opened, [p.join("main.py")], "{}", ed.message());
}

/// Regression: `space c p o` listed one problem. cptui had made the
/// workspace `~/cp` itself a problem (for `~/cp/main.cpp`), and the scan
/// stopped at the first problem it found: the root.
#[test]
fn cp_open_lists_the_problems_inside_a_workspace_that_is_one_too() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let ws = home.join("cp");
    fs::create_dir_all(ws.join(".cptui")).unwrap();
    fs::write(
        ws.join(".cptui/problem.toml"),
        "id = \"CP\"\nname = \"cp\"\nsource = \"main.cpp\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("B/.cptui")).unwrap();
    fs::write(
        ws.join("B/.cptui/problem.toml"),
        "id = \"B\"\nname = \"B. Two\"\nsource = \"main.py\"\n",
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "space c p o");
    assert_eq!(ed.picker_title(), "CP problems", "{}", ed.message());
    let p = ed.picker().unwrap();
    let mut rows: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    rows.sort();
    assert_eq!(rows, ["B. Two", "Sum", "cp"]);
}

/// Regression: cptui had made `~/cp` itself a C++ problem (`source =
/// "main.cpp"`), so converting and running `~/cp/main.py` compiled
/// `~/cp/main.cpp` every time. A source file that is not its enclosing
/// problem's source is its own, attached, problem.
#[test]
fn cp_convert_a_file_beside_another_problems_source_runs_that_file() {
    let (_d, home, _, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let ws = home.join("cp");
    fs::create_dir_all(ws.join(".cptui")).unwrap();
    fs::write(
        ws.join(".cptui/problem.toml"),
        "id = \"main\"\nname = \"main\"\ngroup = \"Local\"\nurl = \"\"\ninteractive = false\nmemory_limit_mb = 0\ntime_limit_ms = 0\nstatus = \"Unopened\"\nsource = \"main.cpp\"\nbatch_id = \"\"\nlocal_problem = true\n",
    )
    .unwrap();
    let cpp = "#include <iostream>\nint main(){std::cout<<\"wrong\";}\n";
    fs::write(ws.join("main.cpp"), cpp).unwrap();
    let path = ws.join("main.py");
    fs::write(&path, "print(int(input()) * 2)\n").unwrap();
    ed.open_document(flash_core::Document::from_loaded(
        flash_core::file::load(&path).unwrap(),
        path.clone(),
    ));
    // Unconverted, a run refuses rather than judging main.cpp.
    keys(&mut ed, &mut plugins, "space t");
    assert!(ed.message().contains("cp-convert"), "{}", ed.message());
    keys(&mut ed, &mut plugins, "space c p c space c p a");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    keys(&mut ed, &mut plugins, "3 C-tab 6 C-q space c p c space t");
    assert_eq!(cp_verdicts(&ed), ["AC"], "{}", pane(&ed, 1));
    // The C++ problem is left as it was.
    assert!(!ws.join("tests").exists());
    assert_eq!(fs::read_to_string(ws.join("main.cpp")).unwrap(), cpp);
}

#[test]
fn cp_new_makes_a_problem_in_the_workspace_as_cptui_does() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    ed.run_named(
        "cp-new",
        &Context {
            arg: Some("B. Two Words"),
            ..Context::default()
        },
    );
    let opened = pump(&mut ed, &mut plugins);
    let dir = home.join("cp/B.-Two-Words");
    assert_eq!(opened, [dir.join("main.cpp")], "{}", ed.message());
    assert_eq!(
        fs::read_to_string(dir.join(".cptui/problem.toml")).unwrap(),
        "id = \"B\"\nname = \"B. Two Words\"\ngroup = \"\"\nurl = \"\"\ninteractive = false\nmemory_limit_mb = 0\ntime_limit_ms = 0\nstatus = \"Unopened\"\nsource = \"main.cpp\"\nbatch_id = \"\"\n"
    );
    assert!(
        fs::read_to_string(dir.join("main.cpp"))
            .unwrap()
            .contains("void solve()")
    );
    assert_eq!(
        fs::read_to_string(dir.join("tests/tests.json")).unwrap(),
        "{\"entries\":[]}"
    );
}

/// Regression: a problem received again (a second Competitive Companion
/// click, a contest re-sent, or `cp-new` of the same name) kept only the
/// new samples, deleting the user's custom testcases, and reset its status.
/// Its custom tests and status are kept; with no new samples, the old ones
/// stay too.
#[test]
fn cp_a_problem_received_again_keeps_its_custom_tests_and_status() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let new = |ed: &mut Editor, plugins: &mut Plugins| {
        ed.run_named(
            "cp-new",
            &Context {
                arg: Some("C. Again"),
                ..Context::default()
            },
        );
        pump(ed, plugins);
    };
    new(&mut ed, &mut plugins);
    let dir = home.join("cp/C.-Again");
    let tests = dir.join("tests");
    fs::write(tests.join("1.in"), "1\n").unwrap();
    fs::write(tests.join("1.out"), "1\n").unwrap();
    fs::write(tests.join("2.in"), "5\n").unwrap();
    fs::write(tests.join("2.out"), "6\n").unwrap();
    fs::write(
        tests.join("tests.json"),
        "{\"entries\":[{\"number\":1,\"type\":\"sample\"},{\"number\":2,\"type\":\"custom\"}]}",
    )
    .unwrap();
    let meta = dir.join(".cptui/problem.toml");
    let solved = fs::read_to_string(&meta)
        .unwrap()
        .replace("status = \"Unopened\"", "status = \"Solved\"");
    fs::write(&meta, &solved).unwrap();
    new(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&meta).unwrap(),
        solved,
        "{}",
        ed.message()
    );
    assert_eq!(fs::read_to_string(tests.join("1.in")).unwrap(), "1\n");
    assert_eq!(fs::read_to_string(tests.join("2.in")).unwrap(), "5\n");
    assert_eq!(fs::read_to_string(tests.join("2.out")).unwrap(), "6\n");
    assert_eq!(
        fs::read_to_string(tests.join("tests.json")).unwrap(),
        "{\"entries\":[{\"number\":1,\"type\":\"sample\"},{\"number\":2,\"type\":\"custom\"}]}"
    );
}

/// Regression: runs of two problems could overlap, and cp-stop of one
/// (`ed:stop_runs`, every run of the plugin's) killed the other, judged RE.
/// One run at a time; cp-stop stops it from any problem.
#[test]
fn cp_runs_one_problem_at_a_time_and_stop_cancels_it_from_another() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[("7 7\n", "14\n")], None);
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(cp_verdicts(&ed), ["RUNNING"]);
    // Problem B, its source shown.
    let b = home.join("cp/B");
    fs::create_dir_all(b.join("tests")).unwrap();
    fs::create_dir_all(b.join(".cptui")).unwrap();
    fs::write(
        b.join(".cptui/problem.toml"),
        "id = \"B\"\nname = \"B\"\ngroup = \"\"\nurl = \"https://example.com/b\"\ninteractive = false\nmemory_limit_mb = 256\ntime_limit_ms = 1000\nstatus = \"Unopened\"\nsource = \"main.py\"\nbatch_id = \"\"\n",
    )
    .unwrap();
    fs::write(b.join("main.py"), "print(1)\n").unwrap();
    fs::write(b.join("tests/1.in"), "").unwrap();
    fs::write(b.join("tests/1.out"), "1\n").unwrap();
    let loaded = flash_core::file::load(&b.join("main.py")).unwrap();
    ed.open_document(flash_core::Document::from_loaded(loaded, b.join("main.py")));
    ed.run_named("cp-run", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(ed.message().contains("already running"), "{}", ed.message());
    ed.run_named("cp-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    for _ in 0..5 {
        let Ok(done) = rx.recv_timeout(Duration::from_secs(5)) else {
            break;
        };
        plugins.deliver(done.owner, done.ticket, done.answer);
        pump(&mut ed, &mut plugins);
        if cp_verdicts(&ed).iter().all(|v| v != "RUNNING") {
            break;
        }
    }
    assert_eq!(cp_verdicts(&ed), ["CANCELLED"], "{}", pane(&ed, 1));
}

#[test]
fn cp_stop_cancels_a_run() {
    let (_d, _home, _p, mut ed, mut plugins) =
        cp_session(SUM, &[("7 7\n", "14\n"), ("2 3\n", "5\n")], None);
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    keys(&mut ed, &mut plugins, "space t");
    // The first test sleeps; stop it.
    std::thread::sleep(Duration::from_millis(200));
    ed.run_named("cp-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    for _ in 0..5 {
        let Ok(done) = rx.recv_timeout(Duration::from_secs(5)) else {
            break;
        };
        plugins.deliver(done.owner, done.ticket, done.answer);
        pump(&mut ed, &mut plugins);
        if cp_verdicts(&ed).iter().all(|v| v != "RUNNING") {
            break;
        }
    }
    assert_eq!(
        cp_verdicts(&ed),
        ["CANCELLED", "CANCELLED"],
        "{}",
        pane(&ed, 1)
    );
}

#[test]
fn cp_receiver_imports_a_competitive_companion_task() {
    use std::io::{Read, Write};
    if crate::procs::find_on_path("python3").is_none() {
        eprintln!("skipped: no python3");
        return;
    }
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let (jtx, jrx) = std::sync::mpsc::channel();
    plugins.set_jobs(crate::procs::Jobs::new(move |o, id, e| {
        jtx.send((o, id, e)).is_ok()
    }));
    // A free port.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    keys(&mut ed, &mut plugins, "space c p h q");
    ed.set_option_text(Scope::Global, "cp-port", &port.to_string())
        .unwrap();
    ed.set_option_text(Scope::Global, "cp-open-on-receive", "false")
        .unwrap();
    keys(&mut ed, &mut plugins, "space c p i");
    let started = std::time::Instant::now();
    while !ed.message().contains("receiving on") {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{}",
            ed.message()
        );
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    // Competitive Companion's POST, from another thread.
    let body = r#"{"name":"A. Hello","group":"Codeforces - Round 1","url":"https://codeforces.com/contest/1/problem/A","timeLimit":1000,"memoryLimit":256,"tests":[{"input":"1\n","output":"1\n"}],"batch":{"id":"b1","size":1}}"#;
    let client = std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "POST / HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    });
    while !client.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{}",
            ed.message()
        );
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    let answer = client.join().unwrap();
    assert!(answer.starts_with("HTTP/1.0 200"), "{answer}");
    let dir = home.join("cp/A.-Hello");
    assert_eq!(fs::read_to_string(dir.join("tests/1.in")).unwrap(), "1\n");
    let meta = fs::read_to_string(dir.join(".cptui/problem.toml")).unwrap();
    assert!(
        meta.contains("url = \"https://codeforces.com/contest/1/problem/A\""),
        "{meta}"
    );
    assert!(
        ed.message().contains("imported A. Hello"),
        "{}",
        ed.message()
    );
    // The browser extension's solutions: matched to the problem by its URL;
    // an image-only one saved, its OCR's error beside it (no secret here).
    let png = "iVBORw0KGgo="; // the PNG signature, 8 bytes
    let body = format!(
        r#"{{"problem":{{"platform":"Codeforces","contest_id":1,"index":"a","title":"Hello"}},"files":[{{"submission_id":42,"handle":"tourist","ext":"cpp","source":"int main(){{}}"}},{{"submission_id":43,"handle":"x","image_base64":"{png}","image_mime":"image/png"}}]}}"#
    );
    let client = std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "POST /solutions HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nOrigin: chrome-extension://abc\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    });
    let solutions = dir.join("solutions");
    while !client.is_finished() || !solutions.join("x_43.ocr-error.txt").exists() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{}",
            ed.message()
        );
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(client.join().unwrap().starts_with("HTTP/1.0 202"));
    assert_eq!(
        fs::read_to_string(solutions.join("tourist_42.cpp")).unwrap(),
        "int main(){}"
    );
    assert_eq!(
        fs::read(solutions.join("x_43.png")).unwrap(),
        b"\x89PNG\r\n\x1a\n"
    );
    // A browser page of another site is refused.
    let refused = std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "POST /solutions HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\n{{}}").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    });
    while !refused.is_finished() {
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(refused.join().unwrap().starts_with("HTTP/1.0 403"));
    let wait = |ed: &mut Editor, plugins: &mut Plugins, what: &str| {
        let since = std::time::Instant::now();
        while !ed.message().contains(what) {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "{}",
                ed.message()
            );
            while let Ok((o, id, e)) = jrx.try_recv() {
                plugins.job_event(o, id, e);
            }
            pump(ed, plugins);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // Regression: a bridge that dies unasked (the output cap kills a
    // long-lived job) is said, not silently gone.
    let bridge = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|e| {
            let e = e.ok()?;
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let cmd = fs::read(e.path().join("cmdline")).ok()?;
            let needle = format!("--port\0{port}\0");
            cmd.windows(needle.len())
                .any(|w| w == needle.as_bytes())
                .then_some(pid)
        })
        .next()
        .expect("the bridge's process");
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &bridge.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait(&mut ed, &mut plugins, "stopped unexpectedly");
    // Started again; stopped and at once started again, the old bridge's
    // late exit does not take the new one's place.
    keys(&mut ed, &mut plugins, "space c p i");
    wait(&mut ed, &mut plugins, "receiving on");
    keys(&mut ed, &mut plugins, "space c p x space c p i");
    wait(&mut ed, &mut plugins, "receiving on");
    for _ in 0..50 {
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    keys(&mut ed, &mut plugins, "space c p ?");
    assert!(
        ed.message().contains("receiving on port"),
        "{}",
        ed.message()
    );
    keys(&mut ed, &mut plugins, "space c p x");
    assert_eq!(ed.message(), "cp: receiver stopped");
    keys(&mut ed, &mut plugins, "space c p ?");
    assert_eq!(ed.message(), "cp: receiver stopped");
}

/// The CP plugin's pure parts, as cptui has them: names, the judge,
/// base64.
#[test]
fn cp_names_judging_and_base64_match_cptui() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = fs::canonicalize(dir.path()).unwrap().join("cpt");
    fs::create_dir(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"cpt\"\napi = 1\n").unwrap();
    for m in ["config", "storage", "runner", "util"] {
        let src = match m {
            "config" => include_str!("../../../../plugins/cp/config.luau"),
            "storage" => include_str!("../../../../plugins/cp/storage.luau"),
            "runner" => include_str!("../../../../plugins/cp/runner.luau"),
            _ => include_str!("../../../../plugins/cp/util.luau"),
        };
        fs::write(pkg.join(format!("{m}.luau")), src).unwrap();
    }
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local S, R, U = require("./storage"), require("./runner"), require("./util")
        local function eq(a, b, what)
            if a ~= b then error(what .. ": " .. tostring(a) .. " ~= " .. tostring(b)) end
        end
        eq(S.sanitize("B. Full Problem Name"), "B.-Full-Problem-Name", "sanitize")
        eq(S.sanitize("Été!"), "t", "non-ASCII, then the ends stripped")
        eq(S.problem_id("A. Foo"), "A", "id")
        eq(S.problem_id("C1 - Bar"), "C1", "id with a digit")
        eq(S.contest_name("Codeforces - Codeforces Round 999"), "Codeforces-Round-999", "contest")
        eq(R.compare("1 2\n3\n", "1 2  \r\n3\n\n"), "AC", "whitespace")
        eq(R.compare("1 2 3", "1\n2\n3"), "AC", "tokens")
        eq(R.compare("1", "2"), "WA", "wrong")
        eq(U.base64_decode("aGVsbG8="), "hello", "base64")
        eq(U.base64_decode("aGk="), "hi", "base64 padding")
        eq(U.base64_decode("a"), nil, "not base64")
        eq(U.base64_decode(""), "", "empty")
        eq(U.base64_decode("AA=="), "\0", "one byte")
        eq(U.base64_decode("aG=k"), nil, "padding inside")
        eq(U.base64_decode("aGk=aGk="), nil, "padding before the end")
        eq(U.base64_decode("a*k="), nil, "not an alphabet byte")
        eq(U.base64_decode("/+8="), "\255\239", "high bytes")
        -- Regression: a large image (here 1.2 MB) fits the plugin heap
        -- and is decoded in pieces between pauses.
        local pauses = 0
        local big = U.base64_decode(string.rep("QUJD", 400000), function() pauses += 1 end)
        eq(#big, 1200000, "large")
        eq(string.sub(big, -6), "ABCABC", "large end")
        eq(pauses, 6, "paused between pieces")
        local meta = S.decode_meta(S.encode_meta({ id = "A", name = "x \"q\"", source = "main.py", time_limit_ms = 1000 }))
        eq(meta.name, "x \"q\"", "meta round trip")
        eq(meta.time_limit_ms, 1000, "meta int")
        ed:notify("ok")"#,
    )
    .unwrap();
    let mut ed = editor();
    // The large decode's time is the pauses' to bound (an unoptimized
    // test build is slow); its memory stays the default heap's.
    ed.set_option_text(Scope::Global, "plugin-command-ms", "10000")
        .unwrap();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    assert_eq!(ed.message(), "ok");
}
