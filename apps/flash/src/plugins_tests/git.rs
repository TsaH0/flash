//! The git plugin: status, signs, hunks, blame and its service.

use super::*;

/// A repository with `a.txt` committed, then changed, and `b.txt` new;
/// an editor started in it.
fn git_session(config: Option<&str>) -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let repo = fs::canonicalize(dir.path()).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    git_in(&repo, &["config", "user.name", "Test"]);
    git_in(&repo, &["config", "user.email", "test@example.invalid"]);
    git_in(&repo, &["config", "commit.gpgsign", "false"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    git_in(&repo, &["add", "a.txt"]);
    git_in(&repo, &["commit", "-q", "-m", "first"]);
    fs::write(repo.join("a.txt"), "one\nchanged\n").unwrap();
    fs::write(repo.join("b.txt"), "bee\n").unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("x"), Some(repo.join("a.txt")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: repo.clone(),
        start: repo.clone(),
        trash: repo.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (dir, repo, ed, plugins)
}

#[test]
fn git_shows_the_status_stages_commits_and_branches() {
    let (_d, repo, mut ed, mut plugins) = git_session(None);
    keys(&mut ed, &mut plugins, "space g");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(
        pane(&ed, 1),
        "Unstaged (1)\n  M a.txt\nUntracked (1)\n  ?? b.txt",
        "{}",
        ed.message()
    );
    assert!(header(&ed).starts_with("main"), "{}", header(&ed));
    keys(&mut ed, &mut plugins, "j");
    assert!(
        pane(&ed, 2).contains("+changed"),
        "the diff: {}",
        pane(&ed, 2)
    );
    // Stage a.txt.
    keys(&mut ed, &mut plugins, "s");
    assert!(
        pane(&ed, 1).starts_with("Staged (1)\n  M a.txt"),
        "{}",
        pane(&ed, 1)
    );
    assert_eq!(
        git_in(&repo, &["diff", "--cached", "--name-only"]),
        "a.txt\n"
    );
    // Unstage it, stage it again.
    keys(&mut ed, &mut plugins, "g g j u");
    assert!(pane(&ed, 1).starts_with("Unstaged (1)"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "g g j s");
    // Commit with a message written in its dock.
    keys(&mut ed, &mut plugins, "c");
    assert_eq!(ed.panels().count(), 1, "the dock alone");
    keys(&mut ed, &mut plugins, "i s e c o n d esc C-c C-c");
    assert_eq!(
        git_in(&repo, &["log", "--format=%s", "-n", "1"]),
        "second\n",
        "{}",
        ed.message()
    );
    assert!(
        pane(&ed, 1).starts_with("Untracked (1)"),
        "{}",
        pane(&ed, 1)
    );
    // The log lists it.
    keys(&mut ed, &mut plugins, "l");
    assert!(
        pane(&ed, 1).contains("second") && pane(&ed, 1).contains("first"),
        "{}",
        pane(&ed, 1)
    );
    assert!(
        pane(&ed, 2).contains("a.txt"),
        "the commit's files: {}",
        pane(&ed, 2)
    );
    // A new branch from the branch list.
    keys(&mut ed, &mut plugins, "esc b");
    assert!(pane(&ed, 1).contains("* main"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "n f e a t ret");
    assert_eq!(
        git_in(&repo, &["branch", "--show-current"]),
        "feat\n",
        "{}",
        ed.message()
    );
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
}

#[test]
fn git_discards_only_after_asking() {
    let (_d, repo, mut ed, mut plugins) = git_session(None);
    keys(&mut ed, &mut plugins, "space g j X n");
    assert_eq!(
        fs::read_to_string(repo.join("a.txt")).unwrap(),
        "one\nchanged\n"
    );
    keys(&mut ed, &mut plugins, "X y");
    assert_eq!(
        fs::read_to_string(repo.join("a.txt")).unwrap(),
        "one\n",
        "{}",
        ed.message()
    );
}

#[test]
fn git_without_its_run_grant_says_so() {
    let (_d, _repo, mut ed, mut plugins) = git_session(Some("[plugins.git]\nallow = []\n"));
    keys(&mut ed, &mut plugins, "space g");
    assert!(
        ed.message().contains("may not run git") && ed.message().contains("run:git"),
        "{}",
        ed.message()
    );
}

/// A repository at `dir` (made if `repo`) with `a.txt` committed as
/// `committed`; an editor started there with `a.txt` open holding
/// `buffer`, and git loaded (its panel opened and closed).
fn signs_session(
    repo: bool,
    committed: &str,
    buffer: &str,
) -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(root.join("a.txt"), committed).unwrap();
    if repo {
        git_in(&root, &["init", "-q", "-b", "main"]);
        git_in(&root, &["config", "user.name", "Test"]);
        git_in(&root, &["config", "user.email", "test@example.invalid"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["add", "a.txt"]);
        git_in(&root, &["commit", "-q", "-m", "first"]);
    }
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(buffer), Some(root.join("a.txt")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space g q");
    assert_eq!(ed.panels().count(), 0);
    (dir, root, ed, plugins)
}

/// Past the signs' pause after an edit.
fn after_the_pause(ed: &mut Editor, plugins: &mut Plugins) {
    let later = ed
        .now()
        .saturating_add(std::time::Duration::from_millis(400));
    ed.tick_at(later);
    pump(ed, plugins);
}

#[test]
fn git_signs_mark_added_changed_and_removed_lines_and_follow_edits() {
    let (_d, _root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\nnew\n");
    // TWO changed; 4 removed below 3; new added.
    assert_eq!(
        signs(&ed),
        [(1, '~'), (2, '_'), (4, '+')],
        "{}",
        ed.message()
    );
    // A line opened above: the signs move with their lines at once, and
    // are worked out again after the pause.
    keys(&mut ed, &mut plugins, "g g i N esc");
    assert_eq!(signs(&ed), [(1, '~'), (2, '_'), (4, '+')]);
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), [(0, '~'), (1, '~'), (2, '_'), (4, '+')]);
}

#[test]
fn git_signs_see_the_index_after_staging() {
    let (_d, root, mut ed, mut plugins) = signs_session(true, "1\n2\n", "1\n2\n");
    assert_eq!(signs(&ed), []);
    // Saved and staged from the panel: the signs are against the index.
    keys(&mut ed, &mut plugins, "g g i X esc");
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), [(0, '~')]);
    fs::write(root.join("a.txt"), "X1\n2\n").unwrap();
    keys(&mut ed, &mut plugins, "space g j s q");
    assert_eq!(
        git_in(&root, &["diff", "--cached", "--name-only"]),
        "a.txt\n",
        "{}",
        ed.message()
    );
    assert_eq!(signs(&ed), [], "{}", ed.message());
}

#[test]
fn git_signs_outside_a_repository_are_none_and_say_nothing() {
    let (_d, _root, mut ed, mut plugins) = signs_session(false, "1\n", "1\nnew\n");
    assert_eq!(signs(&ed), []);
    keys(&mut ed, &mut plugins, "g g i N esc");
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), []);
    assert_eq!(ed.message(), "", "no error from the signs");
}

