//! The service registry and its gate (ADR-019): unit tests and property
//! tests of its invariants.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use proptest::prelude::*;

use super::*;
use crate::grant::PluginPlaces;
use crate::{Request, Text};

/// A handler that answers with a closure of the call.
struct Fn_<F>(F);

impl<F> ServiceHandler for Fn_<F>
where
    F: Fn(&mut Editor, Owner, &str, ServiceValue) -> Result<ServiceOutcome, ServiceError>
        + Send
        + Sync,
{
    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        (self.0)(editor, caller, method, args)
    }
}

fn handler<F>(f: F) -> Arc<dyn ServiceHandler>
where
    F: Fn(&mut Editor, Owner, &str, ServiceValue) -> Result<ServiceOutcome, ServiceError>
        + Send
        + Sync
        + 'static,
{
    Arc::new(Fn_(f))
}

/// Echoes its arguments back.
fn echo() -> Arc<dyn ServiceHandler> {
    handler(|_, _, _, args| Ok(ServiceOutcome::Ready(args)))
}

fn desc(name: &str, owner: Owner, methods: Vec<MethodSchema>) -> ServiceDescriptor {
    ServiceDescriptor {
        name: name.into(),
        version: (1, 2),
        owner,
        methods,
    }
}

fn list(items: Vec<ServiceValue>) -> ServiceValue {
    ServiceValue::List(items)
}

/// A plugin owner `name` loaded from `/cfg/<name>.luau`, with no grants.
fn plugin(ed: &mut Editor, name: &str, allow: &[&str]) -> Owner {
    plugins(ed, &[(name, allow)])[0]
}

/// Plugin owners, each loaded from `/cfg/<name>.luau` and granted its
/// `allow` (one config: a config load replaces the last one).
fn plugins(ed: &mut Editor, specs: &[(&str, &[&str])]) -> Vec<Owner> {
    let mut config = String::new();
    let mut owners = Vec::new();
    for (name, allow) in specs {
        let owner = ed.new_owner(name).unwrap();
        let path = format!("/cfg/{name}.luau");
        ed.set_plugin_source(owner, &path);
        let allow: Vec<String> = allow.iter().map(|a| format!("{a:?}")).collect();
        config.push_str(&format!(
            "[plugins.{name}]\npath = {path:?}\nallow = [{}]\n",
            allow.join(", ")
        ));
        owners.push(owner);
    }
    ed.load_config("test", Some(&config));
    owners
}

fn ready(r: Result<ServiceOutcome, ServiceError>) -> ServiceValue {
    match r {
        Ok(ServiceOutcome::Ready(v)) => v,
        other => panic!("not ready: {other:?}"),
    }
}

#[test]
fn the_core_services_are_there_and_reserved() {
    let mut ed = Editor::new_minimal(80, 24);
    let names: Vec<&str> = ed.services().list().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        [CORE_BUFFER, CORE_FS, CORE_LANGUAGE, CORE_PROC, CORE_UI]
    );
    let p = plugin(&mut ed, "p", &[]);
    let refused = ed.register_service(desc("core.mine", p, vec![]), echo());
    assert!(matches!(refused, Err(RegisterError::Reserved(_))));
    let refused = ed.register_service(desc("has space", p, vec![]), echo());
    assert!(matches!(refused, Err(RegisterError::InvalidName(_))));
}

#[test]
fn a_call_runs_as_the_provider_for_the_caller() {
    let mut ed = Editor::new(80, 24);
    let provider = plugin(&mut ed, "provider", &[]);
    let caller = plugin(&mut ed, "caller", &[]);
    let seen = handler(|ed, caller, method, _| {
        let acting = ed.acting();
        Ok(ServiceOutcome::Ready(list(vec![
            ServiceValue::Int(i64::from(acting.get())),
            ServiceValue::Int(i64::from(caller.get())),
            ServiceValue::str(method),
        ])))
    });
    let schema = MethodSchema::new("who", &[], T::List);
    ed.register_service(desc("who", provider, vec![schema]), seen)
        .unwrap();
    let got = ed.acting_as(caller, |ed| {
        ed.call_service("who", 1, "who", ServiceValue::Null)
    });
    assert_eq!(
        ready(got),
        list(vec![
            ServiceValue::Int(i64::from(provider.get())),
            ServiceValue::Int(i64::from(caller.get())),
            ServiceValue::str("who"),
        ])
    );
    assert_eq!(ed.acting(), Owner::BUILTIN, "the caller's acting is back");
}

