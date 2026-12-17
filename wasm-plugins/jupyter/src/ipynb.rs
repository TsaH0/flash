//! `.ipynb` files (nbformat v4) as percent-format text and back.

use std::collections::HashMap;

use flash_wasm_sdk as d;
use serde::Deserialize;
use serde_json::{Value, json};

use super::cells::{CellKind, ParsedCell, parse_cells, sigs_of};
use super::state::{
    CellOutput, NOT_A_NOTEBOOK, Notebook, STATE, cur_doc, get_buf_path, is_notebook_buffer,
    sync_cells, with_nb,
};
use super::view::{refresh_decorations, schedule_refresh_in};

/// A new notebook's cells.
const NEW_NOTEBOOK: &str = "\
# %% [markdown]
# # New Notebook
# Edit markdown cells as `#` comments — saved cleanly to `.ipynb` without breaking Python highlighting.

# %% [code]
import sys
print('Python', sys.version.split()[0])
";

/// Shows the focused buffer as notebook cells. A `.ipynb` buffer's JSON
/// becomes `# %%` cells (an empty one, a new notebook's starting cells),
/// and its saves are claimed first, so every save (`:w`, `:wq`, save-all)
/// writes notebook JSON, never the cells. Another buffer already in
/// `# %%` form only gets the cell view.
pub(super) fn open_current_ipynb(notify_non_json: bool) {
    let Some(doc) = cur_doc() else {
        return;
    };
    if STATE.with(|st| st.borrow().notebooks.contains_key(&doc)) {
        refresh_decorations(true);
        if notify_non_json {
            d::set_message("Jupyter cell view active");
        }
        return;
    }
    let text = d::buffer_text();
    let path = get_buf_path().unwrap_or_default();
    let is_ipynb = path.ends_with(".ipynb");
    let trimmed = text.trim_start();

    let (cells_text, nb) = if trimmed.starts_with('{') {
        if !is_ipynb {
            if notify_non_json {
                d::notify(
                    "error",
                    "Notebook JSON in a buffer not named .ipynb: save it as .ipynb first",
                );
            }
            return;
        }
        match ipynb_json_to_percent(&text) {
            Ok(parsed) => parsed,
            Err(e) => {
                if notify_non_json {
                    d::notify("error", &format!("Invalid .ipynb JSON: {e}"));
                }
                return;
            }
        }
    } else if trimmed.is_empty() && is_ipynb {
        (NEW_NOTEBOOK.to_owned(), Notebook::new_default())
    } else {
        (text.clone(), Notebook::new_default())
    };

    if is_ipynb && d::claim_saves(doc) < 0 {
        d::notify(
            "error",
            "jupyter: could not take over this notebook's saves; left as JSON",
        );
        return;
    }
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        st.notebooks.insert(doc, nb);
        st.last_active_cell = None;
    });
    if cells_text != text {
        d::buffer_replace(0, text.len(), &cells_text);
        d::selection_set(0, 0);
    }
    d::set_buffer_language("python");
    d::set_buffer_var("jupyter.active", "1");
    // The label of the kernel the cells run on: a kernel picked already
    // (`:colab-use-as-kernel` too) keeps its own.
    if d::get_global_var("jupyter.kernel").is_none_or(|k| k.is_empty()) {
        let kernel = STATE.with(|st| st.borrow().kernel_short.clone());
        d::set_global_var("jupyter.kernel", &kernel);
    }
    // Drawn from a timer: on its own fuel, as a large notebook's
    // conversion takes much of one budget.
    schedule_refresh_in(0);
    if is_ipynb {
        d::notify(
            "info",
            "Opened Jupyter Notebook in cell view (saves write .ipynb JSON)",
        );
    } else if notify_non_json {
        d::set_message("Jupyter cell view active");
    }
}

/// Opens `name` (`.ipynb` added; `untitled.ipynb` by default) as a
/// notebook: a new file starts with a markdown and a code cell, and its
/// first save writes it.
pub(super) fn create_new_notebook(name: &str) {
    let path = if name.is_empty() {
        "untitled.ipynb".to_owned()
    } else if name.ends_with(".ipynb") {
        name.to_owned()
    } else {
        format!("{name}.ipynb")
    };
    // The buffer event that follows the open shows it as cells.
    if d::open_file(&path) {
        d::set_message(&format!("Opening notebook {path}…"));
    } else {
        d::notify("error", &format!("Could not open {path}"));
    }
}

