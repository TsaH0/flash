//! `core.ui` (ADR-020): declarative surfaces for any runtime's plugins.
//!
//! - `open_surface(spec) -> panel`: `spec` is `{kind = "float" | "dock",
//!   side? = "bottom" | "left" | "right", width?, height?, title?,
//!   header?, footer?, focus? = true, tree}`. A dock is `height` rows deep
//!   (a bottom dock) or `width` columns wide (a side one): cells, or a
//!   percentage as `"30%"` (the default). A float lies over the text area
//!   less a margin, as every float does; `width` and `height` do not
//!   apply to it.
//! - `update_surface(panel, tree) -> bool`: replaces the tree; `false` if
//!   the caller has no such surface (it closed).
//! - `close_surface(panel) -> bool`: closes it, `false` if it was gone.
//! - `focus_surface(panel) -> bool`: gives it the keys.
//!
//! Trees are [`UiNode::from_value`]'s; the surface belongs to the caller,
//! who gets its events as the plugin event [`UI_EVENT`]. A panel crosses
//! as a handle, or as its number (`PanelId::to_raw`), which events carry.
//!
//! [`UI_EVENT`]: crate::editor::UI_EVENT

use super::{
    MethodSchema, ServiceDescriptor, ServiceError, ServiceHandler, ServiceOutcome, ServiceValue,
    ValueType as T,
};
use crate::editor::{DockSide, Editor, Owner, PanelId, Size, SurfaceSpec};
use crate::ui::UiNode;

type Fields = std::collections::BTreeMap<super::Name, ServiceValue>;

/// Declarative UI surfaces.
pub const CORE_UI: &str = "core.ui";

pub(super) fn descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        name: CORE_UI.into(),
        version: (1, 0),
        owner: Owner::BUILTIN,
        methods: vec![
            MethodSchema::new("open_surface", &[T::Map], T::Panel),
            MethodSchema::new("update_surface", &[T::Panel, T::Map], T::Bool),
            MethodSchema::new("close_surface", &[T::Panel], T::Bool),
            MethodSchema::new("focus_surface", &[T::Panel], T::Bool),
        ],
    }
}

pub(super) struct Ui;

fn invalid(m: impl Into<String>) -> ServiceError {
    ServiceError::InvalidArg(m.into())
}

fn arg(args: &ServiceValue, i: usize) -> &ServiceValue {
    args.as_list()
        .and_then(|a| a.get(i))
        .unwrap_or(&ServiceValue::Null)
}

/// A panel handle, or its number.
fn panel_of(v: &ServiceValue) -> Result<PanelId, ServiceError> {
    v.as_panel().ok_or_else(|| invalid("not a panel"))
}

fn tree_of(v: &ServiceValue) -> Result<UiNode, ServiceError> {
    UiNode::from_value(v).map_err(|e| invalid(format!("tree: {e}")))
}

/// Cells (`12`), or a percentage (`"30%"`).
fn size_of(v: Option<&ServiceValue>) -> Result<Size, ServiceError> {
    let bad = || invalid("a size is cells or \"N%\"");
    match v {
        None | Some(ServiceValue::Null) => Ok(Size::Percent(30)),
        Some(ServiceValue::Int(n)) => u16::try_from(*n).map(Size::Cells).map_err(|_| bad()),
        Some(ServiceValue::Str(s)) => s
            .strip_suffix('%')
            .and_then(|p| p.trim().parse::<u8>().ok())
            .filter(|p| *p <= 100)
            .map(Size::Percent)
            .ok_or_else(bad),
        Some(_) => Err(bad()),
    }
}

fn text_of(spec: &Fields, name: &str) -> Result<String, ServiceError> {
    match spec.get(name) {
        None | Some(ServiceValue::Null) => Ok(String::new()),
        Some(ServiceValue::Str(s)) => Ok(s.to_string()),
        Some(_) => Err(invalid(format!("`{name}` is a string"))),
    }
}

fn spec_of(v: &ServiceValue) -> Result<(SurfaceSpec, bool, UiNode), ServiceError> {
    let ServiceValue::Map(spec) = v else {
        return Err(invalid("a surface spec is a map"));
    };
    let title = text_of(spec, "title")?;
    let mut surface = match spec.get("kind").and_then(ServiceValue::as_str) {
        None | Some("float") => SurfaceSpec::float(&title),
        Some("dock") => {
            let side = match spec.get("side").and_then(ServiceValue::as_str) {
                None | Some("bottom") => DockSide::Bottom,
                Some("left") => DockSide::Left,
                Some("right") => DockSide::Right,
                Some(other) => return Err(invalid(format!("no dock side {other:?}"))),
            };
            let size = match side {
                DockSide::Bottom => size_of(spec.get("height"))?,
                DockSide::Left | DockSide::Right => size_of(spec.get("width"))?,
            };
            SurfaceSpec::dock(side, size, &title)
        }
        Some(other) => return Err(invalid(format!("no surface kind {other:?}"))),
    };
    surface.header = text_of(spec, "header")?;
    surface.footer = text_of(spec, "footer")?;
    let focus = match spec.get("focus") {
        None | Some(ServiceValue::Null) => true,
        Some(ServiceValue::Bool(b)) => *b,
        Some(_) => return Err(invalid("`focus` is a boolean")),
    };
    let tree = tree_of(spec.get("tree").unwrap_or(&ServiceValue::Null))?;
    Ok((surface, focus, tree))
}

/// The surface changed on screen.
fn redraw(editor: &mut Editor) {
    editor.note_service_effects(crate::editor::Effects {
        popup: true,
        ..Default::default()
    });
}

impl ServiceHandler for Ui {
    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        let done = |ok: bool| Ok(ServiceOutcome::Ready(ServiceValue::Bool(ok)));
        match method {
            "open_surface" => {
                let (spec, focus, tree) = spec_of(arg(&args, 0))?;
                let id = editor
                    .open_surface(caller, spec, tree, focus)
                    .map_err(|e| ServiceError::Runtime(e.to_string()))?;
                redraw(editor);
                Ok(ServiceOutcome::Ready(ServiceValue::Panel(id)))
            }
            "update_surface" => {
                let id = panel_of(arg(&args, 0))?;
                let tree = tree_of(arg(&args, 1))?;
                let ok = editor.update_surface(caller, id, tree).is_ok();
                redraw(editor);
                done(ok)
            }
            "close_surface" => {
                let ok = editor
                    .close_surface(caller, panel_of(arg(&args, 0))?)
                    .is_ok();
                redraw(editor);
                done(ok)
            }
            "focus_surface" => {
                let ok = editor
                    .focus_surface(caller, panel_of(arg(&args, 0))?)
                    .is_ok();
                redraw(editor);
                done(ok)
            }
            other => Err(ServiceError::MethodNotFound {
                service: CORE_UI.into(),
                method: other.into(),
            }),
        }
    }
}
