//! Markers through the editor: namespaces with owners, interned decoration
//! scopes, and markers added to, removed from, and cleared across
//! documents. The store itself is [`crate::marker`]; each document owns and
//! maps its markers.

use std::fmt;

use super::{DocumentId, Editor, Effects, Owner, ViewId};
use crate::marker::{MarkerError, MarkerId, MarkerSpec, Namespace, OnDelete, ScopeId};
use crate::theme::Style;
use crate::{Assoc, Range};

/// The namespace of the `mark` command's markers.
pub const MARK_NAMESPACE: &str = "mark";
/// The scope `mark` decorates with when not given one.
pub const MARK_SCOPE: &str = "ui.mark";

/// A registered namespace.
#[derive(Debug, Clone)]
pub(crate) struct NamespaceEntry {
    name: String,
    owner: Owner,
}

/// Why a marker operation was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerApiError {
    NoSuchDocument(DocumentId),
    NoSuchNamespace(Namespace),
    /// Another owner registered this name.
    NamespaceTaken {
        name: String,
        owner: Owner,
    },
    Marker(MarkerError),
    /// The owner was removed.
    Retired(Owner),
    /// A decoration's line is past the document's end.
    NoSuchLine(usize),
}

impl fmt::Display for MarkerApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchDocument(d) => write!(f, "no such document: {d:?}"),
            Self::NoSuchNamespace(n) => write!(f, "no such namespace: {}", n.get()),
            Self::NamespaceTaken { name, owner } => {
                write!(f, "namespace {name:?} belongs to owner {}", owner.get())
            }
            Self::Marker(e) => e.fmt(f),
            Self::Retired(o) => write!(f, "owner {} was removed", o.get()),
            Self::NoSuchLine(l) => write!(f, "no line {l} (lines are 0-based)"),
        }
    }
}

impl std::error::Error for MarkerApiError {}

impl Editor {
    /// Registers namespace `name` for `owner`, or returns it if `owner`
    /// already did. A removed namespace's ID stays invalid (its slot is
    /// reused under a new generation). Removing the owner
    /// ([`Editor::remove_owner`]) removes the namespace and its markers; a
    /// removed owner registers nothing.
    pub fn register_namespace(
        &mut self,
        name: &str,
        owner: Owner,
    ) -> Result<Namespace, MarkerApiError> {
        self.owners
            .check(owner)
            .map_err(|_| MarkerApiError::Retired(owner))?;
        if let Some(ns) = self.namespace(name) {
            let entry = self.namespaces.get(ns.0).expect("live");
            return if entry.owner == owner {
                Ok(ns)
            } else {
                Err(MarkerApiError::NamespaceTaken {
                    name: name.to_owned(),
                    owner: entry.owner,
                })
            };
        }
        let key = self
            .namespaces
            .insert(NamespaceEntry {
                name: name.to_owned(),
                owner,
            })
            .ok_or(MarkerApiError::Retired(owner))?;
        Ok(Namespace(key))
    }

    /// The registered namespace called `name`.
    pub fn namespace(&self, name: &str) -> Option<Namespace> {
        self.namespaces
            .iter()
            .find(|(_, e)| e.name == name)
            .map(|(key, _)| Namespace(key))
    }

    /// `ns`'s name and owner, if registered.
    pub fn namespace_info(&self, ns: Namespace) -> Option<(&str, Owner)> {
        self.namespaces
            .get(ns.0)
            .map(|e| (e.name.as_str(), e.owner))
    }

    /// The ID of theme scope `name` (interned; never removed).
    pub fn scope(&mut self, name: &str) -> ScopeId {
        match self.scopes.iter().position(|s| s == name) {
            Some(i) => ScopeId(i as u32),
            None => {
                self.scopes.push(name.to_owned());
                let style = self.resolve_scope_style(name);
                self.scope_styles.push(style);
                ScopeId((self.scopes.len() - 1) as u32)
            }
        }
    }

