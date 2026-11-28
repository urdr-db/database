//! Administrators set the most threads one query may use while the server
//! runs (decision `kept-limits`). The server keeps the number across
//! restarts; a number of the configuration holds over it.
#![allow(clippy::unwrap_used)]

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, MAX_QUERY_CORES, QueryCoresState, QueryLimits,
    QueryRequest, ScramCredential, Session,
};

const PASSWORD: &str = "a long enough password";

struct Setup {
    data: PathBuf,
    _dir: tempfile::TempDir,
    access: Arc<AccessControl>,
}

impl Setup {
    /// A data folder, a user `plain` and a user `boss` with the `admin`
    /// role.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
        let setup = Self {
            data,
            _dir: dir,
            access: Arc::new(AccessControl::in_memory(admin)),
        };
        let engine = setup.engine(None);
        let a = engine.session("admin");
        a.create_user("plain", PASSWORD).unwrap();
        a.create_user("boss", PASSWORD).unwrap();
        a.add_role("boss", "admin").unwrap();
        setup
    }

    /// The engine as the server would start it, again after a restart,
    /// with `configured` as the configuration's number of threads.
    fn engine(&self, configured: Option<usize>) -> Engine {
        Engine::open(&self.data, self.access.clone())
            .unwrap()
            .with_limits(QueryLimits {
                cores: configured.and_then(NonZeroUsize::new),
                ..QueryLimits::default()
            })
    }

    fn file(&self) -> PathBuf {
        self.data.join("#settings").join("limits.json")
    }
}

fn n(n: usize) -> Option<NonZeroUsize> {
    NonZeroUsize::new(n)
}

fn default() -> usize {
    urdr_xq_exec::default_cores().map_or(1, NonZeroUsize::get)
}

