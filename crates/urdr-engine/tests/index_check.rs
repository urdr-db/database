//! Checking a database's indexes (decision `index-check`): every index is
//! right after any run of random updates, stores and settings, a check
//! runs beside other requests, and it needs `manage`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, FullTextDef, Grant, IndexReport,
    KeyField, KeyType, Privilege, QueryRequest, ScramCredential, Session, StoreMode,
};

const PASSWORD: &str = "a long enough password";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    a.create_fulltext_index("d", "c", "words", FullTextDef::elements("e"))
        .unwrap();
    // Units of several names, which stand in one another.
    let mut parts = FullTextDef::elements("w");
    for name in ["e", "i", "k"] {
        parts.units.extend(FullTextDef::elements(name).units);
    }
    a.create_fulltext_index("d", "c", "parts", parts).unwrap();
    let key = |expr: &str| KeyField {
        expr: expr.into(),
        ty: KeyType::String { collation: None },
    };
    a.create_index("d", "c", "keys", "//e", vec![key("k"), key("@n")])
        .unwrap();
    a.create_index("d", "c", "all", "//k", vec![key("count(//k)")])
        .unwrap();
    (dir, engine)
}

/// A small random number generator (SplitMix64), so that a failing run
/// can be repeated from its seed.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let x = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (x ^ (x >> 31)) % n
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len() as u64) as usize]
    }

    fn words(&mut self) -> String {
        let n = self.below(5);
        let words = ["pes", "Věc", "kočka", "dům", "a", "Příliš žluťoučký"];
        (0..n)
            .map(|_| self.pick(&words))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn entry(&mut self) -> String {
        format!(
            "<e n='{}'>{}<k>v{}</k><w><i>{}</i></w></e>",
            self.below(4),
            self.words(),
            self.below(5),
            self.words()
        )
    }

    fn document(&mut self) -> String {
        // Some with lists and text of more than one record.
        let most = if self.below(4) == 0 { 700 } else { 40 };
        let entries: String = (0..self.below(most)).map(|_| self.entry()).collect();
        format!("<r>{entries}</r>")
    }

    /// An update of some node: not every one is allowed everywhere.
    fn update(&mut self) -> String {
        let at = self.below(150) + 1;
        let one = match self.below(13) {
            0 => "delete node $n".to_owned(),
            1 => format!("insert node {} before $n", self.entry()),
            2 => format!("insert node {} after $n", self.entry()),
            3 => format!("insert node {} as first into $n", self.entry()),
            4 => format!("insert nodes ({}, 'x', <k>1</k>) into $n", self.entry()),
            5 => format!("replace value of node $n with '{}'", self.words()),
            6 => format!("replace node $n with {}", self.entry()),
            7 => format!("rename node $n as '{}'", self.pick(&["e", "k", "w", "q"])),
            8 => format!("insert node attribute n {{ '{}' }} into $n", self.below(4)),
            9 => format!(
                "insert node attribute xml:lang {{ '{}' }} into $n",
                self.pick(&["cs", "en", "la"])
            ),
            10 => "insert node <!-- a note --> after $n".to_owned(),
            11 => format!(
                "insert node <lb break='{}'/> before $n",
                self.pick(&["no", "yes"])
            ),
            _ => format!(
                "insert node text {{ '{} ' }} as first into $n",
                self.words()
            ),
        };
        let nodes = self.pick(&["//node()", "//*", "//@*", "//e", "//k", "//text()"]);
        let many = self.below(5) == 0;
        if many {
            format!("for $n in ({nodes})[position() mod {at} = 0] return {one}")
        } else {
            format!(
                "let $all := {nodes} for $n in $all[{at} mod max((count($all), 1)) + 1] return {one}"
            )
        }
    }
}