/// A cell's `source` (a string, or the list of its lines), read straight
/// into one string: a notebook is mostly its sources, and a `Value` per
/// line, joined after, cost the interpreter several times as much.
#[derive(Default)]
struct Source(String);

impl<'de> serde::Deserialize<'de> for Source {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Source;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string or a list of strings")
            }
            fn visit_str<E>(self, s: &str) -> Result<Source, E> {
                Ok(Source(s.to_owned()))
            }
            fn visit_unit<E>(self) -> Result<Source, E> {
                Ok(Source::default())
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Source, A::Error> {
                let mut out = String::new();
                while seq.next_element_seed(AppendTo(&mut out))?.is_some() {}
                Ok(Source(out))
            }
        }
        de.deserialize_any(V)
    }
}

/// Appends one line of a [`Source`] to the string (a non-string item
/// adds nothing), with no string of its own.
struct AppendTo<'s>(&'s mut String);

impl<'de> serde::de::DeserializeSeed<'de> for AppendTo<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<(), D::Error> {
        de.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for AppendTo<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a string")
    }
    fn visit_str<E>(self, s: &str) -> Result<(), E> {
        self.0.push_str(s);
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
}

/// A `.ipynb` as far as the cell view reads it; the rest of each cell is
/// kept as it is (`Value`) for the save.
#[derive(Deserialize)]
struct IpynbFile {
    cells: Vec<IpynbCell>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    nbformat_minor: Option<Value>,
}

#[derive(Deserialize)]
struct IpynbCell {
    #[serde(default)]
    cell_type: Option<Value>,
    #[serde(default)]
    execution_count: Option<Value>,
    #[serde(default)]
    source: Source,
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    attachments: Option<Value>,
    #[serde(default)]
    outputs: Option<Value>,
}

fn ipynb_json_to_percent(raw: &str) -> Result<(String, Notebook), String> {
    let root: IpynbFile = serde_json::from_str(raw).map_err(|e| {
        if e.to_string().starts_with("missing field `cells`") {
            "missing `cells` array".to_owned()
        } else {
            e.to_string()
        }
    })?;
    let cells = &root.cells;
    let mut nb = Notebook {
        meta: root.metadata.clone().unwrap_or_else(|| json!({})),
        minor: root
            .nbformat_minor
            .as_ref()
            .and_then(Value::as_u64)
            .unwrap_or(4),
        ..Notebook::default()
    };
    let mut out = String::with_capacity(raw.len() / 2);
    for (idx, cell) in cells.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let kind_str = cell
            .cell_type
            .as_ref()
            .and_then(|v| v.as_str())
            .unwrap_or("code");
        let kind = match kind_str {
            "markdown" => CellKind::Markdown,
            "raw" => CellKind::Raw,
            _ => CellKind::Code,
        };
        let exec_count = cell
            .execution_count
            .as_ref()
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);

        if kind == CellKind::Code {
            if let Some(n) = exec_count {
                out.push_str(&format!("# %% [code] [{n}]\n"));
            } else {
                out.push_str("# %% [code]\n");
            }
        } else {
            out.push_str(&format!("# %% [{}]\n", kind.tag()));
        }

        let source = &cell.source.0;
        if kind == CellKind::Code {
            out.push_str(source);
            if !source.ends_with('\n') {
                out.push('\n');
            }
        } else {
            for line in source.lines() {
                if line.is_empty() {
                    out.push_str("#\n");
                } else {
                    out.push_str("# ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            if source.is_empty() {
                out.push_str("# \n");
            }
        }

        // What the cell text does not hold, kept for the save.
        let mut extra = serde_json::Map::new();
        for (key, v) in [
            ("id", &cell.id),
            ("metadata", &cell.metadata),
            ("attachments", &cell.attachments),
        ] {
            if let Some(v) = v {
                extra.insert(key.to_owned(), v.clone());
            }
        }
        if !extra.is_empty() {
            nb.extras.insert(idx, Value::Object(extra));
        }

        // Existing outputs: text shown in the cell view, all of it kept.
        if let Some(arr) = cell.outputs.as_ref().and_then(|v| v.as_array())
            && !arr.is_empty()
        {
            let mut stdout = String::new();
            let mut stderr = String::new();
            let mut is_error = false;
            for item in arr {
                let otype = item
                    .get("output_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match otype {
                    "stream" => {
                        let txt = extract_source(item.get("text"));
                        if item.get("name").and_then(|v| v.as_str()) == Some("stderr") {
                            stderr.push_str(&txt);
                        } else {
                            stdout.push_str(&txt);
                        }
                    }
                    "execute_result" | "display_data" => {
                        if let Some(plain) = item.get("data").and_then(|d| d.get("text/plain")) {
                            stdout.push_str(&extract_source(Some(plain)));
                            if !stdout.ends_with('\n') {
                                stdout.push('\n');
                            }
                        }
                    }
                    "error" => {
                        is_error = true;
                        let ename = item
                            .get("ename")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Error");
                        let evalue = item.get("evalue").and_then(|v| v.as_str()).unwrap_or("");
                        stderr.push_str(&format!("{ename}: {evalue}\n"));
                    }
                    _ => {}
                }
            }
            nb.outputs.insert(
                idx,
                CellOutput {
                    exec_count: exec_count.unwrap_or(0),
                    stdout,
                    stderr,
                    is_error,
                    ms: 0,
                    raw: Some(arr.clone()),
                },
            );
        }
        if let Some(n) = exec_count {
            nb.exec_counter = nb.exec_counter.max(n);
        }
    }

    if cells.is_empty() {
        out.push_str("# %% [code]\n\n");
    }
    Ok((out, nb))
}