use super::ValueType as T;

#[test]
fn lookup_and_versions() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    ed.register_service(
        desc("svc", p, vec![MethodSchema::new("m", &[], T::Any)]),
        echo(),
    )
    .unwrap();
    assert_eq!(
        ed.call_service("nope", 1, "m", ServiceValue::Null),
        Err(ServiceError::NotFound("nope".into()))
    );
    assert_eq!(
        ed.call_service("svc", 2, "m", ServiceValue::Null),
        Err(ServiceError::IncompatibleVersion {
            service: "svc".into(),
            have: (1, 2),
            want: 2
        })
    );
    assert!(matches!(
        ed.call_service("svc", 1, "x", ServiceValue::Null),
        Err(ServiceError::MethodNotFound { .. })
    ));
    // Another owner may not take the name; the owner may replace it.
    let q = plugin(&mut ed, "q", &[]);
    assert!(matches!(
        ed.register_service(desc("svc", q, vec![]), echo()),
        Err(RegisterError::Taken(_))
    ));
    ed.register_service(desc("svc", p, vec![]), echo()).unwrap();
    assert!(!ed.withdraw_service(q, "svc"));
    assert!(ed.withdraw_service(p, "svc"));
    assert!(ed.services().get("svc").is_none());
}

#[test]
fn removing_the_owner_withdraws_its_services() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    let q = plugin(&mut ed, "q", &[]);
    for name in ["a", "b"] {
        ed.register_service(
            desc(name, p, vec![MethodSchema::new("m", &[], T::Any)]),
            echo(),
        )
        .unwrap();
    }
    ed.register_service(
        desc("c", q, vec![MethodSchema::new("m", &[], T::Any)]),
        echo(),
    )
    .unwrap();
    let before = ed.services().len();
    ed.remove_owner(p);
    assert_eq!(ed.services().len(), before - 2);
    assert_eq!(
        ed.call_service("a", 1, "m", ServiceValue::Null),
        Err(ServiceError::NotFound("a".into()))
    );
    assert!(ed.services().get("c").is_some());
    // A removed owner registers nothing again.
    assert_eq!(
        ed.register_service(desc("a", p, vec![]), echo()),
        Err(RegisterError::Retired(p))
    );
}

#[test]
fn arguments_are_checked_before_the_provider_runs() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    let calls = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let h = handler(move |_, _, _, args| {
        counted.fetch_add(1, Ordering::Relaxed);
        Ok(ServiceOutcome::Ready(args))
    });
    let methods = vec![
        MethodSchema::new("two", &[T::Str, T::Number], T::Any),
        MethodSchema::new("opt", &[T::Doc, T::Str], T::Any).optional_from(1),
        MethodSchema::new("var", &[T::Int], T::Any).variadic(),
    ];
    ed.register_service(desc("s", p, methods), h).unwrap();
    let call =
        |ed: &mut Editor, m: &str, args: Vec<ServiceValue>| ed.call_service("s", 1, m, list(args));
    let bad = [
        ("two", vec![ServiceValue::str("a")]),
        ("two", vec![ServiceValue::Int(1), ServiceValue::Int(1)]),
        (
            "two",
            vec![
                ServiceValue::str("a"),
                ServiceValue::Int(1),
                ServiceValue::Null,
            ],
        ),
        ("opt", vec![]),
        ("var", vec![ServiceValue::str("x")]),
    ];
    for (m, args) in bad {
        let got = call(&mut ed, m, args.clone());
        assert!(
            matches!(got, Err(ServiceError::InvalidArg(_))),
            "{m} {args:?}: {got:?}"
        );
    }
    assert_eq!(
        calls.load(Ordering::Relaxed),
        0,
        "nothing invalid reached it"
    );
    let doc = ed.open(Text::from("x"), None);
    let good = [
        (
            "two",
            vec![ServiceValue::str("a"), ServiceValue::Float(1.5)],
        ),
        ("opt", vec![ServiceValue::Doc(doc)]),
        ("opt", vec![ServiceValue::Doc(doc), ServiceValue::Null]),
        ("var", vec![ServiceValue::Int(1), ServiceValue::str("more")]),
    ];
    for (m, args) in good {
        assert!(call(&mut ed, m, args.clone()).is_ok(), "{m} {args:?}");
    }
    assert!(matches!(
        ed.call_service("s", 1, "two", ServiceValue::Int(3)),
        Err(ServiceError::InvalidArg(_))
    ));
}