    /// [`scope`](Self::scope) for a name a plugin gave: interned names are
    /// never removed, so a plugin making new ones on every reload grew the
    /// editor without bound. At most 256 bytes, and at most 1024 names
    /// interned this way, over every plugin and reload; a name already
    /// interned (a built-in's, or one used before) is free.
    pub fn plugin_scope(&mut self, name: &str) -> Result<ScopeId, &'static str> {
        if name.len() > 256 {
            return Err("marker scope exceeds 256 bytes");
        }
        if let Some(i) = self.scopes.iter().position(|s| s == name) {
            return Ok(ScopeId(i as u32));
        }
        if self.plugin_scope_count >= 1024 {
            return Err("plugin marker scope limit reached");
        }
        self.plugin_scope_count += 1;
        Ok(self.scope(name))
    }

    /// The name of scope `id`.
    pub fn scope_name(&self, id: ScopeId) -> Option<&str> {
        self.scopes.get(id.0 as usize).map(String::as_str)
    }

    /// The theme's style for scope `id`: its own entry, else that of the
    /// nearest prefix (`syntax.function.method`, then `syntax.function`,
    /// then `syntax`), else plain. A field read: the table is rebuilt when
    /// the theme changes, so decorations and highlights follow reloads.
    pub fn scope_style(&self, id: ScopeId) -> Style {
        self.scope_styles
            .get(id.0 as usize)
            .copied()
            .unwrap_or_default()
    }

    /// `name`'s style with prefix fallback (see [`Editor::scope_style`]).
    fn resolve_scope_style(&self, name: &str) -> Style {
        let mut name = name;
        loop {
            if let Some(style) = self.theme.get(name) {
                return style;
            }
            match name.rfind('.') {
                Some(dot) => name = &name[..dot],
                None => return Style::default(),
            }
        }
    }

    /// Re-resolves every interned scope's style (the theme changed).
    pub(crate) fn refresh_scope_styles(&mut self) {
        let styles: Vec<Style> = self
            .scopes
            .iter()
            .map(|n| self.resolve_scope_style(n))
            .collect();
        self.scope_styles = styles;
    }

    /// Adds a marker to `doc` (see [`crate::marker`]); its namespace must
    /// be registered.
    pub fn add_marker(
        &mut self,
        doc: DocumentId,
        spec: MarkerSpec,
    ) -> Result<MarkerId, MarkerApiError> {
        self.check_namespace(spec.namespace)?;
        self.documents
            .get_mut(doc)
            .ok_or(MarkerApiError::NoSuchDocument(doc))?
            .add_marker(spec)
            .map_err(MarkerApiError::Marker)
    }

    /// Adds many markers to `doc`: all, or none.
    pub fn add_markers(
        &mut self,
        doc: DocumentId,
        specs: impl IntoIterator<Item = MarkerSpec>,
    ) -> Result<Vec<MarkerId>, MarkerApiError> {
        let specs: Vec<MarkerSpec> = specs.into_iter().collect();
        for spec in &specs {
            self.check_namespace(spec.namespace)?;
        }
        self.documents
            .get_mut(doc)
            .ok_or(MarkerApiError::NoSuchDocument(doc))?
            .add_markers(specs)
            .map_err(MarkerApiError::Marker)
    }

    /// Decorates lines of `doc`: for each `(line, decor)`, an empty marker
    /// at the line's start in `ns` (staying at the start when text is typed
    /// there, moving with its line), carrying `decor`. All or none; their
    /// IDs.
    pub fn decorate_lines(
        &mut self,
        doc: DocumentId,
        ns: Namespace,
        owner: Owner,
        items: Vec<(usize, crate::marker::Decor)>,
    ) -> Result<Vec<MarkerId>, MarkerApiError> {
        self.check_namespace(ns)?;
        let document = self
            .documents
            .get(doc)
            .ok_or(MarkerApiError::NoSuchDocument(doc))?;
        let text = document.text();
        let mut specs = Vec::with_capacity(items.len());
        for (line, _) in &items {
            let at = text
                .line_range(*line)
                .map_err(|_| MarkerApiError::NoSuchLine(*line))?
                .start;
            specs.push(MarkerSpec {
                start_gravity: Assoc::Before,
                end_gravity: Assoc::Before,
                ..MarkerSpec::new(at, at, ns, owner)
            });
        }
        let ids = self.add_markers(doc, specs)?;
        if let Some(d) = self.documents.get_mut(doc) {
            for (&id, (_, decor)) in ids.iter().zip(items) {
                d.set_marker_decor(id, decor);
            }
        }
        Ok(ids)
    }

    /// Makes the lines of each of `doc`'s markers `ids` one block, its
    /// first line the header in `scope` ([`crate::marker::Decor::block`]).
    pub fn set_blocks(&mut self, doc: DocumentId, ids: &[MarkerId], scope: crate::marker::ScopeId) {
        if let Some(d) = self.documents.get_mut(doc) {
            for &id in ids {
                let decor = crate::marker::Decor {
                    block: Some(scope),
                    ..Default::default()
                };
                d.set_marker_decor(id, decor);
            }
        }
    }

    /// Removes marker `id` from `doc`; whether it was there.
    pub fn remove_marker(&mut self, doc: DocumentId, id: MarkerId) -> bool {
        self.documents
            .get_mut(doc)
            .is_some_and(|d| d.remove_marker(id))
    }

    /// Removes every marker in namespace `ns` from every document; how
    /// many.
    pub fn clear_namespace(&mut self, ns: Namespace) -> usize {
        self.documents
            .values_mut()
            .map(|d| d.remove_markers_where(|m| m.namespace == ns))
            .sum()
    }

    /// Removes every marker in namespace `ns` from `doc`; how many (a
    /// plugin's `unmark`).
    pub fn clear_namespace_in(&mut self, doc: DocumentId, ns: Namespace) -> usize {
        self.documents
            .get_mut(doc)
            .map_or(0, |d| d.remove_markers_where(|m| m.namespace == ns))
    }

    /// Removes every marker `owner` made, from every document; how many.
    /// Its namespaces stay registered.
    pub fn clear_owner_markers(&mut self, owner: Owner) -> usize {
        self.documents
            .values_mut()
            .map(|d| d.remove_markers_where(|m| m.owner == owner))
            .sum()
    }

    /// Removes every marker `owner` made, and every marker in a namespace
    /// it registered, and those namespaces. Part of
    /// [`Editor::remove_owner`].
    pub(crate) fn remove_markers_of(&mut self, owner: Owner) -> usize {
        let owned: Vec<Namespace> = self
            .namespaces
            .iter()
            .filter(|(_, e)| e.owner == owner)
            .map(|(key, _)| Namespace(key))
            .collect();
        for ns in &owned {
            self.namespaces.remove(ns.0);
        }
        self.documents
            .values_mut()
            .map(|d| d.remove_markers_where(|m| m.owner == owner || owned.contains(&m.namespace)))
            .sum()
    }

    fn check_namespace(&self, ns: Namespace) -> Result<(), MarkerApiError> {
        match self.namespaces.get(ns.0) {
            Some(_) => Ok(()),
            None => Err(MarkerApiError::NoSuchNamespace(ns)),
        }
    }

    /// `mark [scope]`: a marker over each selection of `view`, in the
    /// `mark` namespace, decorated with `scope` (default `ui.mark`).
    /// Growing at neither end; removed when its text is deleted.
    pub(crate) fn mark_selections(&mut self, view: ViewId, scope: Option<&str>) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        let ns = match self.register_namespace(MARK_NAMESPACE, Owner::BUILTIN) {
            Ok(ns) => ns,
            Err(e) => return self.notify(e),
        };
        let name = scope.unwrap_or(MARK_SCOPE);
        let decoration = Some(if self.plugin_acting().is_some() {
            match self.plugin_scope(name) {
                Ok(scope) => scope,
                Err(e) => return self.notify(e),
            }
        } else {
            self.scope(name)
        });
        let ranges: Vec<Range> = match self.selection(view) {
            Some(s) => s.ranges().to_vec(),
            None => return Effects::default(),
        };
        let specs = ranges.iter().map(|r| MarkerSpec {
            start_gravity: Assoc::After,
            end_gravity: Assoc::Before,
            on_delete: OnDelete::Invalidate,
            decoration,
            ..MarkerSpec::new(r.start(), r.end(), ns, Owner::BUILTIN)
        });
        match self.add_markers(doc, specs) {
            Ok(ids) => {
                let n = ids.len();
                let mut fx = self.notify(format_args!(
                    "marked {n} selection{}",
                    if n == 1 { "" } else { "s" }
                ));
                fx.markers = true;
                fx
            }
            Err(e) => self.notify(e),
        }
    }

    /// `mark-clear`: removes every `mark` marker from every document (the
    /// built-ins' namespace only, never another owner's markers).
    pub(crate) fn mark_clear(&mut self) -> Effects {
        let n = self
            .namespace(MARK_NAMESPACE)
            .filter(|&ns| {
                self.namespace_info(ns)
                    .is_some_and(|(_, o)| o == Owner::BUILTIN)
            })
            .map_or(0, |ns| self.clear_namespace(ns));
        let mut fx = self.notify(format_args!(
            "cleared {n} mark{}",
            if n == 1 { "" } else { "s" }
        ));
        fx.markers = true;
        fx
    }
}