fn extract_source(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn source_to_json_lines(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split_inclusive('\n').map(str::to_owned).collect()
}

/// `:nb-save [path]`: the editor's own save (a notebook's saves write its
/// JSON, see [`flash_on_save`]).
pub(super) fn save_current_notebook(arg_path: &str) {
    if !is_notebook_buffer() {
        d::notify("error", NOT_A_NOTEBOOK);
        return;
    }
    d::run_command("save", arg_path);
}

/// A cell's source as nbformat writes it: its lines, each with its `\n`.
struct SourceLines<'a>(&'a str);

impl serde::Serialize for SourceLines<'_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.collect_seq(self.0.split_inclusive('\n'))
    }
}

/// A cell as saved. Fields in key order: a `Value` object, as the save
/// wrote before, sorts its keys, and the file stays the same.
#[derive(serde::Serialize)]
struct SavedCell<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    attachments: Option<&'a Value>,
    cell_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_count: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<Value>,
    metadata: std::borrow::Cow<'a, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outputs: Option<std::borrow::Cow<'a, [Value]>>,
    source: SourceLines<'a>,
}

#[derive(serde::Serialize)]
struct SavedNotebook<'a> {
    cells: Vec<SavedCell<'a>>,
    metadata: &'a Value,
    nbformat: u32,
    nbformat_minor: u64,
}