/// A list `n` deep: `[[[...]]]`.
fn nested(n: usize) -> ServiceValue {
    let mut v = ServiceValue::Null;
    for _ in 1..n {
        v = list(vec![v]);
    }
    v
}

#[test]
fn values_deeper_than_the_limit_are_refused_both_ways() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    let deep = handler(|_, _, _, _| Ok(ServiceOutcome::Ready(nested(MAX_SERVICE_DEPTH + 1))));
    let methods = vec![
        MethodSchema::new("echo", &[T::Any], T::Any),
        MethodSchema::new("deep", &[], T::Any),
    ];
    ed.register_service(desc("s", p, methods.clone()), echo())
        .unwrap();
    ed.register_service(desc("d", p, methods), deep).unwrap();
    // The arguments list is one level: the value inside may be one less.
    let fits = list(vec![nested(MAX_SERVICE_DEPTH - 1)]);
    assert!(ed.call_service("s", 1, "echo", fits).is_ok());
    let over = list(vec![nested(MAX_SERVICE_DEPTH)]);
    assert_eq!(
        ed.call_service("s", 1, "echo", over),
        Err(ServiceError::DepthExceeded)
    );
    assert_eq!(
        ed.call_service("d", 1, "deep", ServiceValue::Null),
        Err(ServiceError::DepthExceeded)
    );
}

#[test]
fn a_result_of_the_wrong_type_is_the_providers_error() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    let methods = vec![MethodSchema::new("m", &[T::Any], T::Str)];
    ed.register_service(desc("s", p, methods), echo()).unwrap();
    assert!(matches!(
        ed.call_service("s", 1, "m", list(vec![ServiceValue::Int(1)])),
        Err(ServiceError::Runtime(_))
    ));
    let pending = handler(|ed, _, _, _| Ok(ServiceOutcome::Pending(ed.service_ticket())));
    let methods = vec![MethodSchema::new("m", &[], T::Any)];
    ed.register_service(desc("sync", p, methods), pending)
        .unwrap();
    assert!(matches!(
        ed.call_service("sync", 1, "m", ServiceValue::Null),
        Err(ServiceError::Runtime(_))
    ));
}

#[test]
fn calls_nest_at_most_the_limit_and_the_count_comes_back() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    let deepest = Arc::new(AtomicU32::new(0));
    let seen = Arc::clone(&deepest);
    // Calls itself until refused, then reports how deep it got.
    let recurse = handler(move |ed, _, _, _| {
        seen.fetch_max(ed.services().depth(), Ordering::Relaxed);
        match ed.call_service("loop", 1, "m", ServiceValue::Null) {
            Err(ServiceError::ReentrancyLimit) => Ok(ServiceOutcome::Ready(ServiceValue::Null)),
            other => other,
        }
    });
    let methods = vec![MethodSchema::new("m", &[], T::Any)];
    ed.register_service(desc("loop", p, methods), recurse)
        .unwrap();
    assert!(ed.call_service("loop", 1, "m", ServiceValue::Null).is_ok());
    assert_eq!(deepest.load(Ordering::Relaxed), MAX_CALL_DEPTH);
    assert_eq!(ed.services().depth(), 0);
}

#[test]
fn a_panicking_provider_restores_the_caller_and_the_depth() {
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &[]);
    let caller = plugin(&mut ed, "caller", &[]);
    let boom = handler(|_, _, _, _| panic!("provider bug"));
    let methods = vec![MethodSchema::new("m", &[], T::Any)];
    ed.register_service(desc("boom", p, methods), boom).unwrap();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let caught = catch_unwind(AssertUnwindSafe(|| {
        ed.acting_as(caller, |ed| {
            ed.call_service("boom", 1, "m", ServiceValue::Null)
        })
    }));
    std::panic::set_hook(hook);
    assert!(caught.is_err());
    assert_eq!(ed.acting(), Owner::BUILTIN, "no grants left acting");
    assert_eq!(ed.services().depth(), 0);
    // And the registry still works.
    ed.register_service(
        desc("ok", p, vec![MethodSchema::new("m", &[], T::Any)]),
        echo(),
    )
    .unwrap();
    assert!(ed.call_service("ok", 1, "m", ServiceValue::Null).is_ok());
}

