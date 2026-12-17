//! The plugin host in the app.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flash_core::{Context, Editor, Owner, PluginOp, Scope, Text};

use super::*;

mod agent;
mod cp;
mod editor_api;
mod explorer;
mod files;
mod flash_session;
mod format;
mod git;
mod mail;
mod multibuffer;
mod network;
mod noctalia;
mod notes;
mod packages;
mod pick;
mod programs;
mod rainbow;
mod soak;
mod statusline;
mod terminal;
mod todo;
mod trouble;
mod which_key;

fn editor() -> Editor {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    ed
}

#[test]
fn init_path_prefers_the_cli() {
    assert_eq!(
        init_path_from(
            Some("x.luau".into()),
            Some("/xdg".into()),
            Some("/h".into())
        ),
        Some(PathBuf::from("x.luau"))
    );
}

#[test]
fn init_path_follows_xdg_then_home() {
    assert_eq!(
        init_path_from(None, Some("/xdg".into()), Some("/h".into())),
        Some(PathBuf::from("/xdg/flash/init.luau"))
    );
    assert_eq!(
        init_path_from(None, Some("".into()), Some("/h".into())),
        Some(PathBuf::from("/h/.config/flash/init.luau"))
    );
    assert_eq!(init_path_from(None, None, None), None);
}

#[test]
fn limits_follow_the_options() {
    let mut ed = editor();
    assert_eq!(limits_from(&ed), flash_plugin::Limits::default());
    for (name, value) in [
        ("plugin-memory-mib", "32"),
        ("plugin-command-ms", "5"),
        ("plugin-hook-ms", "2"),
    ] {
        ed.set_option_text(Scope::Global, name, value).unwrap();
    }
    assert_eq!(
        limits_from(&ed),
        flash_plugin::Limits {
            memory: 32 << 20,
            command_budget: Duration::from_millis(5),
            hook_budget: Duration::from_millis(2),
        }
    );
}

#[test]
fn a_missing_init_script_makes_no_vm() {
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(Path::new("/nonexistent/flash/init.luau")));
    assert!(plugins.host().is_none());
    assert_eq!(ed.message(), "");
    plugins.load_init(&mut ed, None);
    assert!(plugins.host().is_none());
}

#[test]
fn a_broken_init_script_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.luau");
    for (source, says) in [
        ("local x = ", "init: cannot load:"),
        ("error('nope')", "init: "),
        ("while true do end", "init: interrupted"),
    ] {
        fs::write(&init, source).unwrap();
        let mut ed = editor();
        let mut plugins = Plugins::default();
        plugins.load_init(&mut ed, Some(&init));
        assert!(ed.message().starts_with(says), "{source}: {}", ed.message());
        assert_eq!(
            plugins.host().map(|h| h.names().count()),
            Some(0),
            "{source}"
        );
    }
}

#[test]
fn init_loads_its_plugins_through_serve() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("init.luau"),
        r#"local ed = ... ed:load_plugin("p.luau")"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("p.luau"),
        r#"local ed = ... ed:command("p-hello", "", function(ed) ed:notify("hi") end)"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&dir.path().join("init.luau")));
    for request in ed.take_requests() {
        if let flash_core::Request::Plugin { by, op } = request {
            plugins.serve(&mut ed, by, op);
        }
    }
    ed.run_named("p-hello", &Context::default());
    assert_eq!(ed.message(), "hi");
}

#[test]
fn listing_or_unloading_with_no_vm_makes_none() {
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::List);
    assert_eq!(ed.message(), "no plugins loaded");
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload { name: "x".into() },
    );
    assert_eq!(ed.message(), "no plugin \"x\"");
    assert!(plugins.host().is_none());
}

#[test]
fn reload_through_the_app_reads_the_edited_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("init.luau"),
        r#"local ed = ... ed:load_plugin("p.luau")"#,
    )
    .unwrap();
    let p = dir.path().join("p.luau");
    fs::write(
        &p,
        r#"local ed = ... ed:command("v", "", function(ed) ed:notify("1") end)"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&dir.path().join("init.luau")));
    let serve = |plugins: &mut Plugins, ed: &mut Editor| {
        for request in ed.take_requests() {
            if let flash_core::Request::Plugin { by, op } = request {
                plugins.serve(ed, by, op);
            }
        }
    };
    serve(&mut plugins, &mut ed);
    fs::write(
        &p,
        r#"local ed = ... ed:command("v", "", function(ed) ed:notify("2") end)"#,
    )
    .unwrap();
    ed.run_named(
        "plugin-reload",
        &Context {
            arg: Some("p"),
            ..Context::default()
        },
    );
    serve(&mut plugins, &mut ed);
    assert_eq!(ed.message(), "reloaded p");
    ed.run_named("v", &Context::default());
    assert_eq!(ed.message(), "2");
}