fn update(s: &Session, query: &str, path: &str) -> bool {
    let request = QueryRequest {
        query: query.into(),
        context: Some(DocumentRef {
            database: "d".into(),
            path: path.into(),
        }),
        ..QueryRequest::default()
    };
    match s.execute_update(&request, &CancelToken::new()) {
        Ok(done) => {
            done.items.for_each(|i| drop(i.unwrap()));
            done.documents_changed > 0
        }
        // What XQuery Update forbids, and a second root element.
        Err(e) => {
            let code = e.code.to_string();
            let refused = code.contains("XU") || code == "urdr:DOC0001";
            assert!(refused, "{query}: {e:?}");
            false
        }
    }
}

fn store(s: &Session, path: &str, xml: String) {
    s.store_document("d", path, StoreMode::Upsert, xml.into_bytes())
        .unwrap();
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

fn assert_sound(r: &IndexReport, what: &str) {
    assert!(r.problems.is_empty(), "{what}: {:#?}", r.problems);
}

/// Random updates leave every index as a build from the documents would
/// make it. `URDR_EDIT_RUNS` sets how many runs of 60 updates.
#[test]
fn random_updates_leave_every_index_right() {
    let runs = std::env::var("URDR_EDIT_RUNS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(4);
    for seed in 0..runs {
        let (_dir, engine) = engine();
        let s = engine.session("admin");
        let mut rng = Rng(seed);
        let mut changed = 0;
        for path in ["c/1.xml", "c/2.xml"] {
            store(&s, path, rng.document());
        }
        for step in 0..60 {
            let path = rng.pick(&["c/1.xml", "c/2.xml"]);
            let query = rng.update();
            changed += u32::from(update(&s, &query, path));
            if rng.below(12) == 0 {
                store(&s, path, rng.document());
            }
            if rng.below(25) == 0 {
                // Packs the full-text entries of many documents together.
                s.compact_database("d").unwrap();
            }
            if step % 10 == 9 {
                let r = s.check_indexes("d", &CancelToken::new()).unwrap();
                assert_sound(
                    &r,
                    &format!("seed {seed}, step {step}, last update {query}"),
                );
            }
        }
        assert!(changed > 20, "{changed} updates changed something");
    }
}

/// Requests go on while a check runs, and it reports the database as it
/// was when it began.
#[test]
fn a_check_runs_beside_other_requests() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let mut rng = Rng(9);
    for n in 0..60 {
        store(&s, &format!("c/{n}.xml"), rng.document());
    }
    let done = AtomicBool::new(false);
    std::thread::scope(|t| {
        let writer = t.spawn(|| {
            let s = engine.session("admin");
            let mut rng = Rng(10);
            let mut writes = 0;
            while !done.load(Ordering::Relaxed) {
                let path = format!("c/{}.xml", rng.below(60));
                if rng.below(3) == 0 {
                    store(&s, &path, rng.document());
                } else {
                    update(&s, &rng.update(), &path);
                }
                writes += 1;
            }
            writes
        });
        for _ in 0..15 {
            let r = s.check_indexes("d", &CancelToken::new()).unwrap();
            assert_sound(&r, "beside writes");
            assert_eq!(r.documents, 60);
        }
        done.store(true, Ordering::Relaxed);
        assert!(writer.join().unwrap() > 0);
    });
}

#[test]
fn a_check_needs_manage_and_an_existing_database() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_user("writer", PASSWORD).unwrap();
    let of_all = |privilege| Grant::Database {
        database: "d".into(),
        privilege,
    };
    a.grant_user("writer", of_all(Privilege::Write)).unwrap();
    let w = engine.session("writer");
    assert_eq!(
        code(w.check_indexes("d", &CancelToken::new())),
        "urdr:PERM0001"
    );
    a.grant_user("writer", of_all(Privilege::Manage)).unwrap();
    assert_eq!(
        w.check_indexes("d", &CancelToken::new()).unwrap(),
        IndexReport::default()
    );
    assert_eq!(
        code(a.check_indexes("missing", &CancelToken::new())),
        "urdr:RES0001"
    );
    let stopped = CancelToken::new();
    stopped.cancel();
    assert_eq!(code(a.check_indexes("d", &stopped)), "urdr:CANC0001");
}