/// A temporary directory with places under it: `home` and `data`.
fn places(ed: &mut Editor) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("home/notes")).unwrap();
    std::fs::write(root.join("home/notes/a.txt"), "a").unwrap();
    std::fs::create_dir_all(root.join("data")).unwrap();
    ed.set_plugin_places(PluginPlaces {
        home: root.join("home"),
        start: root.join("home"),
        data: root.join("data"),
    });
    (dir, root)
}

fn io_requests(ed: &mut Editor) -> Vec<(Owner, u64)> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::PluginIo { by, ticket, .. } => Some((by, ticket)),
            _ => None,
        })
        .collect()
}

#[test]
fn files_and_programs_need_the_callers_grants() {
    let mut ed = Editor::new(80, 24);
    let (_dir, root) = places(&mut ed);
    let [reader, nobody] = plugins(
        &mut ed,
        &[("reader", &["fs.read:~/notes", "run:git"]), ("nobody", &[])],
    )[..] else {
        unreachable!()
    };
    let file = root.join("home/notes/a.txt").display().to_string();
    let read = |ed: &mut Editor, who: Owner, path: &str| {
        ed.acting_as(who, |ed| {
            ed.call_service(CORE_FS, 1, "read", list(vec![ServiceValue::str(path)]))
        })
    };
    let ServiceOutcome::Pending(ticket) = read(&mut ed, reader, &file).unwrap() else {
        panic!("a read answers later");
    };
    assert!(ticket.0 >= SERVICE_TICKET_BASE && ticket.0 <= i32::MAX as u64);
    assert_eq!(io_requests(&mut ed), [(reader, ticket.0)], "the caller's");
    let refused = read(&mut ed, nobody, &file);
    let Err(ServiceError::CapabilityDenied(message)) = refused else {
        panic!("{refused:?}");
    };
    assert!(message.contains("plugin nobody may not"), "{message}");
    assert_eq!(ed.message(), message, "shown as refusals are");
    assert!(
        io_requests(&mut ed).is_empty(),
        "nothing reached the frontend"
    );
    // Outside the grant, and through `..`.
    let outside = root.join("home/secret").display().to_string();
    assert!(read(&mut ed, reader, &outside).is_err());
    let dotdot = format!("{}/../secret/x", root.join("home/notes").display());
    assert!(read(&mut ed, reader, &dotdot).is_err());
    // Its own data directory, ungranted.
    let own = root
        .join("data/flash/plugins/nobody/state.json")
        .display()
        .to_string();
    assert!(read(&mut ed, nobody, &own).is_ok());
    // No write grant.
    let write = ed.acting_as(reader, |ed| {
        let args = list(vec![ServiceValue::str(&file), ServiceValue::str("x")]);
        ed.call_service(CORE_FS, 1, "write", args)
    });
    assert!(matches!(write, Err(ServiceError::CapabilityDenied(_))));
    // Programs.
    let run = |ed: &mut Editor, who: Owner, program: &str| {
        ed.acting_as(who, |ed| {
            let cmd = list(vec![ServiceValue::str(program)]);
            ed.call_service(CORE_PROC, 1, "run", list(vec![cmd]))
        })
    };
    assert!(matches!(
        run(&mut ed, reader, "git"),
        Ok(ServiceOutcome::Pending(_))
    ));
    assert!(matches!(
        run(&mut ed, reader, "rm"),
        Err(ServiceError::CapabilityDenied(_))
    ));
    assert!(matches!(
        run(&mut ed, nobody, "git"),
        Err(ServiceError::CapabilityDenied(_))
    ));
    // The editor itself is not a plugin: not gated.
    assert!(read(&mut ed, Owner::BUILTIN, "/etc/hostname").is_ok());
}

