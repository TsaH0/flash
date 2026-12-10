//! The core's own services (ADR-019): `core.buffer` (reading buffers and
//! revision-checked proposals), `core.fs` (files, through `fs` grants) and
//! `core.proc` (programs, through `run` grants). Files and programs answer
//! later: the call queues the same plugin I/O request a runtime's own
//! file and process calls queue, after the gate checked the grant, and the
//! answer comes back to the calling owner as an [`IoAnswer`] for the
//! ticket. `core.ui` (ADR-020) and `core.language` (ADR-021) register
//! here too; they live in `ui.rs` and `language.rs`.
//!
//! [`IoAnswer`]: crate::IoAnswer

use std::path::PathBuf;
use std::sync::Arc;

use super::{
    MethodSchema, ServiceDescriptor, ServiceError, ServiceHandler, ServiceOutcome, ServiceValue,
    ValueType as T,
};
use crate::changeset::ChangeSet;
use crate::document::Revision;
use crate::editor::{
    BatchProposeError, Capability, DocProposal, DocumentId, Editor, FsOp, GrantDir, Owner,
    PluginIoOp, ProposalMode, ProposeError, Request,
};
use crate::fsjob::{FsOpKind, MAX_READ};
use crate::procjob::{DEFAULT_OUTPUT, DEFAULT_TIMEOUT, MAX_TIMEOUT, RunJob};

/// Buffers: read them, propose changes to them.
pub const CORE_BUFFER: &str = "core.buffer";
/// Files, through the caller's `fs` grants.
pub const CORE_FS: &str = "core.fs";
/// Programs, through the caller's `run` grants.
pub const CORE_PROC: &str = "core.proc";

/// Registers the core's services (a new editor's).
pub(crate) fn register(editor: &mut Editor) {
    let buffer = ServiceDescriptor {
        name: CORE_BUFFER.into(),
        version: (1, 0),
        owner: Owner::BUILTIN,
        methods: vec![
            MethodSchema::new("focused", &[], T::Any),
            MethodSchema::new("text", &[T::Doc], T::Str),
            MethodSchema::new("revision", &[T::Doc], T::Revision),
            MethodSchema::new("len", &[T::Doc], T::Int),
            MethodSchema::new("path", &[T::Doc], T::Any),
            MethodSchema::new(
                "propose",
                &[T::Doc, T::Revision, T::List, T::Str],
                T::Revision,
            )
            .optional_from(3),
            MethodSchema::new("propose_batch", &[T::List, T::Str], T::Int).optional_from(1),
        ],
    };
    let fs = ServiceDescriptor {
        name: CORE_FS.into(),
        version: (1, 0),
        owner: Owner::BUILTIN,
        methods: vec![
            MethodSchema::new("read", &[T::Str], T::Any).asynchronous(),
            MethodSchema::new("write", &[T::Str, T::Any], T::Any).asynchronous(),
            MethodSchema::new("list", &[T::Str], T::Any).asynchronous(),
        ],
    };
    let proc = ServiceDescriptor {
        name: CORE_PROC.into(),
        version: (1, 0),
        owner: Owner::BUILTIN,
        methods: vec![
            MethodSchema::new("run", &[T::List, T::Map], T::Any)
                .optional_from(1)
                .asynchronous(),
        ],
    };
    for (desc, handler) in [
        (buffer, Arc::new(Buffer) as Arc<dyn ServiceHandler>),
        (fs, Arc::new(Files)),
        (proc, Arc::new(Programs)),
        (super::ui::descriptor(), Arc::new(super::ui::Ui)),
        (
            super::language::descriptor(),
            Arc::new(super::language::Language),
        ),
    ] {
        let done = editor.register_service(desc, handler);
        debug_assert!(done.is_ok(), "the core's services register: {done:?}");
    }
}

fn arg(args: &ServiceValue, i: usize) -> &ServiceValue {
    args.as_list()
        .and_then(|a| a.get(i))
        .unwrap_or(&ServiceValue::Null)
}

fn invalid(m: impl Into<String>) -> ServiceError {
    ServiceError::InvalidArg(m.into())
}

/// The document a handle names, if it is still open.
fn doc_of(editor: &Editor, v: &ServiceValue) -> Result<DocumentId, ServiceError> {
    match v {
        ServiceValue::Doc(d) if editor.document(*d).is_some() => Ok(*d),
        ServiceValue::Doc(_) => Err(invalid("that buffer is closed")),
        _ => Err(invalid("not a buffer")),
    }
}

fn mode_of(v: &ServiceValue) -> Result<ProposalMode, ServiceError> {
    match v {
        ServiceValue::Null => Ok(ProposalMode::Strict),
        ServiceValue::Str(s) => {
            ProposalMode::parse(s).ok_or_else(|| invalid(format!("no proposal mode {s:?}")))
        }
        _ => Err(invalid("a proposal mode is a string")),
    }
}