/// `model.luau`'s diff, hunks and signs, in a plugin that requires it.
#[test]
fn git_model_diffs_lines_and_reads_hunk_headers() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("model.luau"),
        include_str!("../../../../plugins/git/model.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local model = require("./model")
        local function show(hunks)
            if hunks == nil then
                return "nil"
            end
            local out = {}
            for _, h in ipairs(hunks) do
                out[#out + 1] = table.concat(h, ",")
            end
            return table.concat(out, " ")
        end
        local function signs(hunks)
            local out = {}
            for _, s in ipairs(model.signs(hunks)) do
                out[#out + 1] = s.line .. s.sign
            end
            return table.concat(out, " ")
        end
        local function lines(s)
            return string.split(s, "\n")
        end
        ed:command("go", "", function(ed)
            local r = {
                show(model.diff(lines("a\nb\nc"), lines("a\nb\nc"), 10)),
                show(model.diff(lines("a\nb\nc\nd\ne"), lines("a\nB\nc\ne\nf"), 10)),
                show(model.diff(lines("a\nb"), lines("x\na\nb"), 10)),
                show(model.diff(lines("a\nb"), lines("b"), 10)),
                show(model.diff(lines("a\nb\nc\nd"), lines("A\nb\nC\nd"), 1)),
                signs(model.diff(lines("a\nb"), lines("b"), 10)),
                signs(model.diff(lines("a\nb\nc\nd\ne"), lines("a\nB\nc\ne\nf"), 10)),
                show(model.hunks("@@ -2 +2 @@ a\n-b\n+B\n@@ -4 +3,0 @@\n-d\n@@ -5,0 +5,2 @@ e\n+f\n+g\n@@ -1 +0,0 @@\n-x\n")),
            }
            ed:notify(table.concat(r, "|"))
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        ed.message(),
        [
            // Equal: none.
            "",
            // b changed; d removed after c; f added at the end.
            "1,1,1,1 3,1,3,0 5,0,4,1",
            // An added first line.
            "0,0,0,1",
            // A removed first line.
            "0,1,0,0",
            // Past the limit.
            "nil",
            // Its sign on the first line.
            "0_",
            "1~ 2_ 4+",
            // git's headers as hunks: changed, removed, added, removed at
            // the top.
            "1,1,1,1 3,1,3,0 5,0,4,2 0,1,0,0",
        ]
        .join("|")
    );
}

/// The focused view's cursor line.
fn cursor_line(ed: &Editor) -> usize {
    let v = ed.focus().unwrap();
    let at = ed.selection(v).unwrap().primary().start();
    let doc = ed.view_document(v).unwrap().1;
    doc.text().line_of_offset(at).unwrap()
}

/// The end-of-line texts in the focused view's document: (line, text).
fn line_texts(ed: &Editor) -> Vec<(usize, String)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let mut list: Vec<(usize, String)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let (text, _) = doc.markers().decor(m.id)?.text.as_ref()?;
            Some((
                doc.text().line_of_offset(m.start).unwrap(),
                text.to_string(),
            ))
        })
        .collect();
    list.sort();
    list
}