#[test]
fn a_provider_cannot_lend_its_grants_and_a_caller_cannot_borrow_them() {
    let mut ed = Editor::new(80, 24);
    let (_dir, root) = places(&mut ed);
    let file = root.join("home/notes/a.txt").display().to_string();
    // A provider with the grant reads for whoever calls it: the read is
    // its own (it acts), under its grants.
    let [trusted, caller, untrusted, granted] = plugins(
        &mut ed,
        &[
            ("trusted", &["fs.read:~/notes"]),
            ("caller", &[]),
            ("untrusted", &[]),
            ("granted", &["fs.read:~/notes"]),
        ],
    )[..] else {
        unreachable!()
    };
    let relay = handler(move |ed, _, _, args| ed.call_service(CORE_FS, 1, "read", args));
    let methods = vec![MethodSchema::new("read", &[T::Str], T::Any).asynchronous()];
    ed.register_service(desc("relay", trusted, methods.clone()), relay)
        .unwrap();
    let got = ed.acting_as(caller, |ed| {
        ed.call_service("relay", 1, "read", list(vec![ServiceValue::str(&file)]))
    });
    assert!(matches!(got, Ok(ServiceOutcome::Pending(_))));
    assert_eq!(
        io_requests(&mut ed)[0].0,
        trusted,
        "the provider asked, for itself"
    );
    // A provider without the grant cannot use its caller's.
    let relay = handler(move |ed, _, _, args| ed.call_service(CORE_FS, 1, "read", args));
    ed.register_service(desc("relay2", untrusted, methods), relay)
        .unwrap();
    let got = ed.acting_as(granted, |ed| {
        ed.call_service("relay2", 1, "read", list(vec![ServiceValue::str(&file)]))
    });
    assert!(matches!(got, Err(ServiceError::CapabilityDenied(_))));
    // A static capability on the method is the caller's to have.
    let methods = vec![MethodSchema::new("m", &[], T::Any).requires(Capability::Clipboard)];
    ed.register_service(desc("clip", trusted, methods), echo())
        .unwrap();
    let got = ed.acting_as(caller, |ed| {
        ed.call_service("clip", 1, "m", ServiceValue::Null)
    });
    assert!(matches!(got, Err(ServiceError::CapabilityDenied(_))));
}

#[test]
fn stale_handles_resolve_to_nothing() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("hello"), None);
    let view = ed.open_view(doc).unwrap();
    let text = |ed: &mut Editor, d| ed.call_service(CORE_BUFFER, 1, "text", list(vec![d]));
    assert_eq!(
        ready(text(&mut ed, ServiceValue::Doc(doc))),
        ServiceValue::str("hello")
    );
    ed.close_document(doc).unwrap();
    assert!(matches!(
        text(&mut ed, ServiceValue::Doc(doc)),
        Err(ServiceError::InvalidArg(_))
    ));
    // A new document never takes the old handle's identity.
    let other = ed.open(Text::from("other"), None);
    assert_ne!(other, doc);
    assert!(text(&mut ed, ServiceValue::Doc(doc)).is_err());
    // A view handle is not a buffer.
    assert!(matches!(
        text(&mut ed, ServiceValue::View(view)),
        Err(ServiceError::InvalidArg(_))
    ));
}

#[test]
fn buffers_propose_through_the_core_service() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("hello"), None);
    let b = ed.open(Text::from("world"), None);
    ed.open_view(a).unwrap();
    ed.open_view(b).unwrap();
    assert_eq!(
        ready(ed.call_service(CORE_BUFFER, 1, "focused", ServiceValue::Null)),
        ServiceValue::Doc(b)
    );
    let rev = |ed: &mut Editor, d| {
        ready(ed.call_service(CORE_BUFFER, 1, "revision", list(vec![ServiceValue::Doc(d)])))
    };
    let edit = |a: i64, b: i64, t: &str| {
        list(vec![
            ServiceValue::Int(a),
            ServiceValue::Int(b),
            ServiceValue::str(t),
        ])
    };
    let ra = rev(&mut ed, a);
    let args = list(vec![
        ServiceValue::Doc(a),
        ra.clone(),
        list(vec![edit(0, 1, "J")]),
    ]);
    let new = ready(ed.call_service(CORE_BUFFER, 1, "propose", args.clone()));
    assert_ne!(new, ra);
    assert_eq!(ed.document(a).unwrap().text().to_string(), "Jello");
    // The same proposal again is stale.
    assert!(matches!(
        ed.call_service(CORE_BUFFER, 1, "propose", args),
        Err(ServiceError::Runtime(_))
    ));
    let rb = rev(&mut ed, b);
    let ra = rev(&mut ed, a);
    let item = |d, r: ServiceValue, e| {
        let mut m = BTreeMap::new();
        m.insert("doc".into(), ServiceValue::Doc(d));
        m.insert("revision".into(), r);
        m.insert("edits".into(), list(vec![e]));
        ServiceValue::Map(m)
    };
    let batch = list(vec![
        item(a, ra, edit(5, 5, "!")),
        item(b, rb, edit(0, 0, ">")),
    ]);
    let group = ready(ed.call_service(CORE_BUFFER, 1, "propose_batch", list(vec![batch])));
    assert!(matches!(group, ServiceValue::Int(_)));
    assert_eq!(ed.document(a).unwrap().text().to_string(), "Jello!");
    assert_eq!(ed.document(b).unwrap().text().to_string(), ">world");
}