/// `edits` (`[[start, end, text], ...]`, sorted, not overlapping) as a
/// change to `doc`'s text at revision `expected`.
fn proposal(
    editor: &Editor,
    doc: DocumentId,
    expected: Revision,
    edits: &ServiceValue,
) -> Result<DocProposal, ServiceError> {
    let len = editor
        .document(doc)
        .and_then(|d| d.text_len_at(expected))
        .ok_or_else(|| ServiceError::Runtime("stale: that revision is gone".into()))?;
    let edits = edits
        .as_list()
        .ok_or_else(|| invalid("edits are a list"))?
        .iter()
        .map(|e| {
            let e = e.as_list().unwrap_or(&[]);
            match e {
                [
                    ServiceValue::Int(a),
                    ServiceValue::Int(b),
                    ServiceValue::Str(t),
                ] => {
                    let a = usize::try_from(*a).map_err(|_| invalid("a negative offset"))?;
                    let b = usize::try_from(*b).map_err(|_| invalid("a negative offset"))?;
                    Ok((a..b, t.as_str()))
                }
                _ => Err(invalid("an edit is [start, end, text]")),
            }
        })
        .collect::<Result<Vec<_>, ServiceError>>()?;
    let changes = ChangeSet::from_edits(len, edits).map_err(|e| invalid(format!("edits: {e}")))?;
    Ok(DocProposal {
        doc,
        expected,
        changes,
    })
}

fn batch_error(e: BatchProposeError) -> ServiceError {
    match e {
        BatchProposeError::Proposal {
            error: ProposeError::Stale { .. },
            ..
        } => ServiceError::Runtime("stale: the buffer changed since that revision".into()),
        BatchProposeError::Proposal {
            error: ProposeError::Conflict { .. },
            ..
        } => ServiceError::Runtime("conflict: the edits overlap later changes".into()),
        other => ServiceError::Runtime(format!("{other:?}")),
    }
}

struct Buffer;

impl ServiceHandler for Buffer {
    fn invoke(
        &self,
        editor: &mut Editor,
        _caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        let ready = |v| Ok(ServiceOutcome::Ready(v));
        match method {
            "focused" => {
                let doc = editor.focus().and_then(|v| editor.view(v)).map(|v| v.doc());
                ready(doc.map_or(ServiceValue::Null, ServiceValue::Doc))
            }
            "text" => {
                let doc = doc_of(editor, arg(&args, 0))?;
                let text = editor.document(doc).map(|d| d.text().to_string());
                ready(ServiceValue::Str(text.unwrap_or_default().into()))
            }
            "revision" => {
                let doc = doc_of(editor, arg(&args, 0))?;
                let rev = editor.document(doc).map(|d| d.revision());
                ready(rev.map_or(ServiceValue::Null, ServiceValue::Revision))
            }
            "len" => {
                let doc = doc_of(editor, arg(&args, 0))?;
                let len = editor.document(doc).map_or(0, |d| d.text().byte_len());
                ready(ServiceValue::Int(i64::try_from(len).unwrap_or(i64::MAX)))
            }
            "path" => {
                let doc = doc_of(editor, arg(&args, 0))?;
                let path = editor
                    .document(doc)
                    .and_then(|d| d.path())
                    .map(|p| ServiceValue::str(&p.to_string_lossy()));
                ready(path.unwrap_or(ServiceValue::Null))
            }
            "propose" => {
                let doc = doc_of(editor, arg(&args, 0))?;
                let Some(expected) = arg(&args, 1).as_revision() else {
                    return Err(invalid("a revision"));
                };
                let mode = mode_of(arg(&args, 3))?;
                let p = proposal(editor, doc, expected, arg(&args, 2))?;
                editor.propose_batch(vec![p], mode).map_err(batch_error)?;
                let rev = editor.document(doc).map(|d| d.revision());
                ready(rev.map_or(ServiceValue::Null, ServiceValue::Revision))
            }
            "propose_batch" => {
                let mode = mode_of(arg(&args, 1))?;
                let items = arg(&args, 0)
                    .as_list()
                    .ok_or_else(|| invalid("a list of proposals"))?
                    .to_vec();
                let mut batch = Vec::with_capacity(items.len());
                for item in &items {
                    let ServiceValue::Map(m) = item else {
                        return Err(invalid("a proposal is {doc, revision, edits}"));
                    };
                    let doc = doc_of(editor, m.get("doc").unwrap_or(&ServiceValue::Null))?;
                    let Some(expected) = m.get("revision").and_then(ServiceValue::as_revision)
                    else {
                        return Err(invalid("a proposal's revision"));
                    };
                    let edits = m.get("edits").unwrap_or(&ServiceValue::Null);
                    batch.push(proposal(editor, doc, expected, edits)?);
                }
                let group = editor.propose_batch(batch, mode).map_err(batch_error)?;
                ready(ServiceValue::Int(
                    i64::try_from(group.0).unwrap_or(i64::MAX),
                ))
            }
            _ => Err(ServiceError::MethodNotFound {
                service: CORE_BUFFER.into(),
                method: method.into(),
            }),
        }
    }
}

