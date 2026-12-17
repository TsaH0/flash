//! `ed:pick`.

use super::*;

#[test]
fn a_task_picks_an_item_and_gets_its_own_table_back() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("p");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"p\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local item = ed:pick({ title = "Fruit", items = {
                    { text = "apple", value = 1 },
                    { text = "cherry", detail = "red", value = 3, preview = "a\nstone" },
                } })
                ed:notify(item and (item.text .. " " .. item.value) or "none")
            end)
        end)
        ed:command("outside", "", function(ed)
            local ok, e = pcall(ed.pick, ed, { items = {} })
            ed:notify(tostring(e):match("only in a task") or tostring(e))
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.picker_title(), "Fruit");
    keys(&mut ed, &mut plugins, "c h e");
    assert_eq!(
        ed.picker_preview_text().map(|t| t.to_string()).as_deref(),
        Some("a\nstone")
    );
    keys(&mut ed, &mut plugins, "ret");
    assert_eq!(ed.message(), "cherry 3");
    // Escape answers nil.
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "esc");
    assert_eq!(ed.message(), "none");
    ed.run_named("outside", &Context::default());
    assert_eq!(ed.message(), "only in a task");
}
