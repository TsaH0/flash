//! The commands that move between cells and change them.

use flash_wasm_sdk as d;

use super::cells::{CellKind, ParsedCell, active_cell_index, parse_cells, sigs_of};
use super::state::{cur_cursor_line, notebook_doc_or_say, sync_cells, with_nb};
use super::view::refresh_decorations;

pub(super) fn jump_cell(delta: isize) {
    if notebook_doc_or_say().is_none() {
        return;
    }
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let target_idx = if delta > 0 {
        (cur_idx + 1).min(cells.len() - 1)
    } else {
        cur_idx.saturating_sub(1)
    };
    let target = &cells[target_idx];
    let pos = target.body_start_byte.min(text.len());
    d::selection_set(pos, pos);
    refresh_decorations(true);
    d::set_message(&format!(
        "Cell {}/{} ({})",
        target_idx + 1,
        cells.len(),
        target.kind.label()
    ));
}

pub(super) fn insert_cell(kind: CellKind, below: bool) {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let cur = &cells[cur_idx];

    let snippet = match kind {
        CellKind::Code => "# %% [code]\n\n",
        CellKind::Markdown => "# %% [markdown]\n# \n",
        CellKind::Raw => "# %% [raw]\n# \n",
    };

    if below {
        let insert_at = cur.end_byte.min(text.len());
        let needs_nl = insert_at > 0 && !text[..insert_at].ends_with('\n');
        let prefix = if needs_nl { "\n\n" } else { "\n" };
        let full = format!("{prefix}{snippet}");
        d::buffer_replace(insert_at, insert_at, &full);
        let body_offset = insert_at + prefix.len() + snippet.find('\n').unwrap_or(0) + 1;
        d::selection_set(body_offset, body_offset);
    } else {
        let insert_at = cur.start_byte.min(text.len());
        // A cell with no header gets one, or its text would join the
        // new cell's.
        let header = if cur.headless { "# %% [code]\n" } else { "" };
        let full = format!("{snippet}\n{header}");
        d::buffer_replace(insert_at, insert_at, &full);
        let body_offset = insert_at + snippet.find('\n').unwrap_or(0) + 1;
        d::selection_set(body_offset, body_offset);
    }
    // The cells' state follows them in the redraw.
    refresh_decorations(true);
    d::set_message(&format!("Inserted {} cell", kind.label()));
}

pub(super) fn delete_current_cell() {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    if cells.len() == 1 {
        const EMPTY: &str = "# %% [code]\n\n";
        d::buffer_replace(0, text.len(), EMPTY);
        d::selection_set(12, 12);
        // A new cell, not the old one emptied.
        let sigs = sigs_of(&parse_cells(EMPTY));
        with_nb(doc, |nb| nb.bury_all(sigs));
        refresh_decorations(true);
        d::set_message("Reset last notebook cell");
        return;
    }
    let cur = &cells[cur_idx];
    let start = cur.start_byte;
    let end = cur.end_byte.min(text.len());
    d::buffer_replace(start, end, "");
    let next_pos = start.min(text.len().saturating_sub(end - start));
    d::selection_set(next_pos, next_pos);
    // The cell's state is set aside (an undo brings it back), the
    // others' follow their cells, in the redraw.
    refresh_decorations(true);
    d::set_message(&format!("Deleted cell {}", cur_idx + 1));
}

pub(super) fn toggle_current_cell_type() {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let cur = &cells[cur_idx];

    let next_kind = match cur.kind {
        CellKind::Code => CellKind::Markdown,
        CellKind::Markdown | CellKind::Raw => CellKind::Code,
    };

    let mut rebuilt = format!("# %% [{}]\n", next_kind.tag());
    if next_kind == CellKind::Code {
        rebuilt.push_str(&cur.source);
        if !rebuilt.ends_with('\n') {
            rebuilt.push('\n');
        }
    } else {
        for line in cur.source.lines() {
            if line.is_empty() {
                rebuilt.push_str("#\n");
            } else {
                rebuilt.push_str("# ");
                rebuilt.push_str(line);
                rebuilt.push('\n');
            }
        }
        if cur.source.is_empty() {
            rebuilt.push_str("# \n");
        }
    }
    if cur_idx + 1 < cells.len() {
        rebuilt.push('\n');
    }

    d::buffer_replace(cur.start_byte, cur.end_byte, &rebuilt);
    refresh_decorations(true);
    d::set_message(&format!(
        "Switched cell {} to {}",
        cur_idx + 1,
        next_kind.label()
    ));
}

pub(super) fn move_current_cell(delta: isize) {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.len() < 2 {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let target_idx = if delta < 0 {
        if cur_idx == 0 {
            return;
        }
        cur_idx - 1
    } else {
        if cur_idx + 1 >= cells.len() {
            return;
        }
        cur_idx + 1
    };

    // The two cells swap: only their text is replaced, the rest of the
    // notebook (and the blank line after them) stays as it is.
    let (upper, lower) = (
        &cells[cur_idx.min(target_idx)],
        &cells[cur_idx.max(target_idx)],
    );
    let block = |c: &ParsedCell| text[c.start_byte..c.end_byte].trim_end_matches('\n');
    let low = block(lower);
    let tail = &text[lower.start_byte + low.len()..lower.end_byte];
    // The text above the first header gets a header of its own, as it
    // goes below another cell.
    let up = if upper.headless {
        format!("# %% [code]\n{}", block(upper))
    } else {
        block(upper).to_owned()
    };
    let up = up.as_str();
    d::buffer_replace(
        upper.start_byte,
        lower.end_byte,
        &format!("{low}\n\n{up}{tail}"),
    );
    // The cursor goes with the cell, to its first line.
    let (at, moved) = if delta < 0 {
        (upper.start_byte, low)
    } else {
        (upper.start_byte + low.len() + 2, up)
    };
    let body = at + moved.find('\n').map_or(moved.len(), |i| i + 1);
    d::selection_set(body, body);
    // The two cells' state swaps with them, in the redraw.
    refresh_decorations(true);
    d::set_message(&format!("Moved cell to position {}", target_idx + 1));
}