fn state(configured: Option<usize>, kept: Option<usize>) -> QueryCoresState {
    QueryCoresState {
        in_force: configured.or(kept).unwrap_or_else(default),
        configured: configured.and_then(NonZeroUsize::new),
        kept: kept.and_then(NonZeroUsize::new),
        default: default(),
        most: MAX_QUERY_CORES,
    }
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

fn run(s: &Session, query: &str) -> String {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    let mut out = Vec::new();
    for item in s.execute(&request, &CancelToken::new()).unwrap() {
        out.push(String::from_utf8(item.unwrap().data).unwrap());
    }
    out.join(" ")
}

#[test]
fn an_administrator_sets_the_threads_of_a_query_and_the_server_keeps_them() {
    let setup = Setup::new();
    let engine = setup.engine(None);
    let a = engine.session("admin");
    assert_eq!(a.query_cores().unwrap(), state(None, None));
    assert_eq!(engine.limits().threads(), n(default()));

    // It holds at once, for every clone of the engine: the next request
    // of any session runs under it.
    let other = engine.clone();
    assert_eq!(a.set_query_cores(n(2)).unwrap(), state(None, Some(2)));
    assert_eq!(engine.limits().threads(), n(2));
    assert_eq!(other.limits().threads(), n(2));
    assert_eq!(engine.limits().threads_for(1), n(1));
    assert_eq!(engine.limits().threads_for(8), n(2));
    // A user with the admin role sets it as the built-in user does.
    let boss = other.session("boss");
    assert_eq!(boss.set_query_cores(n(7)).unwrap(), state(None, Some(7)));
    assert_eq!(a.query_cores().unwrap(), state(None, Some(7)));

    // The query's answer is the same under every number.
    let query = "sum(for $x in 1 to 3000 return count(<a>{$x}</a>/text()))";
    let under_seven = run(&a, query);
    a.set_query_cores(n(1)).unwrap();
    assert_eq!(run(&a, query), under_seven);
    assert_eq!(under_seven, "3000");

    // After a restart the number is still there.
    a.set_query_cores(n(3)).unwrap();
    drop((a, boss, engine, other));
    let engine = setup.engine(None);
    let a = engine.session("admin");
    assert_eq!(a.query_cores().unwrap(), state(None, Some(3)));
    assert_eq!(engine.limits().threads(), n(3));

    // Forgetting it gives the default back, now and after a restart.
    assert_eq!(a.set_query_cores(None).unwrap(), state(None, None));
    assert_eq!(engine.limits().threads(), n(default()));
    drop((a, engine));
    let engine = setup.engine(None);
    assert_eq!(
        engine.session("admin").query_cores().unwrap(),
        state(None, None)
    );
}

#[test]
fn the_number_of_the_configuration_holds_over_the_administrators() {
    let setup = Setup::new();
    let engine = setup.engine(None);
    engine.session("admin").set_query_cores(n(2)).unwrap();
    drop(engine);

    // The configuration names 8: it holds, and the kept 2 waits.
    let engine = setup.engine(Some(8));
    let a = engine.session("admin");
    assert_eq!(a.query_cores().unwrap(), state(Some(8), Some(2)));
    assert_eq!(engine.limits().threads(), n(8));
    // None can be set while it does, and nothing changes.
    assert_eq!(code(a.set_query_cores(n(3))), "urdr:PERM0001");
    assert_eq!(code(a.set_query_cores(n(8))), "urdr:PERM0001");
    assert_eq!(a.query_cores().unwrap(), state(Some(8), Some(2)));
    drop((a, engine));

    // The configuration names none again: the kept number holds.
    let engine = setup.engine(None);
    assert_eq!(engine.limits().threads(), n(2));
    drop(engine);

    // The kept number can be forgotten while the configuration holds.
    let engine = setup.engine(Some(8));
    let a = engine.session("admin");
    assert_eq!(a.set_query_cores(None).unwrap(), state(Some(8), None));
    drop((a, engine));
    assert_eq!(setup.engine(None).limits().threads(), n(default()));
}

#[test]
fn only_an_administrator_reads_or_sets_the_number() {
    let setup = Setup::new();
    let engine = setup.engine(None);
    let plain = engine.session("plain");
    assert_eq!(code(plain.query_cores()), "urdr:PERM0001");
    assert_eq!(code(plain.set_query_cores(n(1))), "urdr:PERM0001");
    assert_eq!(code(plain.set_query_cores(None)), "urdr:PERM0001");
    assert_eq!(
        engine.session("admin").query_cores().unwrap(),
        state(None, None)
    );
    assert!(!setup.file().exists());
}

#[test]
fn a_number_out_of_range_is_refused_and_one_on_disk_is_left_out() {
    let setup = Setup::new();
    let engine = setup.engine(None);
    let a = engine.session("admin");
    assert_eq!(
        a.set_query_cores(n(MAX_QUERY_CORES)).unwrap(),
        state(None, Some(MAX_QUERY_CORES))
    );
    assert_eq!(
        code(a.set_query_cores(n(MAX_QUERY_CORES + 1))),
        "urdr:RES0003"
    );
    assert_eq!(code(a.set_query_cores(n(usize::MAX))), "urdr:RES0003");
    assert_eq!(a.query_cores().unwrap(), state(None, Some(MAX_QUERY_CORES)));
    drop((a, engine));

    // A file someone wrote by hand: a number out of range, no number, or
    // no JSON at all leaves the default in force.
    for text in [
        r#"{"version": 1, "query_cores": 65}"#,
        r#"{"version": 1, "query_cores": 0}"#,
        r#"{"version": 1, "query_cores": -2}"#,
        r#"{"version": 1, "query_cores": "4"}"#,
        r#"{"version": 1}"#,
        "not json",
        "",
    ] {
        std::fs::write(setup.file(), text).unwrap();
        let engine = setup.engine(None);
        assert_eq!(
            engine.session("admin").query_cores().unwrap(),
            state(None, None),
            "{text}"
        );
    }
    std::fs::write(setup.file(), r#"{"version": 1, "query_cores": 5}"#).unwrap();
    assert_eq!(setup.engine(None).limits().threads(), n(5));
}

#[test]
fn a_number_that_cannot_be_saved_changes_nothing() {
    let setup = Setup::new();
    let engine = setup.engine(None);
    let a = engine.session("admin");
    a.set_query_cores(n(2)).unwrap();
    // Saving leaves the file and nothing else behind.
    let files = std::fs::read_dir(setup.file().parent().unwrap())
        .unwrap()
        .count();
    assert_eq!(files, 1);
    // A folder that is not empty stands where the file goes: the new
    // file cannot be renamed into place.
    std::fs::remove_file(setup.file()).unwrap();
    std::fs::create_dir(setup.file()).unwrap();
    std::fs::write(setup.file().join("in the way"), "").unwrap();
    assert_eq!(code(a.set_query_cores(n(6))), "urdr:STOR0001");
    assert_eq!(a.query_cores().unwrap(), state(None, Some(2)));
    assert_eq!(engine.limits().threads(), n(2));
}
