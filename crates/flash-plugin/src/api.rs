//! The script API: the editor handle's methods, each a thin adapter over
//! one core call.
//!
//! Offsets are bytes and lines are 0-based; arrays in and out are flat
//! sequences. Every method is bounded (the interrupt cannot pre-empt a
//! host call): at most [`MAX_TEXT_BYTES`] of text, at most [`MAX_BULK`]
//! entries in one array. The reference is `docs/reference/plugins.md`.

mod convert;
mod host;
mod options;
mod programs;
mod registrations;
mod tasks;
mod text;
mod views;

use flash_core::Editor;
use host::{control, host};
use mlua::Lua;
use options::options_and_markers;
use programs::programs;
use registrations::{modes, registrations};
use tasks::{files, tasks};
use text::{reads, selections_and_edits};
use views::{documents, panels};

/// The most text one `ed:text` call returns.
pub const MAX_TEXT_BYTES: usize = 1 << 20;

/// The most entries one array passed to or returned by a method holds.
pub const MAX_BULK: usize = 1 << 20;

/// The handle's methods.
pub(crate) fn register_editor(lua: &Lua) -> mlua::Result<()> {
    lua.register_userdata_type::<Editor>(|reg| {
        reads(reg);
        selections_and_edits(reg);
        registrations(reg);
        tasks(reg);
        files(reg);
        programs(reg);
        documents(reg);
        host(reg);
        modes(reg);
        panels(reg);
        crate::services::register(reg);
        options_and_markers(reg);
        control(reg);
    })
}