#[test]
fn hunk_navigation_wraps() {
    let (_d, _root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\nnew\n");
    let mut seen = Vec::new();
    for _ in 0..4 {
        keys(&mut ed, &mut plugins, "] g");
        seen.push(cursor_line(&ed));
    }
    assert_eq!(seen, [1, 2, 4, 1], "{}", ed.message());
    keys(&mut ed, &mut plugins, "[ g");
    assert_eq!(cursor_line(&ed), 4);
}

#[test]
fn stage_hunk_with_unsaved_edits() {
    let (_d, root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n4\n5\nnew\n");
    assert_eq!(signs(&ed), [(1, '~'), (5, '+')]);
    // The buffer is not saved: the hunk's lines are the buffer's.
    keys(&mut ed, &mut plugins, "j space h s");
    assert_eq!(ed.message(), "git: staged the hunk");
    let cached = git_in(&root, &["diff", "--cached", "-U0"]);
    assert!(cached.contains("-2\n+TWO\n"), "{cached}");
    assert!(!cached.contains("+new"), "{cached}");
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "1\n2\n3\n4\n5\n"
    );
    // Signs against the index now: only the other hunk.
    assert_eq!(signs(&ed), [(5, '+')], "{}", ed.message());
    // The added last line too.
    keys(&mut ed, &mut plugins, "] g space h s");
    assert!(git_in(&root, &["diff", "--cached", "-U0"]).contains("+new\n"));
    assert_eq!(signs(&ed), []);
}

#[test]
fn reset_hunk_restores_the_index_lines_and_preview_shows_them() {
    let (_d, _root, mut ed, mut plugins) = signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\n");
    keys(&mut ed, &mut plugins, "j space h p");
    assert_eq!(pane(&ed, 1), "@@ -2,1 +2,1 @@\n-2\n+TWO");
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
    keys(&mut ed, &mut plugins, "space h r");
    assert_eq!(buffer_text(&ed), "1\n2\n3\n5\n", "{}", ed.message());
    // The removed line, from the line above it.
    keys(&mut ed, &mut plugins, "] g space h r");
    assert_eq!(buffer_text(&ed), "1\n2\n3\n4\n5\n", "{}", ed.message());
    keys(&mut ed, &mut plugins, "space h r");
    assert_eq!(ed.message(), "git: no hunk here");
}

/// Regression: reset read the whole buffer, refused past the plugin read
/// limit (1 MiB), so a hunk of a larger file could not be reset.
#[test]
fn reset_hunk_in_a_file_over_a_mebibyte() {
    let line = "x".repeat(99);
    let lines: Vec<String> = (0..12_000).map(|i| format!("{i:05}{line}")).collect();
    let committed = lines.join("\n") + "\n";
    assert!(committed.len() > 1 << 20);
    let mut changed = lines.clone();
    changed[5000] = "CHANGED".into();
    let buffer = changed.join("\n") + "\n";
    let (_d, root, mut ed, mut plugins) = signs_session(true, &committed, &buffer);
    // On disk too, as signs of a file this large come from `git diff` of
    // the file; an edit undone makes them again.
    fs::write(root.join("a.txt"), &buffer).unwrap();
    keys(&mut ed, &mut plugins, "i x esc u");
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), [(5000, '~')], "{}", ed.message());
    let v = ed.focus().unwrap();
    let at = buffer.find("CHANGED").unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space h r");
    assert!(buffer_text(&ed) == committed, "{}", ed.message());
}