/// The `.ipynb` JSON of `cells` with `nb`'s state, and the cell ids it
/// gave cells that had none.
fn notebook_json_of(
    nb: &Notebook,
    cells: &[ParsedCell],
) -> Result<(String, Vec<(usize, String)>), String> {
    // Cell ids (nbformat 4.5+): kept, or made unique and remembered, so
    // the next save writes the same ones.
    let mut new_ids: Vec<(usize, String)> = Vec::new();
    if nb.minor >= 5 {
        let mut taken: std::collections::HashSet<String> = nb
            .extras
            .values()
            .filter_map(|e| e.get("id").and_then(Value::as_str))
            .chain(nb.gone_ids())
            .map(str::to_owned)
            .collect();
        let mut n = 0usize;
        for cell in cells {
            let has = nb
                .extras
                .get(&cell.index)
                .is_some_and(|e| e.get("id").is_some_and(Value::is_string));
            if !has {
                let id = loop {
                    n += 1;
                    let id = format!("flash-{n}");
                    if taken.insert(id.clone()) {
                        break id;
                    }
                };
                new_ids.push((cell.index, id));
            }
        }
    }
    let made: HashMap<usize, &str> = new_ids.iter().map(|(i, id)| (*i, id.as_str())).collect();
    let empty = json!({});
    let mut saved = Vec::with_capacity(cells.len());
    for cell in cells {
        let extra = nb.extras.get(&cell.index);
        let id = (nb.minor >= 5)
            .then(|| {
                extra
                    .and_then(|e| e.get("id"))
                    .filter(|v| v.is_string())
                    .cloned()
                    .or_else(|| made.get(&cell.index).map(|id| json!(id)))
            })
            .flatten();
        let metadata = match extra.and_then(|e| e.get("metadata")) {
            Some(m) => std::borrow::Cow::Borrowed(m),
            None => std::borrow::Cow::Owned(empty.clone()),
        };
        let (execution_count, outputs, attachments) = if cell.kind == CellKind::Code {
            let out = nb.outputs.get(&cell.index);
            let exec_count = out
                .filter(|o| o.exec_count > 0)
                .map_or(Value::Null, |o| json!(o.exec_count));
            let outputs: std::borrow::Cow<'_, [Value]> = match out {
                Some(CellOutput { raw: Some(raw), .. }) => {
                    std::borrow::Cow::Borrowed(raw.as_slice())
                }
                Some(o) => {
                    let mut v = Vec::new();
                    if !o.stdout.is_empty() {
                        v.push(json!({
                            "output_type": "stream",
                            "name": "stdout",
                            "text": source_to_json_lines(&o.stdout),
                        }));
                    }
                    if !o.stderr.is_empty() {
                        v.push(json!({
                            "output_type": "stream",
                            "name": "stderr",
                            "text": source_to_json_lines(&o.stderr),
                        }));
                    }
                    std::borrow::Cow::Owned(v)
                }
                None => std::borrow::Cow::Owned(Vec::new()),
            };
            (Some(exec_count), Some(outputs), None)
        } else {
            (None, None, extra.and_then(|e| e.get("attachments")))
        };
        saved.push(SavedCell {
            attachments,
            cell_type: cell.kind.tag(),
            execution_count,
            id,
            metadata,
            outputs,
            source: SourceLines(&cell.source),
        });
    }
    let notebook = SavedNotebook {
        cells: saved,
        metadata: &nb.meta,
        nbformat: 4,
        nbformat_minor: nb.minor,
    };
    let mut serialized = serde_json::to_string_pretty(&notebook).map_err(|e| e.to_string())?;
    serialized.push('\n');
    Ok((serialized, new_ids))
}

/// Notebook `doc`'s `.ipynb` JSON for cell text `text`. Text that is
/// still notebook JSON (an undo past the cell view) is written as it is.
pub(super) fn notebook_json(doc: u64, text: &str) -> Result<String, String> {
    // (Only notebook JSON: a first cell of code can start with `{` too.)
    if text.trim_start().starts_with('{')
        && serde_json::from_str::<Value>(text)
            .is_ok_and(|v| v.get("cells").is_some_and(Value::is_array))
    {
        return Ok(text.to_owned());
    }
    let cells = parse_cells(text);
    sync_cells(doc, &sigs_of(&cells));
    // Read in place: a notebook's state holds every output it opened
    // with (images too), which a copy per save would clone.
    let (serialized, new_ids) = STATE.with(|st| {
        let st = st.borrow();
        let default;
        let nb = match st.notebooks.get(&doc) {
            Some(nb) => nb,
            None => {
                default = Notebook::new_default();
                &default
            }
        };
        notebook_json_of(nb, &cells)
    })?;

    if !new_ids.is_empty() {
        with_nb(doc, |nb| {
            for (index, id) in new_ids {
                let extra = nb.extras.entry(index).or_insert_with(|| json!({}));
                if let Some(obj) = extra.as_object_mut() {
                    obj.insert("id".into(), json!(id));
                }
            }
        });
    }
    Ok(serialized)
}