#[test]
fn reload_when_its_load_message_is_still_showing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("init.luau"),
        r#"local ed = ... ed:load_plugin("p.luau")"#,
    )
    .unwrap();
    let p = dir.path().join("p.luau");
    fs::write(
        &p,
        r#"local ed = ... ed:notify("hi") ed:command("v", "", function(ed) ed:notify("1") end)"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&dir.path().join("init.luau")));
    let serve = |plugins: &mut Plugins, ed: &mut Editor| {
        let mut fx = flash_core::Effects::default();
        for request in ed.take_requests() {
            if let flash_core::Request::Plugin { by, op } = request {
                fx = fx.or(plugins.serve(ed, by, op));
            }
        }
        fx
    };
    serve(&mut plugins, &mut ed);
    assert_eq!(ed.message(), "hi");
    fs::write(
        &p,
        r#"local ed = ... ed:notify("hi") ed:command("v", "", function(ed) ed:notify("2") end)"#,
    )
    .unwrap();
    ed.run_named(
        "plugin-reload",
        &Context {
            arg: Some("p"),
            ..Context::default()
        },
    );
    let fx = serve(&mut plugins, &mut ed);
    assert!(fx.needs_redraw(), "{fx:?}");
    ed.run_named("v", &Context::default());
    assert_eq!(ed.message(), "2");
}

/// An editor that knows the bundled plugins, with `config` applied, and
/// its plugins started (no init script).
fn started(config: Option<&str>) -> (Editor, Plugins) {
    let mut ed = editor();
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (ed, plugins)
}

/// Serves plugin work until none is left: resumes, file requests (here,
/// at once), plugin requests; returns the opens queued.
fn pump(ed: &mut Editor, plugins: &mut Plugins) -> Vec<PathBuf> {
    let mut opened = Vec::new();
    // Each round serves one wait of each task; it stops when none is left.
    for _ in 0..1024 {
        plugins.resume_due(ed);
        let mut any = false;
        for r in ed.take_requests() {
            match r {
                flash_core::Request::PluginIo { by, ticket, op } => {
                    any = true;
                    plugins.serve_io(ed, by, ticket, op, None);
                }
                flash_core::Request::Plugin { by, op } => {
                    any = true;
                    plugins.serve(ed, by, op);
                }
                flash_core::Request::Open { path, .. } => opened.push(path),
                // The I/O worker's reload, played here.
                flash_core::Request::Reload { doc, path, force } => {
                    any = true;
                    let loaded = flash_core::file::load(&path);
                    ed.reloaded(doc, path, force, loaded);
                }
                // Saves written here, as the I/O worker would.
                r @ flash_core::Request::Save { .. } => {
                    any = true;
                    crate::requests::execute(
                        ed,
                        r,
                        &mut Vec::new(),
                        &crate::requests::Settings::default(),
                    )
                    .unwrap();
                }
                // The terminal host, as the main loop routes it.
                flash_core::Request::TerminalInput { doc, bytes } => {
                    plugins.terminal_write(doc, bytes);
                }
                flash_core::Request::TerminalClose { doc } => plugins.terminal_close(doc),
                // The picker worker, played here.
                flash_core::Request::PickerMatch(job) => {
                    any = true;
                    if let Some(done) = crate::picker::run_match(&job) {
                        ed.picker_matched(done);
                    }
                }
                _ => {}
            }
        }
        if !any && !plugins.has_work(ed) {
            break;
        }
    }
    opened
}

fn keys(ed: &mut Editor, plugins: &mut Plugins, notation: &str) -> Vec<PathBuf> {
    let mut opened = Vec::new();
    for k in flash_core::parse_sequence(notation).unwrap() {
        ed.handle(&flash_core::Event::Key(k));
        opened.extend(pump(ed, plugins));
    }
    opened
}

/// The text of pane `i` (1-based) of the first panel.
fn pane(ed: &Editor, i: usize) -> String {
    let shown = ed.panels().next().expect("a panel");
    let view = shown.panes[i - 1].0;
    let doc = ed.view(view).unwrap().doc();
    ed.document(doc).unwrap().text().to_string()
}

