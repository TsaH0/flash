//! A plugin's picker (Stage 13c D5): `ed:pick{title, items}` in a task
//! opens the editor's picker over the plugin's items (matching and keys
//! as every picker's) and waits; accepting an item answers its index,
//! and any other close (escape, another picker, an unload) answers none.

use super::{Editor, Effects, IoAnswer, Owner};
use crate::picker::{PickTarget, PickerId, PickerItem, PickerKind};
use crate::text::Text;

/// Items one plugin picker holds, at most.
pub const MAX_PICK_ITEMS: usize = 100_000;

/// One plugin item: its row's text, a detail after it, a preview.
#[derive(Debug, Clone, Default)]
pub struct PickSpec {
    pub text: String,
    pub detail: String,
    pub preview: Option<Text>,
    /// The language its preview is highlighted in (Stage 13e).
    pub language: Option<String>,
}

/// The plugin picker open now: whose, and what it answers.
#[derive(Debug, Clone)]
pub(crate) struct PluginPick {
    picker: PickerId,
    owner: Owner,
    ticket: u64,
    title: String,
    previews: Vec<Option<Text>>,
    /// Each item's preview language, and the highlights made so far (an
    /// item asked for once).
    languages: Vec<Option<String>>,
    highlights: std::collections::HashMap<usize, Vec<crate::syntax::SyntaxSpan>>,
    asked: std::collections::HashSet<usize>,
}

impl Editor {
    /// Opens a picker titled `title` over `items` for `owner`'s `ticket`
    /// (an open picker is replaced). In a macro replay, or past
    /// [`MAX_PICK_ITEMS`], it answers none at once.
    pub fn ask_plugin_pick(
        &mut self,
        owner: Owner,
        ticket: u64,
        title: &str,
        items: Vec<PickSpec>,
    ) -> Effects {
        if self.replaying() || items.len() > MAX_PICK_ITEMS || self.owners.check(owner).is_err() {
            self.plugin_io_answer(owner, ticket, IoAnswer::Pick(None));
            return Effects::default();
        }
        let mut previews = Vec::with_capacity(items.len());
        let mut languages = Vec::with_capacity(items.len());
        let rows = items
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                previews.push(item.preview);
                languages.push(item.language);
                PickerItem {
                    label: item.text,
                    detail: item.detail,
                    target: PickTarget::Plugin(i),
                }
            })
            .collect();
        let fx = self.acting_as(owner, |ed| ed.open_picker(PickerKind::Plugin, rows));
        if let Some(p) = self.picker.as_ref() {
            self.plugin_pick = Some(PluginPick {
                picker: p.id(),
                owner,
                ticket,
                title: title.to_owned(),
                previews,
                languages,
                highlights: std::collections::HashMap::new(),
                asked: std::collections::HashSet::new(),
            });
        }
        fx
    }

    /// The open picker's title: a plugin's, else its kind's.
    pub fn picker_title(&self) -> &str {
        let Some(p) = self.picker.as_ref() else {
            return "";
        };
        match self.plugin_pick.as_ref() {
            Some(pick) if pick.picker == p.id() => &pick.title,
            _ => p.kind().title(),
        }
    }

    /// The current row's preview, for a plugin picker's item that has one.
    pub fn picker_preview_text(&self) -> Option<&Text> {
        let p = self.picker.as_ref()?;
        let pick = self
            .plugin_pick
            .as_ref()
            .filter(|pick| pick.picker == p.id())?;
        match p.item(p.cursor())?.target {
            PickTarget::Plugin(i) => pick.previews.get(i)?.as_ref(),
            _ => None,
        }
    }

    /// The current row's preview highlights, for a plugin item (Stage 13e).
    pub fn picker_preview_text_spans(&self) -> &[crate::syntax::SyntaxSpan] {
        let Some((pick, i)) = self.current_plugin_item() else {
            return &[];
        };
        pick.highlights.get(&i).map_or(&[], Vec::as_slice)
    }

    fn current_plugin_item(&self) -> Option<(&PluginPick, usize)> {
        let p = self.picker.as_ref()?;
        let pick = self
            .plugin_pick
            .as_ref()
            .filter(|pick| pick.picker == p.id())?;
        match p.item(p.cursor())?.target {
            PickTarget::Plugin(i) => Some((pick, i)),
            _ => None,
        }
    }

    /// The highlight job for the current plugin item's preview, if it
    /// names a language and was not asked for yet.
    pub(crate) fn plugin_preview_job(&mut self) -> Option<crate::picker::PreviewJob> {
        let (pick, i) = self.current_plugin_item()?;
        if pick.asked.contains(&i) {
            return None;
        }
        let text = pick.previews.get(i)?.clone()?;
        if text.byte_len() > crate::picker::PREVIEW_HIGHLIGHT_MAX_BYTES {
            return None;
        }
        let named = pick.languages.get(i)?.clone()?;
        let picker = pick.picker;
        let language = self.preview_language(None, Some(&named))?;
        if let Some(pick) = self.plugin_pick.as_mut() {
            pick.asked.insert(i);
        }
        Some(crate::picker::PreviewJob {
            picker,
            path: std::path::PathBuf::new(),
            language: Some(language),
            text: Some((i, text)),
        })
    }

    /// A plugin item's preview highlighted.
    pub(crate) fn plugin_preview_done(
        &mut self,
        picker: PickerId,
        item: usize,
        spans: Vec<crate::syntax::SyntaxSpan>,
    ) -> Effects {
        let Some(pick) = self.plugin_pick.as_mut().filter(|p| p.picker == picker) else {
            return Effects::default();
        };
        pick.highlights.insert(item, spans);
        Effects {
            picker: true,
            ..Effects::default()
        }
    }

    /// The plugin picker `picker` ended: `chosen` is answered (none for a
    /// close), once.
    pub(crate) fn end_plugin_pick(&mut self, picker: PickerId, chosen: Option<usize>) {
        if let Some(pick) = self.plugin_pick.take_if(|pick| pick.picker == picker) {
            self.plugin_io_answer(pick.owner, pick.ticket, IoAnswer::Pick(chosen));
        }
    }
}
