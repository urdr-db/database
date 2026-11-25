//! Stored documents fetched on the database's thread in batches and
//! decoded on the caller's (decision `caller-thread-decode`): what a read
//! gives is what one job gave before, with other callers, writers and
//! compactions at work between its batches.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, QueryRequest, ScramCredential, Session,
    StoreMode,
};

const PASSWORD: &str = "a long enough password";

/// Documents in the collection: together several batches of chunks.
const DOCS: usize = 24;

/// About `words` words that do not compress well, so that a document's
/// stored size is close to its length.
fn noise(seed: u64, words: u64) -> String {
    (0..words)
        .map(|i| {
            format!(
                "{:x}",
                (i + seed * 7919).wrapping_mul(2_654_435_761) % 1_000_003
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Document `n` at version `v`: about 60 KB, with entries an index finds.
fn document(n: usize, v: u32) -> String {
    let entries: String = (0..10)
        .map(|e| {
            format!(
                "<entry id=\"d{n}e{e}\"><v>{v}</v><text>{}</text></entry>",
                noise((n * 10 + e) as u64, 1_000)
            )
        })
        .collect();
    format!("<doc n=\"{n}\"><v>{v}</v>{entries}</doc>")
}

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    for n in 0..DOCS {
        store(&a, n, 0);
    }
    (dir, engine)
}

fn store(s: &Session, n: usize, v: u32) {
    s.store_document(
        "d",
        &format!("c/{n:03}.xml"),
        StoreMode::Upsert,
        document(n, v).into_bytes(),
    )
    .unwrap();
}

fn run(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

/// A query that reads every document whole.
const WHOLE: &str = "for $d in collection(\"d/c\") return \
     concat($d/doc/@n, \":\", count($d//entry), \":\", string-length(string-join($d//text, \"\")))";

fn whole_expected() -> Vec<String> {
    (0..DOCS)
        .map(|n| {
            let text: usize = (0..10)
                .map(|e| noise((n * 10 + e) as u64, 1_000).chars().count())
                .sum();
            format!("{n}:10:{text}")
        })
        .collect()
}

#[test]
fn a_collection_read_in_batches_gives_every_document_in_order() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    assert_eq!(run(&a, WHOLE).unwrap(), whole_expected());
    // Read in part, for index hits in every document.
    let hits = run(
        &a,
        "collection(\"d/c\")//entry[@id = (\"d0e3\", \"d11e9\", \"d23e0\")]/v/string()",
    )
    .unwrap();
    assert_eq!(hits, ["0", "0", "0"]);
    // A document far bigger than one batch comes back as it was stored.
    let big = format!("<big>{}</big>", noise(1, 200_000));
    assert!(big.len() > 1_000_000);
    a.store_document(
        "d",
        "c/big.xml",
        StoreMode::Create,
        big.clone().into_bytes(),
    )
    .unwrap();
    let back = a.retrieve_document("d", "c/big.xml").unwrap();
    assert_eq!(String::from_utf8(back.to_vec()).unwrap(), big);
    let length = run(&a, "string-length(doc(\"d/c/big.xml\")/big)").unwrap();
    assert_eq!(length, [(big.len() - "<big></big>".len()).to_string()]);
}

/// Every batch of a read sees the snapshot its first batch saw: a
/// transaction that changes all documents at once is seen whole or not at
/// all, however many commits land between a read's batches.
#[test]
fn a_read_sees_one_snapshot_while_writers_commit() {
    let (_dir, e) = engine();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let a = e.session("admin");
            let mut v = 0;
            while !stop.load(Ordering::Relaxed) {
                v += 1;
                let t = a.begin("d").unwrap();
                for n in 0..DOCS {
                    t.store_document(
                        &format!("c/{n:03}.xml"),
                        StoreMode::Replace,
                        document(n, v).into_bytes(),
                    )
                    .unwrap();
                }
                t.commit().unwrap();
            }
            v
        });
        let readers: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    let a = e.session("admin");
                    let mut seen = Vec::new();
                    for _ in 0..12 {
                        // One version in all documents, and all of them.
                        let versions = run(
                            &a,
                            "for $d in collection(\"d/c\") return \
                             string-join(distinct-values($d//v), \",\")",
                        )
                        .unwrap();
                        assert_eq!(versions.len(), DOCS);
                        assert!(versions.iter().all(|v| *v == versions[0]), "{versions:?}");
                        seen.push(versions[0].parse::<u32>().unwrap());
                    }
                    seen
                })
            })
            .collect();
        for r in readers {
            let seen = r.join().unwrap();
            assert!(seen.is_sorted(), "{seen:?}");
        }
        stop.store(true, Ordering::Relaxed);
        assert!(writer.join().unwrap() > 0);
    });
}

/// A compaction asked for while reads are between batches waits for them
/// and then runs; no read fails or sees anything else than before.
#[test]
fn a_compaction_waits_for_the_reads_between_batches() {
    let (_dir, e) = engine();
    let expected = whole_expected();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    let a = e.session("admin");
                    let mut reads = 0;
                    while !stop.load(Ordering::Relaxed) {
                        assert_eq!(run(&a, WHOLE).unwrap(), expected);
                        reads += 1;
                    }
                    reads
                })
            })
            .collect();
        let a = e.session("admin");
        for _ in 0..3 {
            let report = a.compact_database("d").unwrap();
            assert!(report.records > 0);
            assert_eq!(run(&a, WHOLE).unwrap(), expected);
        }
        stop.store(true, Ordering::Relaxed);
        for r in readers {
            assert!(r.join().unwrap() > 0);
        }
    });
}

/// Inside a transaction a read is one job, and sees the transaction's
/// own changes in every document.
#[test]
fn a_read_in_a_transaction_sees_its_changes() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let t = a.begin("d").unwrap();
    for n in 0..DOCS {
        t.store_document(
            &format!("c/{n:03}.xml"),
            StoreMode::Replace,
            document(n, 7).into_bytes(),
        )
        .unwrap();
    }
    let request = QueryRequest {
        query: "distinct-values(collection(\"d/c\")/doc/v)".into(),
        ..QueryRequest::default()
    };
    let inside: Vec<String> = t
        .execute(&request, &CancelToken::new())
        .unwrap()
        .items
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect();
    assert_eq!(inside, ["7"]);
    assert_eq!(
        run(&a, "distinct-values(collection(\"d/c\")/doc/v)").unwrap(),
        ["0"]
    );
    t.rollback().unwrap();
    assert_eq!(
        run(&a, "distinct-values(collection(\"d/c\")/doc/v)").unwrap(),
        ["0"]
    );
}
