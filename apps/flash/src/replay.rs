//! A replay's requests: what a replayed event asks for that the replay
//! answers itself, synchronously, so the replay is exact.

use flash_core::{Editor, Effects, Request};

use crate::plugins::Plugins;
use crate::wasm_plugins::WasmPlugins;

/// Rounds of requests one replayed event is served in, at most: each
/// round's answers can queue more (a picker match owing another, a plugin
/// reload asking for loads).
pub const ROUNDS: usize = 8;

/// Serves the searches, picker matches and plugin requests `editor` has
/// queued, and those their answers queue, until none is owed (at most
/// [`ROUNDS`] rounds). Every other request is dropped: a replay touches
/// no file but the plugins' and runs no shell command.
pub fn serve(editor: &mut Editor, wasm_plugins: &WasmPlugins, plugins: &mut Plugins) -> Effects {
    let mut fx = Effects::default();
    for _ in 0..ROUNDS {
        // Plugin tasks and timers, everything due: a replay does not spread
        // resumes over frames.
        let mut more = plugins.has_work(editor);
        fx = fx.or(wasm_plugins.pump(editor));
        fx = fx.or(plugins.resume_within(editor, std::time::Duration::MAX));
        for request in editor.take_requests() {
            match request {
                Request::Search(job) => fx = fx.or(editor.search_done(job.run())),
                Request::Plugin { by, op } => {
                    more = true;
                    fx = fx.or(plugins.serve(editor, by, op));
                }
                // A plugin's files, served live and at once (a session that
                // touched files replays only if they are the same).
                Request::PluginIo { by, ticket, op } => {
                    more = true;
                    fx = fx.or(plugins.serve_io(editor, by, ticket, op, None));
                }
                Request::PickerMatch(job) => {
                    more = true;
                    if let Some(done) = crate::picker::run_match(&job) {
                        fx = fx.or(editor.picker_matched(done));
                    }
                }
                _ => {}
            }
        }
        plugins.sync_limits(editor);
        if !more {
            break;
        }
    }
    fx
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