fn header(ed: &Editor) -> String {
    ed.panels()
        .next()
        .map(|p| p.header.to_owned())
        .unwrap_or_default()
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The signs in the focused view's document: (line, sign), by line.
fn signs(ed: &Editor) -> Vec<(usize, char)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let mut list: Vec<(usize, char)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let sign = doc.markers().decor(m.id)?.sign?;
            Some((doc.text().line_of_offset(m.start).unwrap(), sign.ch))
        })
        .collect();
    list.sort_unstable();
    list
}

/// A fake `claude -p --input-format stream-json ...`: for each prompt it
/// streams a reply, "edits" `file` (writes "two"), reports a failed Bash
/// call and ends the turn; a prompt saying "slow" waits 10 s before its
/// end (to be stopped). Its arguments go to `args.txt`.
fn fake_claude(dir: &Path, file: &Path) -> PathBuf {
    let script = dir.join("fake-claude");
    let f = file.display();
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/args.txt"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{dir}/stdin.txt"
  echo '{{"type":"system","subtype":"init","session_id":"s-1","model":"fake-model"}}'
  echo '{{"type":"stream_event","event":{{"type":"message_start","message":{{"id":"m1"}}}}}}'
  echo '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"I will "}}}}}}'
  echo '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"edit it."}}}}}}'
  echo '{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"I will edit it."}}]}}}}'
  printf 'two\n' > "{f}"
  echo '{{"type":"assistant","message":{{"id":"m2","content":[{{"type":"tool_use","id":"t1","name":"Edit","input":{{"file_path":"{f}","old_string":"one","new_string":"two"}}}}]}}}}'
  echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}}}'
  echo '{{"type":"assistant","message":{{"id":"m3","content":[{{"type":"tool_use","id":"t2","name":"Bash","input":{{"command":"false"}}}}]}}}}'
  echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t2","content":"exit 1","is_error":true}}]}}}}'
  echo '{{"type":"assistant","message":{{"id":"m4","content":[{{"type":"text","text":"Done."}}]}}}}'
  case "$line" in *slow*) sleep 10 ;; esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.0123,"num_turns":3,"session_id":"s-1"}}'
done
"#,
            dir = dir.display()
        ),
    )
    .unwrap();
    std::process::Command::new("chmod")
        .args(["+x", &script.display().to_string()])
        .status()
        .unwrap();
    script
}

/// Job events as the test runner forwards them.
type JobEvents = std::sync::mpsc::Receiver<(Owner, u64, flash_core::procjob::JobEvent)>;

/// An editor with `a.txt` ("one\n") open and the bundled plugins, the
/// agent granted `run:<fake>`, a real job runner; and its job events.
fn agent_session() -> (
    tempfile::TempDir,
    PathBuf,
    PathBuf,
    Editor,
    Plugins,
    JobEvents,
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let file = t.join("a.txt");
    fs::write(&file, "one\n").unwrap();
    let fake = fake_claude(&t, &file);
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{}\"]\n",
            fake.display(),
            t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    ed.opened(file.clone(), flash_core::file::load(&file));
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_jobs(crate::procs::Jobs::new(move |o, id, e| {
        tx.send((o, id, e)).is_ok()
    }));
    plugins.load_init(&mut ed, None);
    (dir, t, fake, ed, plugins, rx)
}

/// A vault with Home.md and Idea.md, Home open, notes granted the vault.
fn notes_session() -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::write(
        t.join("Home.md"),
        "# Home\nSee [[Idea]] and [[Missing]] #proj\n- [ ] a task\n",
    )
    .unwrap();
    fs::write(
        t.join("Idea.md"),
        "# Idea\nback to [[Home|home]] #proj #other\n",
    )
    .unwrap();
    fs::create_dir_all(t.join(".obsidian")).unwrap();
    fs::write(t.join(".obsidian/Hidden.md"), "[[Home]]").unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.notes]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
            t = t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    ed.opened(
        t.join("Home.md"),
        flash_core::file::load(&t.join("Home.md")),
    );
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (dir, t, ed, plugins)
}

/// The focused document's text.
fn focused_text(ed: &Editor) -> String {
    ed.view_document(ed.focus().unwrap())
        .unwrap()
        .1
        .text()
        .to_string()
}

