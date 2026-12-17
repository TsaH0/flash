//! The rows under the views: the status line, the prompt and the echo area.

use flash_core::theme::{Style, UiStyles};
use flash_core::{
    Document, Editor, Layout, OptionId, OptionValue, Prompt, Selection, ViewId, key_name,
};

use super::cells::{put_text, text_width};
use super::cmdline;
use super::gutter::clip_display;
use super::shape;
use crate::emit::CursorState;
use crate::grid::Grid;

/// What the rows under the views need from the frame.
pub(super) struct Bottom {
    pub(super) cursor: Option<(u16, u16)>,
    pub(super) size: (u16, u16),
    pub(super) latency_ns: u64,
    pub(super) use_layout: bool,
}

/// The rows under the views: the status line, and the prompt (or, with
/// `echo-area`, the echo area's message) on the last row; where the
/// cursor goes (the prompt's, else the focused view's). `top`: a
/// minibuffer's first row, the prompt's when the prompt is open; the
/// status line goes right above it.
pub(super) fn draw_bottom(
    grid: &mut Grid,
    editor: &Editor,
    b: &Bottom,
    ui: &UiStyles,
    appearance: Option<&flash_core::CmdlineAppearance>,
    top: Option<u16>,
) -> Option<CursorState> {
    let focus = editor.focus();
    let (width, height) = b.size;
    let last = height - 1;
    let echo = editor.echo_area();
    let status_row = match top {
        Some(top) => top.checked_sub(1),
        None if echo => last.checked_sub(1),
        None if editor.prompt().is_some() => None,
        None => Some(last),
    };
    if let Some(row) = status_row {
        draw_status_row(grid, editor, b, row, ui);
    }
    if let Some(prompt) = editor.prompt() {
        return Some(draw_prompt_row(
            grid,
            editor,
            prompt,
            appearance,
            (width, top.unwrap_or(last)),
            ui,
        ));
    }
    if echo && top.is_none() {
        // The echo area: the editor's message, else the diagnostic under
        // the cursor, else blank.
        grid.fill(0, last, width, ui.prompt);
        let message = focus.map_or_else(
            || first_line(editor.message()).to_owned(),
            |v| echo_text(editor, v),
        );
        let cells = text_width(&message).min(usize::from(width)) as u16;
        put_text(grid, 0, last, cells, &message, 0, ui.prompt);
    }
    b.cursor.map(|(x, y)| CursorState {
        x,
        y,
        shape: shape(editor.cursor_shape(focus)),
    })
}

/// The prompt on `row`: its label (or the plugin's prefix, in
/// `ui.prompt.label`), the input, a plugin's placeholder, and the
/// editor's message right-aligned; the cursor's place.
fn draw_prompt_row(
    grid: &mut Grid,
    editor: &Editor,
    prompt: &Prompt,
    appearance: Option<&flash_core::CmdlineAppearance>,
    (width, bottom): (u16, u16),
    ui: &UiStyles,
) -> CursorState {
    let focus = editor.focus();
    let (line, at) = cmdline::prompt_text(prompt, appearance);
    let cols = usize::from(width);
    let skip = if at >= cols { at + 1 - cols } else { 0 };
    grid.fill(0, bottom, width, ui.prompt);
    put_text(grid, 0, bottom, width, &line, skip, ui.prompt);
    // The label (or the plugin's prefix) in `ui.prompt.label`.
    if skip == 0 {
        let label = appearance
            .and_then(|a| a.prefix.as_deref())
            .unwrap_or_else(|| prompt.label());
        let label = label.trim_end();
        let cells = text_width(label).min(cols) as u16;
        put_text(grid, 0, bottom, cells, label, 0, ui.prompt_label);
    }
    // A plugin's placeholder after the cursor of an empty command.
    if prompt.input().is_empty()
        && matches!(prompt.kind(), flash_core::PromptKind::Command)
        && let Some(hint) = appearance.and_then(|a| a.placeholder.as_deref())
    {
        let x = (at - skip + 1).min(cols);
        let room = (cols - x).min(text_width(hint));
        let dim = Style {
            attributes: flash_core::theme::Attributes::DIM,
            ..Style::default()
        };
        put_text(
            grid,
            x as u16,
            bottom,
            room as u16,
            hint,
            0,
            ui.prompt.patch(dim),
        );
    }
    // What the editor says while the prompt is open (a pattern that does
    // not compile, a lost origin), right-aligned after the input, which
    // keeps its cells and the cursor.
    let message = first_line(editor.message());
    let used = text_width(&line).saturating_sub(skip).min(cols);
    let room = cols.saturating_sub(used + PROMPT_GAP);
    if !message.is_empty() && room > 0 {
        let cells = text_width(message).min(room);
        let x = (cols - cells) as u16;
        put_text(grid, x, bottom, cells as u16, message, 0, ui.prompt);
    }
    CursorState {
        x: (at - skip).min(cols - 1) as u16,
        y: bottom,
        shape: shape(editor.cursor_shape(focus)),
    }
}

