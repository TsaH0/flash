//! The host imports of the Flash WASM ABI v2, under module `"flash"`.
//!
//! Each submodule registers one area; `docs/reference/wasm-plugins.md` is the
//! reference, and `flash-wasm-sdk` wraps every import.

use wasmi::Linker;

use crate::{PluginStoreData, modal};

mod buffers;
pub(crate) mod input;
mod options;
mod panes;
mod pickers;
pub(crate) mod system;
mod ui;

/// Registers every host import.
pub(crate) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    buffers::register(linker)?;
    input::register(linker)?;
    options::register(linker)?;
    panes::register(linker)?;
    pickers::register(linker)?;
    system::register(linker)?;
    ui::register(linker)?;
    modal::register(linker)
}
