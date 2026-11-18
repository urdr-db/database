//! P0-05 acceptance test: a toy file-based store survives repeated kills.
//!
//! The store appends checksummed records to one file and fsyncs after each
//! record before acknowledging it. Recovery keeps the longest valid prefix
//! and truncates a torn tail. The invariant: every acknowledged record is
//! present after every kill.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use urdr_crashtest::{CrashTest, RoundEnd, Verify, Worker};

const LOG: &str = "store.log";

fn checksum(b: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for x in b {
        h = (h ^ u32::from(*x)).wrapping_mul(0x0100_0193);
    }
    h
}

/// Returns valid records and the length of the valid prefix.
fn scan(path: &Path) -> std::io::Result<(Vec<String>, u64)> {
    let mut data = Vec::new();
    match File::open(path) {
        Ok(mut f) => {
            f.read_to_end(&mut data)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(e),
    }
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(head) = data.get(at..at + 8) {
        let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let sum = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        let Some(body) = data.get(at + 8..at + 8 + len) else {
            break;
        };
        if checksum(body) != sum {
            break;
        }
        let Ok(s) = String::from_utf8(body.to_vec()) else {
            break;
        };
        out.push(s);
        at += 8 + len;
    }
    Ok((out, at as u64))
}

fn workload(w: &mut Worker) {
    let path = w.dir().join(LOG);
    let (records, valid) = scan(&path).expect("scan");
    let mut f = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .expect("open");
    // Recovery: drop a torn tail.
    f.set_len(valid).expect("truncate");
    f.sync_all().expect("sync");
    f.seek(SeekFrom::End(0)).expect("seek");
    let start = records.len();
    for i in start..start + 2_000 {
        let body = format!("r{}-{i}", w.round());
        let mut rec = Vec::with_capacity(8 + body.len());
        rec.extend_from_slice(&(body.len() as u32).to_le_bytes());
        rec.extend_from_slice(&checksum(body.as_bytes()).to_le_bytes());
        rec.extend_from_slice(body.as_bytes());
        // Write in two halves so crashes can tear a record.
        let (a, b) = rec.split_at(rec.len() / 2);
        f.write_all(a).expect("write");
        w.crash_point();
        f.write_all(b).expect("write");
        w.crash_point();
        f.sync_data().expect("sync");
        w.ack(&body);
        w.crash_point();
    }
}

fn verify(v: &Verify) -> Result<(), String> {
    let (records, _) = scan(&v.dir().join(LOG)).map_err(|e| e.to_string())?;
    let present: std::collections::BTreeSet<&str> = records.iter().map(String::as_str).collect();
    for ack in v.acks() {
        if !present.contains(ack.as_str()) {
            return Err(format!("acknowledged record {ack} is missing"));
        }
    }
    Ok(())
}

#[test]
fn toy_store_survives_kills() {
    let report = CrashTest::new("toy_store_survives_kills")
        .rounds(12)
        .kill_delay(Duration::from_millis(20), Duration::from_millis(150))
        .max_crash_point(300)
        .try_run(workload, verify)
        .unwrap_or_else(|f| panic!("{f}"));
    assert!(report.acks > 0, "no operation was acknowledged: {report:?}");
    assert!(
        report.rounds.iter().any(|e| *e != RoundEnd::Finished),
        "no round was interrupted: {report:?}"
    );
}

/// The harness must catch a store that acknowledges before writing.
fn broken_workload(w: &mut Worker) {
    let path = w.dir().join("broken.log");
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("open");
    for i in 0..10_000 {
        let body = format!("b{}-{i}", w.round());
        w.ack(&body); // Bug: acknowledged before it is written.
        w.crash_point();
        writeln!(f, "{body}").expect("write");
    }
}

fn broken_verify(v: &Verify) -> Result<(), String> {
    let text = std::fs::read_to_string(v.dir().join("broken.log")).unwrap_or_default();
    let lines: std::collections::BTreeSet<&str> = text.lines().collect();
    match v.acks().iter().find(|a| !lines.contains(a.as_str())) {
        Some(a) => Err(format!("acknowledged record {a} is missing")),
        None => Ok(()),
    }
}

#[test]
fn detects_ack_before_write() {
    // Crash points only (no timer kills), so the outcome is deterministic.
    let result = CrashTest::new("detects_ack_before_write")
        .rounds(5)
        .seed(7)
        .kill_delay(Duration::from_secs(60), Duration::from_secs(60))
        .max_crash_point(50)
        .try_run(broken_workload, broken_verify);
    let failure = result.expect_err("the broken store must be caught");
    assert!(failure.message.contains("is missing"), "{failure}");
    let _ = std::fs::remove_dir_all(&failure.dir);
}