#[test]
fn the_io_gate_checks_each_path_as_the_worker_does() {
    use crate::PluginIoOp;
    use crate::fsjob::FsOpKind;
    let mut ed = Editor::new(80, 24);
    let p = plugin(&mut ed, "p", &["fs.read:~/notes"]);
    // Without places the frontend decides.
    let anywhere = PluginIoOp::Fs(FsOpKind::Stat("/etc/passwd".into()));
    assert!(ed.gate_plugin_io(p, &anywhere).is_ok());
    let (_dir, root) = places(&mut ed);
    assert!(ed.gate_plugin_io(p, &anywhere).is_err());
    let notes = root.join("home/notes");
    let copy = PluginIoOp::Fs(FsOpKind::Copy {
        from: notes.join("a.txt"),
        to: notes.join("b.txt"),
        overwrite: false,
    });
    let err = ed.gate_plugin_io(p, &copy).unwrap_err();
    assert!(err.contains("may not write"), "{err}");
    let relative = PluginIoOp::Fs(FsOpKind::Stat("notes/a.txt".into()));
    assert!(ed.gate_plugin_io(p, &relative).is_err());
    let run = PluginIoOp::Run(Box::new(crate::procjob::RunJob {
        cmd: vec!["git".into()],
        cwd: None,
        stdin: None,
        timeout: crate::procjob::DEFAULT_TIMEOUT,
        max_output: crate::procjob::DEFAULT_OUTPUT,
    }));
    assert!(ed.gate_plugin_io(p, &run).unwrap_err().contains("run:git"));
}

// ---- Properties ----

fn scalar() -> impl Strategy<Value = ServiceValue> {
    prop_oneof![
        Just(ServiceValue::Null),
        any::<bool>().prop_map(ServiceValue::Bool),
        any::<i64>().prop_map(ServiceValue::Int),
        (-1e6f64..1e6).prop_map(ServiceValue::Float),
        proptest::collection::vec(any::<u8>(), 0..8).prop_map(ServiceValue::Bytes),
        "[a-z]{0,6}".prop_map(|s| ServiceValue::str(&s)),
    ]
}

fn value() -> impl Strategy<Value = ServiceValue> {
    scalar().prop_recursive(6, 64, 4, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(ServiceValue::List),
            proptest::collection::btree_map("[a-z]{1,3}", inner, 0..4).prop_map(|m| {
                ServiceValue::Map(m.into_iter().map(|(k, v)| (k.into(), v)).collect())
            }),
        ]
    })
}

/// The depth, the slow and obvious way.
fn model_depth(v: &ServiceValue) -> usize {
    1 + match v {
        ServiceValue::List(items) => items.iter().map(model_depth).max().unwrap_or(0),
        ServiceValue::Map(m) => m.values().map(model_depth).max().unwrap_or(0),
        _ => 0,
    }
}