fn path_arg(args: &ServiceValue) -> Result<PathBuf, ServiceError> {
    arg(args, 0)
        .as_str()
        .and_then(crate::fsjob::decode_path)
        .ok_or_else(|| invalid("a path"))
}

/// Queues `op` for `caller` and answers with its ticket.
fn queue(editor: &mut Editor, caller: Owner, op: PluginIoOp) -> ServiceOutcome {
    let ticket = editor.service_ticket();
    editor.request(Request::PluginIo {
        by: caller,
        ticket: ticket.0,
        op,
    });
    editor.note_service_effects(crate::editor::Effects {
        requests: true,
        ..Default::default()
    });
    ServiceOutcome::Pending(ticket)
}

struct Files;

impl ServiceHandler for Files {
    fn required_capability(&self, method: &str, args: &ServiceValue) -> Option<Capability> {
        let op = match method {
            "read" | "list" => FsOp::Read,
            "write" => FsOp::Write,
            _ => return None,
        };
        // A path that does not decode is refused as an argument instead.
        let path = path_arg(args).ok()?;
        Some(Capability::Fs {
            op,
            dir: GrantDir::Absolute(path),
        })
    }

    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        let path = path_arg(&args)?;
        let op = match method {
            "read" => FsOpKind::Read {
                path,
                max: MAX_READ,
            },
            "list" => FsOpKind::List {
                dir: path,
                hidden: false,
            },
            "write" => {
                let text = match arg(&args, 1) {
                    ServiceValue::Str(s) => s.as_bytes().to_vec(),
                    ServiceValue::Bytes(b) => b.clone(),
                    _ => return Err(invalid("write: text or bytes")),
                };
                FsOpKind::Write { path, text }
            }
            _ => {
                return Err(ServiceError::MethodNotFound {
                    service: CORE_FS.into(),
                    method: method.into(),
                });
            }
        };
        let op = PluginIoOp::Fs(op);
        editor
            .gate_plugin_io(caller, &op)
            .map_err(ServiceError::CapabilityDenied)?;
        Ok(queue(editor, caller, op))
    }
}

struct Programs;

fn cmd_of(args: &ServiceValue) -> Result<Vec<String>, ServiceError> {
    let cmd: Vec<String> = arg(args, 0)
        .as_list()
        .ok_or_else(|| invalid("run: cmd is a list of strings"))?
        .iter()
        .map(|a| a.as_str().map(str::to_owned))
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("run: cmd is a list of strings"))?;
    if cmd.is_empty() {
        return Err(invalid("run: cmd is empty"));
    }
    Ok(cmd)
}

impl ServiceHandler for Programs {
    fn required_capability(&self, method: &str, args: &ServiceValue) -> Option<Capability> {
        if method != "run" {
            return None;
        }
        let program = cmd_of(args).ok()?.into_iter().next()?;
        Some(Capability::Run { program })
    }

    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        if method != "run" {
            return Err(ServiceError::MethodNotFound {
                service: CORE_PROC.into(),
                method: method.into(),
            });
        }
        let cmd = cmd_of(&args)?;
        let opts = match arg(&args, 1) {
            ServiceValue::Map(m) => m.clone(),
            _ => Default::default(),
        };
        let cwd = opts
            .get("cwd")
            .and_then(ServiceValue::as_str)
            .map(PathBuf::from);
        let stdin = opts
            .get("stdin")
            .and_then(ServiceValue::as_str)
            .map(str::to_owned);
        let timeout = opts
            .get("timeout_ms")
            .and_then(ServiceValue::as_int)
            .and_then(|ms| u64::try_from(ms).ok())
            .map_or(DEFAULT_TIMEOUT, |ms| {
                std::time::Duration::from_millis(ms).min(MAX_TIMEOUT)
            });
        let op = PluginIoOp::Run(Box::new(RunJob {
            cmd,
            cwd,
            stdin,
            timeout,
            max_output: DEFAULT_OUTPUT,
        }));
        editor
            .gate_plugin_io(caller, &op)
            .map_err(ServiceError::CapabilityDenied)?;
        Ok(queue(editor, caller, op))
    }
}