#[test]
fn blame_line_toast_and_line_blame() {
    let (_d, _root, mut ed, mut plugins) = signs_session(true, "1\n2\n", "1\n2\nnew\n");
    keys(&mut ed, &mut plugins, "space h b");
    let toast = toast_texts(&ed).pop().unwrap_or_default();
    let (who, rest) = toast.split_once(", ").unwrap_or_default();
    assert_eq!(who, "Test", "{toast} {}", ed.message());
    assert_eq!(rest.len(), "YYYY-MM-DD: first".len(), "{toast}");
    assert!(rest.ends_with(": first"), "{toast}");
    // A line not committed yet.
    keys(&mut ed, &mut plugins, "j j space h b");
    assert_eq!(toast_texts(&ed).pop().unwrap(), "not committed yet");
    // Line blame: at the end of the line the cursor rests on, the signs
    // kept; gone when the cursor leaves it.
    keys(&mut ed, &mut plugins, "space u b");
    assert_eq!(ed.message(), "git: line blame on");
    assert_eq!(line_texts(&ed), [(2, "    not committed yet".to_string())]);
    assert_eq!(signs(&ed), [(2, '+')]);
    keys(&mut ed, &mut plugins, "k");
    assert_eq!(line_texts(&ed), []);
    assert_eq!(signs(&ed), [(2, '+')]);
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(line_texts(&ed).len(), 1);
    assert!(line_texts(&ed)[0].1.ends_with(": first"));
    keys(&mut ed, &mut plugins, "space u b");
    assert_eq!(line_texts(&ed), []);
}

#[test]
fn browse_without_grant_shows_url() {
    let (_d, root, mut ed, mut plugins) = signs_session(true, "1\n2\n", "1\n2\n");
    git_in(
        &root,
        &["remote", "add", "origin", "git@github.com:u/r.git"],
    );
    let sha = git_in(&root, &["rev-parse", "HEAD"]);
    keys(&mut ed, &mut plugins, "j space h B");
    assert_eq!(
        ed.message(),
        format!(
            "https://github.com/u/r/blob/{}/a.txt#L2  (allow run:xdg-open to open it)",
            sha.trim()
        )
    );
}