proptest! {
    #[test]
    fn depth_matches_the_model_and_caps(v in value(), limit in 1usize..8) {
        let depth = model_depth(&v);
        prop_assert_eq!(v.depth(usize::MAX - 1), depth);
        prop_assert_eq!(v.depth(limit), depth.min(limit + 1));
    }

    /// Echoed values come back equal, and values within the limit pass
    /// whatever their shape.
    #[test]
    fn values_round_trip_through_a_call(v in value()) {
        let mut ed = Editor::new(80, 24);
        let p = plugin(&mut ed, "p", &[]);
        let methods = vec![MethodSchema::new("echo", &[T::Any], T::Any)];
        ed.register_service(desc("s", p, methods), echo()).unwrap();
        let got = ready(ed.call_service("s", 1, "echo", list(vec![v.clone()])));
        prop_assert_eq!(got, list(vec![v]));
    }

    /// Whatever owners register and go, the registry holds only live
    /// owners' services, one owner per name, at most the limit.
    #[test]
    fn the_registry_follows_its_owners(
        ops in proptest::collection::vec((0usize..4, 0usize..6, any::<bool>()), 1..60)
    ) {
        let mut ed = Editor::new(80, 24);
        let mut owners: Vec<Owner> = (0..4)
            .map(|i| plugin(&mut ed, &format!("p{i}"), &[]))
            .collect();
        let mut gone = Vec::new();
        for (who, name, remove) in ops {
            if remove {
                ed.remove_owner(owners[who]);
                gone.push(owners[who]);
                owners[who] = plugin(&mut ed, &format!("n{}", gone.len()), &[]);
            } else {
                let _ = ed.register_service(desc(&format!("s{name}"), owners[who], vec![]), echo());
            }
            for d in ed.services().list() {
                prop_assert!(!gone.contains(&d.owner), "a removed owner's {}", d.name);
            }
            prop_assert!(ed.services().len() <= MAX_SERVICES);
        }
        ed.remove_owner(owners[0]);
        prop_assert!(ed.services().list().all(|d| d.owner != owners[0]));
    }

    /// The schema check accepts exactly what the model does.
    #[test]
    fn argument_checks_match_the_model(
        args in proptest::collection::vec(scalar(), 0..5),
        params in proptest::collection::vec(0usize..ValueType::ALL.len(), 0..4),
        required in 0usize..4,
        variadic in any::<bool>(),
    ) {
        let params: Vec<ValueType> = params.into_iter().map(|i| ValueType::ALL[i]).collect();
        let mut schema = MethodSchema::new("m", &params, T::Any).optional_from(required);
        schema.variadic = variadic;
        let model = args.len() >= schema.required
            && (variadic || args.len() <= params.len())
            && params.iter().zip(&args).enumerate().all(|(i, (t, a))| {
                t.accepts(a) || (i >= schema.required && *a == ServiceValue::Null)
            });
        prop_assert_eq!(schema.check_args(&list(args)).is_ok(), model);
    }
}

fn map(pairs: &[(&str, ServiceValue)]) -> ServiceValue {
    ServiceValue::Map(
        pairs
            .iter()
            .map(|(k, v)| (Name::from(*k), v.clone()))
            .collect(),
    )
}

/// `core.ui` (ADR-020): surfaces are their caller's; a panel goes by
/// handle or number; a malformed spec or tree is named.
#[test]
fn core_ui_opens_updates_and_closes_the_callers_surfaces() {
    let mut ed = Editor::new_minimal(80, 24);
    let doc = ed.open(Text::from("x\n"), None);
    ed.open_view(doc).unwrap();
    let p = plugin(&mut ed, "p", &[]);
    let q = plugin(&mut ed, "q", &[]);
    let tree = map(&[
        ("type", ServiceValue::str("list")),
        ("id", ServiceValue::str("l")),
        ("items", list(vec![ServiceValue::str("a")])),
    ]);
    let spec = map(&[
        ("kind", ServiceValue::str("dock")),
        ("side", ServiceValue::str("left")),
        ("width", ServiceValue::str("25%")),
        ("focus", ServiceValue::Bool(false)),
        ("tree", tree.clone()),
    ]);
    let call = |ed: &mut Editor, who: Owner, method: &str, args: Vec<ServiceValue>| {
        ed.acting_as(who, |ed| ed.call_service(CORE_UI, 1, method, list(args)))
    };
    let ServiceValue::Panel(id) = ready(call(&mut ed, p, "open_surface", vec![spec])) else {
        panic!("a panel");
    };
    assert_eq!(ed.surface(id).map(|s| s.owner), Some(p));
    assert_eq!(ed.focused_surface(), None, "focus = false");
    assert_eq!(
        ed.tiles()[0].1.width,
        80 - 20 - 1,
        "a quarter, and its border"
    );
    // By number, as a module passes it; another plugin's is not its own.
    let raw = ServiceValue::Int(id.to_raw() as i64);
    let got = ready(call(
        &mut ed,
        q,
        "update_surface",
        vec![raw.clone(), tree.clone()],
    ));
    assert_eq!(got, ServiceValue::Bool(false));
    let got = ready(call(&mut ed, p, "update_surface", vec![raw.clone(), tree]));
    assert_eq!(got, ServiceValue::Bool(true));
    assert_eq!(ed.surface(id).unwrap().revision, 2);
    let got = ready(call(&mut ed, p, "focus_surface", vec![raw.clone()]));
    assert_eq!(got, ServiceValue::Bool(true));
    assert_eq!(ed.focused_surface(), Some(id));
    // Mistakes are named.
    let bad = map(&[("tree", map(&[("type", ServiceValue::str("blink"))]))]);
    match call(&mut ed, p, "open_surface", vec![bad]) {
        Err(ServiceError::InvalidArg(m)) => assert!(m.contains("blink"), "{m}"),
        other => panic!("{other:?}"),
    }
    let bad = map(&[
        ("kind", ServiceValue::str("dock")),
        ("height", ServiceValue::str("x")),
    ]);
    assert!(matches!(
        call(&mut ed, p, "open_surface", vec![bad]),
        Err(ServiceError::InvalidArg(_))
    ));
    assert!(matches!(
        call(&mut ed, p, "close_surface", vec![ServiceValue::str("no")]),
        Err(ServiceError::InvalidArg(_))
    ));
    let got = ready(call(&mut ed, p, "close_surface", vec![raw.clone()]));
    assert_eq!(got, ServiceValue::Bool(true));
    let got = ready(call(&mut ed, p, "close_surface", vec![raw]));
    assert_eq!(got, ServiceValue::Bool(false));
    assert_eq!(ed.surfaces().count(), 0);
}