/// The focused view's status line on `row`: the plugin's layout, else
/// the plain line.
fn draw_status_row(
    grid: &mut Grid,
    editor: &Editor,
    b: &Bottom,
    row: u16,
    ui: &UiStyles,
) -> Option<()> {
    let (width, _) = b.size;
    let (use_layout, latency_ns) = (b.use_layout, b.latency_ns);
    let focus = editor.focus()?;
    let (view, doc) = editor.view_document(focus)?;
    let selection = doc.selection(focus)?;
    let head = editor.cursor_position(focus);
    let (line, column) = view
        .cursor()
        .filter(|_| use_layout && view.layout().revision() == doc.revision())
        .filter(|c| Some(c.offset) == head)
        .copied()
        .or_else(|| Layout::locate_from_start(view.layout().config(), doc.text(), head?))
        .map_or((0, 0), |c| (c.line, c.column));
    let show_latency =
        editor.option(OptionId::STATUS_LATENCY, None) == Some(OptionValue::Bool(true));
    if editor.has_statusline_provider() {
        let ctx = build_statusline_context(
            editor,
            focus,
            doc,
            selection,
            (line, column),
            show_latency.then_some(latency_ns),
            usize::from(width),
        );
        if let Some(layout) = editor.render_statusline_layout(&ctx) {
            draw_plugin_statusline(grid, row, width, &layout, ui.statusline);
        } else {
            let status = status_line(
                editor,
                focus,
                doc,
                selection,
                (line, column),
                show_latency.then_some(latency_ns),
                usize::from(width),
            );
            grid.fill(0, row, width, ui.statusline);
            put_text(grid, 0, row, width, &status, 0, ui.statusline);
        }
    } else {
        let status = status_line(
            editor,
            focus,
            doc,
            selection,
            (line, column),
            show_latency.then_some(latency_ns),
            usize::from(width),
        );
        grid.fill(0, row, width, ui.statusline);
        put_text(grid, 0, row, width, &status, 0, ui.statusline);
    }
    Some(())
}

/// A document's name for the status and separator lines.
pub(super) fn document_name(editor: &Editor, doc: &Document) -> String {
    let modified = if doc.is_modified() { " [+]" } else { "" };
    format!("{}{modified}", display_name(editor, doc))
}

/// A document's name as the status line shows it: its path (relative to
/// Flash's working directory when under it, as Helix shows it), else its
/// own name (`*compilation*`), else scratch. Shared with the GUI.
pub fn display_name(editor: &Editor, doc: &Document) -> String {
    doc.path()
        .map(|p| display_path(editor, p).display().to_string())
        .or_else(|| doc.name().map(str::to_owned))
        .unwrap_or_else(|| "[scratch]".to_owned())
}

/// `path` relative to Flash's working directory when under it (and not
/// the directory itself), else `path`.
pub fn display_path<'a>(editor: &Editor, path: &'a std::path::Path) -> &'a std::path::Path {
    editor
        .working_dir()
        .and_then(|dir| path.strip_prefix(dir).ok())
        .filter(|rel| !rel.as_os_str().is_empty())
        .unwrap_or(path)
}

