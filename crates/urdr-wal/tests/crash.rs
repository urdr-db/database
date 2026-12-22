//! P0-16 acceptance: crash the log at random moments on the simulated disk
//! and check that no committed record is lost.
//!
//! Each seed runs several crash cycles. In each cycle, writer tasks append
//! data records and commit, a checkpointer checkpoints and truncates, and
//! the run is cut off at a random moment by a crash that drops, tears and
//! reorders unsynced writes. Recovery must then return every record of
//! every acknowledged commit at or after the redo start, byte for byte, and
//! nothing that was never appended.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_storage_api::Lsn;
use urdr_wal::{Failure, RecordKind, Recovered, Wal, WalConfig, WalError};

const DIR: &str = "/db/wal";
const DB: [u8; 16] = *b"urdr-crash-test!";
const DATA: RecordKind = RecordKind::FIRST_USER;
const CONFIG: WalConfig = WalConfig {
    segment_size: 64 * 1024,
};
const CYCLES: u32 = 3;

/// What the workload knows was appended and acknowledged.
#[derive(Default)]
struct Ledger {
    /// Data records appended, by LSN. A later epoch may reuse the position
    /// of a record that never became durable, so the newest entry wins.
    appended: BTreeMap<Lsn, (u64, Vec<u8>)>,
    /// Acknowledged commits: txn -> (data LSNs, commit LSN).
    committed: BTreeMap<u64, (Vec<Lsn>, Lsn)>,
    /// Redo start of the newest acknowledged checkpoint.
    checkpoint: Lsn,
    next_txn: u64,
}

fn body(txn: u64, i: u64, len: u64) -> Vec<u8> {
    let mut b = txn.to_le_bytes().to_vec();
    b.extend_from_slice(&i.to_le_bytes());
    b.extend((0..len).map(|j| (txn ^ i ^ j) as u8));
    b
}

fn check(rec: &Recovered, ledger: &Ledger) -> Result<(), String> {
    if rec.redo_start < ledger.checkpoint {
        return Err(format!(
            "redo start {} is before acknowledged checkpoint {} (log end {}, {} records)",
            rec.redo_start,
            ledger.checkpoint,
            rec.end,
            rec.records.len()
        ));
    }
    let found: BTreeMap<Lsn, &urdr_wal::Record> = rec.records.iter().map(|r| (r.lsn, r)).collect();
    for r in &rec.records {
        if r.kind == DATA {
            match ledger.appended.get(&r.lsn) {
                Some((txn, b)) if *txn == r.txn && *b == r.body => {}
                _ => return Err(format!("recovered a record never appended at {}", r.lsn)),
            }
        }
    }
    for (txn, (data, commit)) in &ledger.committed {
        if data.first().is_some_and(|first| *first < rec.redo_start) {
            continue; // Covered by a checkpoint.
        }
        for lsn in data {
            let Some(r) = found.get(lsn) else {
                return Err(format!("txn {txn}: committed record at {lsn} lost"));
            };
            let (_, b) = &ledger.appended[lsn];
            if r.txn != *txn || r.body != *b {
                return Err(format!("txn {txn}: record at {lsn} changed"));
            }
        }
        match found.get(commit) {
            Some(r) if r.kind == RecordKind::COMMIT && r.txn == *txn => {}
            _ => return Err(format!("txn {txn}: commit record at {commit} lost")),
        }
    }
    let committed = rec.committed();
    for txn in ledger.committed.keys() {
        let first = ledger.committed[txn]
            .0
            .first()
            .copied()
            .unwrap_or(Lsn::ZERO);
        if first >= rec.redo_start && !committed.contains(txn) {
            return Err(format!("txn {txn} missing from committed()"));
        }
    }
    Ok(())
}