#[test]
fn a_plugins_language_data_goes_through_the_core_service() {
    use crate::semantic::SemanticSource;
    let mut ed = Editor::new(80, 24);
    let d = ed.open(Text::from("fn main() {}\n"), None);
    ed.open_view(d).unwrap();
    let p = plugin(&mut ed, "p", &[]);
    let call = |ed: &mut Editor, m: &str, args: Vec<ServiceValue>| {
        ed.acting_as(p, |ed| ed.call_service(CORE_LANGUAGE, 1, m, list(args)))
    };
    let span = |a: i64, b: i64, ty: &str, mods: &[&str]| {
        list(vec![
            ServiceValue::Int(a),
            ServiceValue::Int(b),
            ServiceValue::str(ty),
            list(mods.iter().map(|m| ServiceValue::str(m)).collect()),
        ])
    };
    let kept = ready(call(
        &mut ed,
        "set_semantic",
        vec![
            ServiceValue::Doc(d),
            list(vec![
                span(3, 7, "function", &["deprecated"]),
                span(5, 9, "variable", &[]),
                span(8, 8, "variable", &[]),
            ]),
        ],
    ));
    assert_eq!(kept, ServiceValue::Int(1), "overlapping and empty spans go");
    let source = SemanticSource::Plugin(p);
    let spans = ed.document(d).unwrap().semantic().source(source).unwrap();
    assert_eq!((spans[0].start, spans[0].end), (3, 7));
    assert!(spans[0].modifier.is_some());
    // Bad arguments are the caller's error.
    assert!(matches!(
        call(
            &mut ed,
            "set_semantic",
            vec![ServiceValue::Doc(d), list(vec![span(9, 3, "x", &[])])]
        ),
        Err(ServiceError::InvalidArg(_))
    ));
    let fold = |a: i64, b: i64, t: &str| {
        list(vec![
            ServiceValue::Int(a),
            ServiceValue::Int(b),
            ServiceValue::str(t),
        ])
    };
    let kept = ready(call(
        &mut ed,
        "set_folds",
        vec![ServiceValue::Doc(d), list(vec![fold(10, 12, "…")])],
    ));
    assert_eq!(kept, ServiceValue::Int(1));
    assert_eq!(ed.document(d).unwrap().fold_ranges().iter().count(), 1);
    assert_eq!(
        ready(call(&mut ed, "clear", vec![ServiceValue::Doc(d)])),
        ServiceValue::Bool(true)
    );
    let doc = ed.document(d).unwrap();
    assert!(doc.semantic().spans().is_empty());
    assert_eq!(doc.fold_ranges().iter().count(), 0);
}