/// Builds the snapshot passed to a plugin-owned statusline provider.
fn build_statusline_context(
    editor: &Editor,
    view: ViewId,
    doc: &Document,
    selection: &Selection,
    (line, column): (usize, usize),
    latency_ns: Option<u64>,
    width: usize,
) -> flash_core::StatuslineContext {
    let mode = editor
        .modes()
        .info(editor.input_mode())
        .map_or_else(String::new, |m| m.name.to_owned());
    let mut pending = String::new();
    for &key in editor
        .keymap()
        .pending()
        .iter()
        .chain(editor.awaiting_keys())
    {
        if !pending.is_empty() {
            pending.push(' ');
        }
        pending.push_str(&key_name(key));
    }
    let (errors, warnings) = editor
        .view(view)
        .map(|v| editor.diagnostic_counts(v.doc()))
        .unwrap_or((0, 0));
    // With `echo-area` on, the message is on the row below instead.
    let message = match editor.message() {
        _ if editor.echo_area() => String::new(),
        "" => editor
            .diagnostic_at(view)
            .map_or_else(String::new, |(severity, message)| {
                format!("{}: {}", severity.name(), first_line(message))
            }),
        message => message.to_owned(),
    };
    let language = editor
        .language_name(editor.view(view).map(|v| v.doc()).unwrap_or_default())
        .map(str::to_owned);
    flash_core::StatuslineContext {
        mode,
        pending,
        recording: editor.recording().map(|r| r.to_string()),
        count: editor.count().map(std::num::NonZeroUsize::get),
        document: display_name(editor, doc),
        modified: doc.is_modified(),
        line: line + 1,
        column: column + 1,
        cursors: selection.ranges().len(),
        latency_us: latency_ns.map(|ns| ns / 1_000),
        errors,
        warnings,
        message,
        language,
        segments: editor.segment_texts().map(str::to_owned).collect(),
        width,
        vars: editor
            .global_vars()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    }
}

/// Renders a three-zone styled statusline layout produced by a WASM/Luau plugin.
fn draw_plugin_statusline(
    grid: &mut Grid,
    row: u16,
    width: u16,
    layout: &flash_core::StatuslineLayout,
    base: Style,
) {
    let bar_style = base.patch(Style {
        fg: layout.bar_fg.map_or(
            flash_core::theme::Color::Reset,
            flash_core::ColorSpec::to_color,
        ),
        bg: layout.bar_bg.map_or(
            flash_core::theme::Color::Reset,
            flash_core::ColorSpec::to_color,
        ),
        attributes: flash_core::theme::Attributes::default(),
    });
    grid.fill(0, row, width, bar_style);

    let total_w = usize::from(width);
    let first_left_w = layout
        .left
        .first()
        .map_or(0, |s| text_width(&s.text))
        .min(total_w);
    let right_w: usize = layout.right.iter().map(|s| text_width(&s.text)).sum();
    let rx_start = total_w.saturating_sub(right_w).max(first_left_w);
    // Reserve room for the center before drawing the remainder of the
    // left zone. A long document path must not hide the notification.
    let center_w: usize = layout.center.iter().map(|s| text_width(&s.text)).sum();
    let gap = if center_w == 0 { 0 } else { 2 };
    let left_end = rx_start.saturating_sub(center_w + gap).max(first_left_w);

    let mut lx = 0;
    for span in &layout.left {
        if lx >= left_end {
            break;
        }
        let remaining = left_end - lx;
        let st = span.to_style(bar_style);
        let w = text_width(&span.text);
        if w > remaining {
            let clipped = clip_display(&span.text, remaining);
            put_text(grid, lx as u16, row, remaining as u16, &clipped, 0, st);
            lx = left_end;
            break;
        }
        put_text(grid, lx as u16, row, w as u16, &span.text, 0, st);
        lx += w;
    }

    // Keep the end of the right zone visible (typically the position).
    let mut rx = total_w;
    for span in layout.right.iter().rev() {
        if rx == rx_start {
            break;
        }
        let full = text_width(&span.text);
        let w = full.min(rx - rx_start);
        rx -= w;
        let st = span.to_style(bar_style);
        put_text(grid, rx as u16, row, w as u16, &span.text, full - w, st);
    }

    let start = (lx + gap).min(rx_start);
    let mut cx = start + (rx_start - start).saturating_sub(center_w) / 2;
    for span in &layout.center {
        let remaining = rx_start - cx;
        if remaining == 0 {
            break;
        }
        let text = first_line(&span.text);
        let w = text_width(text);
        let st = span.to_style(bar_style);
        if w > remaining {
            let clipped = clip_display(text, remaining);
            put_text(grid, cx as u16, row, remaining as u16, &clipped, 0, st);
            break;
        }
        put_text(grid, cx as u16, row, w as u16, text, 0, st);
        cx += w;
    }
}