fn cycle(sim: &Sim, wal: Wal<SimFs>, ledger: &Rc<RefCell<Ledger>>) -> Result<(), String> {
    let h = sim.handle();
    let wal = Rc::new(wal);
    for _ in 0..4 {
        let (wal, ledger, h2) = (Rc::clone(&wal), Rc::clone(ledger), h.clone());
        h.spawn(async move {
            loop {
                let txn = {
                    let mut l = ledger.borrow_mut();
                    l.next_txn += 1;
                    l.next_txn
                };
                let mut data = Vec::new();
                let mut prev = Lsn::ZERO;
                for i in 0..1 + h2.random_below(4) {
                    let b = body(txn, i, h2.random_below(3000));
                    let Ok(lsn) = wal.append(DATA, txn, prev, &b) else {
                        return;
                    };
                    ledger.borrow_mut().appended.insert(lsn, (txn, b));
                    data.push(lsn);
                    prev = lsn;
                    h2.yield_now().await;
                }
                match wal.commit(txn, prev).await {
                    Ok(commit) => {
                        ledger.borrow_mut().committed.insert(txn, (data, commit));
                    }
                    Err(_) => return,
                }
                h2.sleep(Duration::from_micros(h2.random_below(300))).await;
            }
        });
    }
    {
        let (wal, ledger, h2) = (Rc::clone(&wal), Rc::clone(ledger), h.clone());
        h.spawn(async move {
            loop {
                h2.sleep(Duration::from_micros(500 + h2.random_below(3000)))
                    .await;
                let redo = wal.durable_lsn();
                if wal.checkpoint(redo).await.is_err() {
                    return;
                }
                ledger.borrow_mut().checkpoint = redo;
                if wal.truncate_before(redo).await.is_err() {
                    return;
                }
            }
        });
    }
    let run = Duration::from_micros(h.random_below(15_000));
    h.run_for(run).map_err(|e| e.to_string())?;
    drop(wal);
    sim.crash();
    Ok(())
}