/// The focused document's styled ranges: (text, scope), sorted.
fn styled(ed: &Editor) -> Vec<(String, String)> {
    let (_, d) = ed.view_document(ed.focus().unwrap()).unwrap();
    let text = d.text().to_string();
    let mut out: Vec<(String, String)> = d
        .markers()
        .iter()
        .filter_map(|m| {
            let scope = ed.scope_name(m.decoration?)?.to_owned();
            Some((text[m.start..m.end].to_owned(), scope))
        })
        .collect();
    out.sort();
    out
}

/// An executable shell script at `path`.
fn script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    std::process::Command::new("chmod")
        .args(["+x", &path.display().to_string()])
        .status()
        .unwrap();
}

/// The bundled plugins, mail granted a fake notmuch (canned JSON; its
/// calls logged) and a fake sendmail (keeps what it is given), and
/// loaded with its options pointed at them.
fn mail_session() -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mail");
    let notmuch = t.join("notmuch");
    script(
        &notmuch,
        &format!(
            "#!/bin/sh\necho \"$@\" >> {t}/notmuch.log\ncase \"$1\" in\n\
             search) cat {d}/search.json ;;\nshow) cat {d}/show.json ;;\ntag) ;;\n\
             *) echo \"no $1\" >&2; exit 1 ;;\nesac\n",
            t = t.display(),
            d = data.display()
        ),
    );
    let sendmail = t.join("sendmail");
    script(
        &sendmail,
        &format!(
            "#!/bin/sh\necho \"$@\" >> {t}/sendargs\ncat > {t}/sent.eml\n",
            t = t.display()
        ),
    );
    let mut ed = Editor::new(160, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins]\nenabled = [\"mail\"]\n[plugins.mail]\nallow = [\"run:{}\", \"run:{}\"]\n",
            notmuch.display(),
            sendmail.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(""), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    // Loaded (a key with no action), then pointed at the fakes.
    ed.run_named(
        "mail-do",
        &Context {
            arg: Some("none"),
            ..Context::default()
        },
    );
    pump(&mut ed, &mut plugins);
    for (name, value) in [
        ("mail-program", notmuch.display().to_string()),
        ("mail-send", sendmail.display().to_string()),
        ("mail-from", "Me <me@here>".to_owned()),
    ] {
        ed.set_option_text(flash_core::Scope::Global, name, &value)
            .unwrap();
    }
    (dir, t, ed, plugins)
}

/// Pumps plugin work and job events until `done` holds (or 5 s pass).
fn until(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<(Owner, u64, flash_core::procjob::JobEvent)>,
    done: impl Fn(&Editor) -> bool,
) {
    let start = std::time::Instant::now();
    while !done(ed) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{} / {:?}",
            ed.message(),
            ed.panels().next().map(|_| pane(ed, 1))
        );
        pump(ed, plugins);
        while let Ok((o, id, e)) = rx.try_recv() {
            plugins.job_event(o, id, e);
        }
        // Timers due now (a plugin's `ed:after(0, ...)`).
        ed.tick_at(ed.now());
        pump(ed, plugins);
        std::thread::sleep(Duration::from_millis(2));
    }
}

type WatchRx = std::sync::mpsc::Receiver<(Owner, u64, Vec<flash_core::fsjob::WatchEvent>)>;

/// Writes an executable `sh` script `name` into `dir`.
fn stub(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// The focused buffer's text.
fn buffer_text(ed: &Editor) -> String {
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.document(doc).unwrap().text().to_string()
}

fn toast_texts(ed: &Editor) -> Vec<String> {
    ed.toasts().iter().map(|t| t.text.to_string()).collect()
}

fn diagnose(ed: &mut Editor, doc: flash_core::DocumentId, items: &[(usize, usize, &str, &str)]) {
    use flash_core::lsp::{Diagnostic, Diagnostics, Severity};
    let d = ed.document(doc).unwrap();
    let batch = Diagnostics {
        doc,
        session: 7,
        attachment: d.lsp_attachment().unwrap_or(0),
        revision: d.revision(),
        items: items
            .iter()
            .map(|&(start, end, severity, message)| Diagnostic {
                start,
                end,
                severity: match severity {
                    "error" => Severity::Error,
                    "warning" => Severity::Warning,
                    "info" => Severity::Info,
                    _ => Severity::Hint,
                },
                message: message.into(),
            })
            .collect(),
        dropped: 0,
    };
    ed.lsp_diagnostics(batch);
}