/// What the editor says for `view`: its message, else the diagnostic under
/// the cursor, on one line.
fn echo_text(editor: &Editor, view: ViewId) -> String {
    match first_line(editor.message()) {
        "" => editor
            .diagnostic_at(view)
            .map_or_else(String::new, |(severity, message)| {
                format!("{}: {}", severity.name(), first_line(message))
            }),
        message => message.to_owned(),
    }
}

fn status_line(
    editor: &Editor,
    view: ViewId,
    doc: &Document,
    selection: &Selection,
    (line, column): (usize, usize),
    latency_ns: Option<u64>,
    width: usize,
) -> String {
    let n = selection.ranges().len();
    let cursors = if n == 1 {
        String::new()
    } else {
        format!("  {n} cursors")
    };
    // The input mode, and keys or a count typed so far.
    let mode = editor
        .modes()
        .info(editor.input_mode())
        .map_or_else(String::new, |m| m.name.to_uppercase());
    let mut pending = String::new();
    // A macro being recorded, as Helix's `[@]`.
    if let Some(register) = editor.recording() {
        pending.push_str(&format!(" [{register}]"));
    }
    if let Some(count) = editor.count() {
        pending.push_str(&format!(" {count}"));
    }
    // A key sequence, or the keys of a command waiting for its argument
    // (`f`, `r`).
    for &key in editor
        .keymap()
        .pending()
        .iter()
        .chain(editor.awaiting_keys())
    {
        pending.push(' ');
        pending.push_str(&key_name(key));
    }
    let latency = latency_ns.map_or_else(String::new, |ns| format!("  {} µs", ns / 1_000));
    // With no other message, the diagnostic under the cursor; with
    // `echo-area` on, both are on the row below instead.
    let message = if editor.echo_area() {
        String::new()
    } else {
        echo_text(editor, view)
    };
    let sep = editor.statusline_separator().as_str();
    let sep_w = text_width(sep);
    let diag_badge = if editor.statusline_diagnostics() {
        let (errs, warns) = editor
            .view(view)
            .map(|v| editor.diagnostic_counts(v.doc()))
            .unwrap_or((0, 0));
        match (errs, warns) {
            (0, 0) => String::new(),
            (e, 0) => format!("{sep}✖ {e}"),
            (0, w) => format!("{sep}▲ {w}"),
            (e, w) => format!("{sep}✖ {e} ▲ {w}"),
        }
    } else {
        String::new()
    };
    let mut status = format!(
        "{mode}{pending}{sep}{}{cursors}{sep}{}:{}{latency}{diag_badge}",
        document_name(editor, doc),
        line + 1,
        column + 1,
    );
    // Plugins' segments, in order while they fit beside the message, which
    // keeps its room: the rest are dropped.
    let reserved = if message.is_empty() {
        0
    } else {
        sep_w + text_width(&message)
    };
    let mut used = text_width(&status);
    for segment in editor.segment_texts() {
        let w = sep_w + text_width(segment);
        if used + w + reserved > width {
            break;
        }
        status.push_str(sep);
        status.push_str(segment);
        used += w;
    }
    status.push_str(sep);
    status.push_str(&message);
    status
}

/// Blank cells between the prompt's input (and its cursor) and a
/// message drawn after it.
const PROMPT_GAP: usize = 2;

/// A message's first line: a multi-line diagnostic shows its headline on
/// the one-row status line.
pub(super) fn first_line(message: &str) -> &str {
    message.lines().next().unwrap_or("")
}

/// The prompt's text and the display column of its cursor.
pub(super) fn prompt_line(prompt: &Prompt) -> (String, usize) {
    let before = format!("{}{}", prompt.label(), &prompt.input()[..prompt.cursor()]);
    (
        format!("{}{}", prompt.label(), prompt.input()),
        text_width(&before),
    )
}