/// Runs `op`, and after an I/O error crashes and retries, as a restarted
/// process would. A failed sync during create or open must not damage
/// the log.
fn retry<T, Fut>(sim: &Sim, op: impl Fn() -> Fut) -> Result<T, String>
where
    Fut: std::future::Future<Output = urdr_wal::Result<T>>,
{
    let h = sim.handle();
    let mut attempts = 0;
    loop {
        match h.block_on(op()).map_err(|e| e.to_string())? {
            Ok(v) => return Ok(v),
            Err(WalError::Io(_)) if attempts < 20 => {
                // A failed sync is fatal (decision P0-15): the process
                // dies, and whatever had not reached the disk is gone.
                attempts += 1;
                sim.crash();
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn crash_workload(sim: &mut Sim) -> Result<(), String> {
    let fs = sim.fs();
    let dir = Path::new(DIR);
    let wal = retry(sim, || Wal::create(fs.clone(), dir, DB, CONFIG))?;
    let ledger = Rc::new(RefCell::new(Ledger::default()));
    cycle(sim, wal, &ledger)?;
    for n in 0..CYCLES {
        let (wal, rec) = retry(sim, || Wal::open(fs.clone(), dir, DB))
            .map_err(|e| format!("cycle {n}: recovery failed: {e}"))?;
        check(&rec, &ledger.borrow()).map_err(|e| format!("cycle {n}: {e}"))?;
        cycle(sim, wal, &ledger)?;
    }
    Ok(())
}

/// Seeds per sweep: `URDR_SIM_RUNS`, or 1,000. The work package asks for
/// 10,000 seeds per platform; the nightly simulation workflow (Linux) and
/// the release workflow (every platform) run that sweep in release mode,
/// where it takes seconds instead of minutes.
fn runs() -> u64 {
    std::env::var(urdr_sim::runner::RUNS_ENV)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_000)
}

#[test]
fn no_committed_record_is_lost_across_crashes() {
    let crash_faults = std::cell::Cell::new(0u64);
    Runner::new("no_committed_record_is_lost_across_crashes")
        .runs(runs())
        .faults(FaultConfig::default())
        .run(|sim| {
            let result = crash_workload(sim);
            let stats = sim.disk().stats();
            crash_faults.set(crash_faults.get() + stats.crash_dropped + stats.crash_torn);
            result
        });
    if std::env::var(urdr_sim::runner::SEED_ENV).is_err() {
        assert!(crash_faults.get() > 0, "no crash interrupted a write");
    }
}

#[test]
fn crash_runs_are_deterministic() {
    Runner::new("crash_runs_are_deterministic")
        .runs(50)
        .check_determinism(true)
        .run(crash_workload);
}

#[test]
fn failed_syncs_never_lose_acknowledged_commits() {
    let faults = FaultConfig {
        sync_error: 0.02,
        ..FaultConfig::default()
    };
    let poisoned = std::cell::Cell::new(0u64);
    Runner::new("failed_syncs_never_lose_acknowledged_commits")
        .runs(runs() / 10)
        .faults(faults)
        .run(|sim| {
            let result = crash_workload(sim);
            poisoned.set(poisoned.get() + sim.disk().stats().sync_errors);
            result
        });
    if std::env::var(urdr_sim::runner::SEED_ENV).is_err() {
        assert!(poisoned.get() > 0, "no sync failed");
    }
}

/// What a recovery returned is in the database from then on, so a power cut
/// right after it must not take it back: not when the process before died
/// between a write and its sync, and not when that sync failed.
#[test]
fn what_a_recovery_returns_survives_a_power_cut() {
    for big in [false, true] {
        let sim = Sim::with_faults(1, FaultConfig::none());
        let (h, fs, dir) = (sim.handle(), sim.fs(), Path::new(DIR));
        h.block_on(async {
            let wal = Wal::create(fs.clone(), dir, DB, CONFIG).await.unwrap();
            wal.commit(1, Lsn::ZERO).await.unwrap();
            // One block, or a flush of many.
            let len = if big { 40_000 } else { 100 };
            wal.append(DATA, 2, Lsn::ZERO, &body(2, 0, len)).unwrap();
            let segment = dir.join(urdr_wal::format::segment_name(0));
            sim.disk().fail_next_sync_of(segment).unwrap();
            wal.commit(2, Lsn::ZERO).await.unwrap_err();
            assert!(matches!(wal.failure(), Some(Failure::Disk(_))));
        })
        .unwrap();
        // The process restarts; the system still shows it what was written.
        let recovered = h
            .block_on(async {
                let (wal, rec) = Wal::open(fs.clone(), dir, DB).await.unwrap();
                assert_eq!(wal.durable_lsn(), rec.end);
                rec
            })
            .unwrap();
        assert!(recovered.committed().contains(&2));

        sim.crash();
        let fs = sim.fs();
        let (_, after) = h
            .block_on(async { Wal::open(fs, dir, DB).await.unwrap() })
            .unwrap();
        assert_eq!(after.records, recovered.records);
        assert_eq!(after.end, recovered.end);
    }
}

/// A flush that finds the disk full says so, and the log goes on once there
/// is room: opened again, it has every commit it confirmed.
#[test]
fn a_full_disk_is_told_apart_and_recovers_with_room() {
    let sim = Sim::with_faults(1, FaultConfig::none());
    let (h, fs, dir) = (sim.handle(), sim.fs(), Path::new(DIR));
    let segments = |n: u64| n * CONFIG.segment_size + 16 * 1024;
    let limit = |capacity| {
        sim.disk().set_faults(FaultConfig {
            capacity: Some(capacity),
            ..FaultConfig::none()
        });
    };
    limit(segments(2));
    let confirmed = h
        .block_on(async {
            let wal = Wal::create(fs.clone(), dir, DB, CONFIG).await.unwrap();
            assert_eq!(wal.failure(), None);
            let mut txn = 0;
            loop {
                txn += 1;
                let Ok(a) = wal.append(DATA, txn, Lsn::ZERO, &body(txn, 0, 3000)) else {
                    panic!("the log refused a write before a flush failed");
                };
                if wal.commit(txn, a).await.is_err() {
                    break;
                }
            }
            assert_eq!(wal.failure(), Some(Failure::DiskFull));
            assert!(matches!(wal.flush_all().await, Err(WalError::Poisoned)));
            txn - 1
        })
        .unwrap();
    assert!(confirmed > 0);
    limit(segments(4));
    h.block_on(async {
        let (wal, rec) = Wal::open(fs.clone(), dir, DB).await.unwrap();
        assert_eq!(wal.failure(), None);
        for txn in 1..=confirmed {
            assert!(rec.committed().contains(&txn), "commit {txn} is lost");
        }
        wal.commit(confirmed + 2, Lsn::ZERO).await.unwrap();
    })
    .unwrap();
}