#[test]
fn git_service_counts() {
    let (_d, root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\nnew\nnewer\n");
    let p = root.join("p.luau");
    fs::write(
        &p,
        r#"local ed = ...
        ed:command("counts", "", function(ed)
            local c = ed:service("git").counts(ed, ed:focus())
            ed:notify(c.branch .. " +" .. c.added .. " ~" .. c.changed .. " -" .. c.removed)
        end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: p });
    ed.run_named("counts", &Context::default());
    assert_eq!(ed.message(), "main +2 ~1 -1");
}

/// `model.luau`'s helpers, in a plugin that requires it.
#[test]
fn git_model_patches_counts_dates_and_web_urls() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = fs::canonicalize(dir.path()).unwrap().join("gitm");
    fs::create_dir(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"gitm\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("model.luau"),
        include_str!("../../../../plugins/git/model.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local M = require("./model")
        local function eq(a, b, what)
            if a ~= b then error(what .. ": " .. tostring(a) .. " ~= " .. tostring(b)) end
        end
        local sha = "abc"
        eq(M.web_url("https://github.com/u/r.git\n", sha, "d/a.rs", 3), "https://github.com/u/r/blob/abc/d/a.rs#L3", "https")
        eq(M.web_url("git@github.com:u/r.git", sha, "a", 1), "https://github.com/u/r/blob/abc/a#L1", "scp")
        eq(M.web_url("ssh://git@gitlab.com:22/g/r.git", sha, "a", 1), "https://gitlab.com/g/r/-/blob/abc/a#L1", "ssh")
        eq(M.web_url("https://me:tok@codeberg.org/u/r/", sha, "a", 1), "https://codeberg.org/u/r/blob/abc/a#L1", "user")
        eq(M.web_url("/srv/git/r.git", sha, "a", 1), nil, "local")
        eq(M.date(0), "1970-01-01", "epoch")
        eq(M.date(1700000000), "2023-11-14", "date")
        eq(M.date(951782400), "2000-02-29", "leap")
        local a, c, r = M.counts({ { 1, 1, 1, 1 }, { 3, 1, 3, 0 }, { 5, 0, 4, 2 } })
        eq(a .. c .. r, "211", "counts")
        eq(M.patch("f", { "x", "y", "" }, { "x", "Y", "z", "" }, { 1, 1, 1, 2 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,2 @@\n-y\n+Y\n+z\n", "patch")
        eq(M.patch("f", { "x", "" }, { "x", "n", "" }, { 1, 0, 1, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,0 +2,1 @@\n+n\n", "added")
        -- Regression: the file's end. The buffer dropped the final
        -- newline: the last line is replaced, marked.
        local sp = function(t) return string.split(t, "\n") end
        eq(M.patch("f", sp("a\nb\n"), sp("a\nb"), { 2, 1, 2, 0 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n+b\n\\ No newline at end of file\n", "newline dropped")
        -- Neither has one: both last lines marked.
        eq(M.patch("f", sp("a\nb"), sp("a\nc"), { 1, 1, 1, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n", "no newlines")
        -- One added: the last line replaced, the old one marked.
        eq(M.patch("f", sp("a\nb"), sp("a\nb\n"), { 2, 0, 2, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n\\ No newline at end of file\n+b\n", "newline added")
        -- Mid-file, nothing changes.
        eq(M.patch("f", sp("a\nb\nc\n"), sp("a\nB\nc\n"), { 1, 1, 1, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n+B\n", "middle")
        eq(M.reset_text(sp("a\nb"), sp("a\nc\n"), { 1, 1, 1, 2 }), "a\nb", "reset to no newline")
        -- Regression: a reset reads only a window of the buffer (the
        -- whole text was over the plugin's 1 MiB read limit for a large
        -- file); it is the same edit as on the whole text, every case.
        local function starts(t)
            local out, at = { 0 }, 1
            while true do
                local nl = string.find(t, "\n", at, true)
                if nl == nil then
                    return out
                end
                out[#out + 1] = nl
                at = nl + 1
            end
        end
        local function apply(t, e)
            return e and (string.sub(t, 1, e[1]) .. e[3] .. string.sub(t, e[2] + 1)) or t
        end
        local cases = {
            { "a\nb", "a\nc\n", { 1, 1, 1, 2 } },
            { "a\nb\nc\n", "a\nB\nc\n", { 1, 1, 1, 1 } },
            { "x\ny\n", "x\nY\nz\n", { 1, 1, 1, 2 } },
            { "x\n", "x\nn\n", { 1, 0, 1, 1 } },
            { "a\nb\n", "a\nb", { 2, 1, 2, 0 } },
            { "a\nb", "a\nb\n", { 2, 0, 2, 1 } },
            { "a\nb\nc\n", "b\nc\n", { 0, 1, 0, 0 } },
            { "b\nc\n", "a\nb\nc\n", { 0, 0, 0, 1 } },
            { "a\nb\nc\nd\n", "a\nd\n", { 1, 2, 1, 0 } },
            { "a\nb\nc\n", "a\nb\nX\nY\n", { 2, 1, 2, 2 } },
        }
        for i, c in cases do
            local old, now, h = sp(c[1]), c[2], c[3]
            local whole = apply(now, M.edit(now, M.reset_text(old, sp(now), h)))
            local first, stop = M.reset_window(h, #sp(now))
            local s = starts(now)
            local from = s[first + 1]
            local to = stop and s[stop + 1] or #now
            local w = string.sub(now, from + 1, to)
            local e = M.reset_edit(old, w, first, h)
            local windowed = e and apply(now, { from + e[1], from + e[2], e[3] }) or now
            eq(windowed, whole, "window " .. i)
            eq(whole, c[1], "reset " .. i)
        end
        local e = M.edit("aé b", "aé c")
        eq(e[1] .. ":" .. e[2] .. ":" .. e[3], "4:5:c", "edit")
        e = M.edit("é", "è")
        eq(e[1] .. ":" .. e[2] .. ":" .. e[3], "0:2:è", "edit on a character")
        eq(M.edit("x", "x"), nil, "equal")
        eq(M.next_hunk({ { 1, 1, 1, 1 }, { 3, 1, 3, 0 } }, 1, 1), 2, "removed starts above")
        eq(M.next_hunk({ { 1, 1, 1, 1 }, { 3, 1, 3, 0 } }, 2, 1), 1, "wraps")
        eq(M.blame("0000000000000000000000000000000000000000 3 3 1\nauthor Not Committed Yet\nsummary x\n").committed, false, "uncommitted")
        ed:notify("ok")"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    assert_eq!(ed.message(), "ok");
}

/// A file opened by a relative path (`flash a.txt` in its directory) has
/// signs and a blame, as one opened by its full path.
#[test]
fn git_signs_and_blame_for_a_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(root.join("a.txt"), "1\n2\n").unwrap();
    git_in(&root, &["init", "-q", "-b", "main"]);
    git_in(&root, &["config", "user.name", "Test"]);
    git_in(&root, &["config", "user.email", "test@example.invalid"]);
    git_in(&root, &["config", "commit.gpgsign", "false"]);
    git_in(&root, &["add", "a.txt"]);
    git_in(&root, &["commit", "-q", "-m", "first"]);
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from("1\nTWO\n"), Some("a.txt".into()));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space g q");
    assert_eq!(signs(&ed), [(1, '~')], "{}", ed.message());
    keys(&mut ed, &mut plugins, "space h b");
    assert!(
        toast_texts(&ed)
            .pop()
            .unwrap_or_default()
            .ends_with(": first"),
        "{}",
        ed.message()
    );
}

/// Regression: past the signs' limits the hunks are the saved file's. With
/// an unsaved line above one, staging or resetting it would act on the
/// wrong lines of the buffer: both are refused until it is saved.
#[test]
fn hunks_of_the_saved_file_are_refused_while_the_buffer_is_unsaved() {
    // Over the 20,000 lines the Luau diff takes: `git diff` it is.
    let committed: String = (0..20_005).map(|i| format!("l{i}\n")).collect();
    let saved = committed.replace("l10000\n", "CHANGED\n");
    let (_d, root, mut ed, mut plugins) = signs_session(true, &committed, &saved);
    fs::write(root.join("a.txt"), &saved).unwrap();
    keys(&mut ed, &mut plugins, "space g q");
    // Clean: the saved file's hunk is the buffer's.
    after_the_pause(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let line_start = |ed: &Editor, n: usize| {
        let doc = ed.view_document(v).unwrap().1;
        doc.text().line_start(n).unwrap()
    };
    // An unsaved line above it.
    keys(&mut ed, &mut plugins, "g g O n e w esc");
    let at = line_start(&ed, 10_000);
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space h s");
    assert!(ed.message().contains("save it first"), "{}", ed.message());
    assert_eq!(git_in(&root, &["diff", "--cached"]), "");
    let before = buffer_text(&ed);
    keys(&mut ed, &mut plugins, "space h r");
    assert!(ed.message().contains("save it first"), "{}", ed.message());
    assert_eq!(buffer_text(&ed), before);
}

/// Regression: an edit while staging waits on git does not shift the lines
/// it stages: they are the buffer's at the hunk's revision.
#[test]
fn an_edit_while_staging_does_not_shift_the_staged_lines() {
    let (_d, root, mut ed, mut plugins) = signs_session(true, "1\n2\n3\n", "1\nTWO\n3\n");
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    keys(&mut ed, &mut plugins, "j space h s");
    // git runs on its threads: an edit lands before it answers.
    keys(&mut ed, &mut plugins, "g g O a b o v e esc");
    for _ in 0..10 {
        if ed.message() == "git: staged the hunk" {
            break;
        }
        let Ok(done) = rx.recv_timeout(Duration::from_secs(5)) else {
            break;
        };
        plugins.deliver(done.owner, done.ticket, done.answer);
        pump(&mut ed, &mut plugins);
    }
    assert_eq!(ed.message(), "git: staged the hunk");
    let cached = git_in(&root, &["diff", "--cached", "-U0"]);
    assert!(cached.contains("-2\n+TWO\n"), "{cached}");
    assert!(!cached.contains("above"), "{cached}");
}

/// Regression: staging and resetting at the end of a file whose final
/// newline differs, or that has none, through real git.
#[test]
fn hunks_at_the_end_of_a_file_without_a_final_newline() {
    // Committed without one; the last line changed in the buffer.
    let (_d, root, mut ed, mut plugins) = signs_session(true, "a\nb", "a\nc");
    keys(&mut ed, &mut plugins, "j space h s");
    assert_eq!(ed.message(), "git: staged the hunk");
    assert_eq!(git_in(&root, &["show", ":a.txt"]), "a\nc");
    // Committed with one; the buffer dropped it.
    let (_d, root, mut ed, mut plugins) = signs_session(true, "a\nb\n", "a\nb");
    keys(&mut ed, &mut plugins, "j space h s");
    assert_eq!(ed.message(), "git: staged the hunk");
    assert_eq!(git_in(&root, &["show", ":a.txt"]), "a\nb");
    // Reset puts the index's text back, final newline as it is there.
    let (_d, _root, mut ed, mut plugins) = signs_session(true, "a\nb", "a\nc\n");
    keys(&mut ed, &mut plugins, "j space h r");
    assert_eq!(buffer_text(&ed), "a\nb", "{}", ed.message());
}
