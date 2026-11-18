//! P0-04 acceptance test: a toy key-value store on the simulated disk
//! detects an injected lost write, and the failure replays from its seed.
//!
//! The store is an append-only log plus two checksummed metadata slots.
//! `put` appends a record, syncs the log, then writes the next metadata
//! slot (record count) and syncs it. Recovery trusts the newest valid slot
//! and requires that many valid records in the log. With an honest disk this
//! holds across any crash; a lost write breaks it, and recovery says so.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use urdr_sim::sync::Mutex;
use urdr_sim::{FaultConfig, Runner, Sim, SimDisk, SimHandle, run_seed};

const LOG: &str = "kv.log";
const META: &str = "kv.meta";
const META_SLOT: u64 = 512;
const RECORD_MAGIC: u32 = 0x554B_5631; // "UKV1"
const META_MAGIC: u32 = 0x554B_4D31; // "UKM1"

fn checksum(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

#[derive(Debug, Clone, Copy)]
struct Meta {
    generation: u64,
    count: u64,
    log_end: u64,
}

impl Meta {
    fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(36);
        b.extend_from_slice(&META_MAGIC.to_le_bytes());
        b.extend_from_slice(&self.generation.to_le_bytes());
        b.extend_from_slice(&self.count.to_le_bytes());
        b.extend_from_slice(&self.log_end.to_le_bytes());
        let c = checksum(&b);
        b.extend_from_slice(&c.to_le_bytes());
        b
    }

    fn decode(b: &[u8]) -> Option<Meta> {
        if u32_at(b, 0)? != META_MAGIC || u64_at(b, 28)? != checksum(b.get(..28)?) {
            return None;
        }
        Some(Meta {
            generation: u64_at(b, 4)?,
            count: u64_at(b, 12)?,
            log_end: u64_at(b, 20)?,
        })
    }
}

fn encode_record(key: &str, value: &str) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
    b.extend_from_slice(&(key.len() as u32).to_le_bytes());
    b.extend_from_slice(&(value.len() as u32).to_le_bytes());
    b.extend_from_slice(key.as_bytes());
    b.extend_from_slice(value.as_bytes());
    let c = checksum(&b);
    b.extend_from_slice(&c.to_le_bytes());
    b
}

/// Parses one record at the start of `b`: (key, value, encoded length).
fn decode_record(b: &[u8]) -> Option<(String, String, usize)> {
    if u32_at(b, 0)? != RECORD_MAGIC {
        return None;
    }
    let klen = u32_at(b, 4)? as usize;
    let vlen = u32_at(b, 8)? as usize;
    let body = 12 + klen + vlen;
    if u64_at(b, body)? != checksum(b.get(..body)?) {
        return None;
    }
    let key = String::from_utf8(b.get(12..12 + klen)?.to_vec()).ok()?;
    let value = String::from_utf8(b.get(12 + klen..body)?.to_vec()).ok()?;
    Some((key, value, body + 8))
}

struct KvState {
    meta: Meta,
    map: BTreeMap<String, String>,
}

#[derive(Clone)]
struct ToyKv {
    disk: SimDisk,
    state: Mutex<KvState>,
}

impl ToyKv {
    /// Opens the store, recovering from whatever the disk holds.
    async fn open(disk: SimDisk) -> Result<ToyKv, String> {
        let mut best: Option<Meta> = None;
        if disk.exists(META) {
            for slot in 0..2 {
                let b = disk
                    .read(META, slot * META_SLOT, 36)
                    .await
                    .map_err(|e| e.to_string())?;
                if let Some(m) = Meta::decode(&b) {
                    if best.is_none_or(|x| m.generation > x.generation) {
                        best = Some(m);
                    }
                }
            }
        }
        let meta = best.unwrap_or(Meta {
            generation: 0,
            count: 0,
            log_end: 0,
        });
        let log = if disk.exists(LOG) {
            disk.read(
                LOG,
                0,
                usize::try_from(meta.log_end).map_err(|e| e.to_string())?,
            )
            .await
            .map_err(|e| e.to_string())?
        } else {
            Vec::new()
        };
        let mut map = BTreeMap::new();
        let mut at = 0usize;
        for i in 0..meta.count {
            let Some((k, v, len)) = log.get(at..).and_then(decode_record) else {
                return Err(format!(
                    "lost write detected: metadata generation {} commits {} records but record {i} at offset {at} is missing or corrupt",
                    meta.generation, meta.count
                ));
            };
            map.insert(k, v);
            at += len;
        }
        Ok(ToyKv {
            disk,
            state: Mutex::new(KvState { meta, map }),
        })
    }

    /// Stores `key`. Returns once the write is durable.
    async fn put(&self, key: &str, value: &str) -> Result<(), String> {
        let mut st = self.state.lock().await;
        let rec = encode_record(key, value);
        let err = |e: urdr_sim::DiskError| e.to_string();
        self.disk
            .write(LOG, st.meta.log_end, &rec)
            .await
            .map_err(err)?;
        self.disk.sync(LOG).await.map_err(err)?;
        let next = Meta {
            generation: st.meta.generation + 1,
            count: st.meta.count + 1,
            log_end: st.meta.log_end + rec.len() as u64,
        };
        let slot = next.generation % 2;
        self.disk
            .write(META, slot * META_SLOT, &next.encode())
            .await
            .map_err(err)?;
        self.disk.sync(META).await.map_err(err)?;
        st.meta = next;
        st.map.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    async fn get(&self, key: &str) -> Option<String> {
        self.state.lock().await.map.get(key).cloned()
    }
}

/// Concurrent writers, a crash at a random time, recovery, and a check
/// that every acknowledged put survived.
fn crash_workload(sim: &mut Sim) -> Result<(), String> {
    let h: SimHandle = sim.handle();
    let disk = sim.disk();
    let kv = h
        .block_on(ToyKv::open(disk.clone()))
        .map_err(|e| e.to_string())??;
    let acked: Rc<RefCell<BTreeMap<String, String>>> = Rc::default();
    for writer in 0..4 {
        let kv = kv.clone();
        let acked = Rc::clone(&acked);
        let h2 = h.clone();
        h.spawn(async move {
            for i in 0..50 {
                let key = format!("w{writer}-k{i}");
                let value = format!("v{}", h2.random_u64());
                if kv.put(&key, &value).await.is_ok() {
                    acked.borrow_mut().insert(key, value);
                }
                h2.sleep(Duration::from_micros(h2.random_below(500))).await;
            }
        });
    }
    let run_time = Duration::from_micros(h.random_below(20_000));
    h.run_for(run_time).map_err(|e| e.to_string())?;
    drop(kv);
    sim.crash();

    let kv = h.block_on(ToyKv::open(disk)).map_err(|e| e.to_string())??;
    let expected = acked.borrow().clone();
    for (k, v) in expected {
        let kv = kv.clone();
        let key = k.clone();
        let got = h
            .block_on(async move { kv.get(&key).await })
            .map_err(|e| e.to_string())?;
        if got.as_deref() != Some(v.as_str()) {
            return Err(format!(
                "acknowledged put {k} lost after recovery (found {got:?})"
            ));
        }
    }
    Ok(())
}

#[test]
fn honest_disk_never_loses_acknowledged_puts() {
    let crash_faults = std::cell::Cell::new(0u64);
    Runner::new("honest_disk_never_loses_acknowledged_puts")
        .faults(FaultConfig::default())
        .check_determinism(true)
        .run(|sim| {
            let result = crash_workload(sim);
            let stats = sim.disk().stats();
            crash_faults.set(crash_faults.get() + stats.crash_dropped + stats.crash_torn);
            result
        });
    // The sweep is only meaningful if crashes really hit unsynced writes.
    if std::env::var(urdr_sim::runner::SEED_ENV).is_err() {
        assert!(crash_faults.get() > 0, "no crash interrupted a write");
    }
}

#[test]
fn detects_injected_lost_write_and_replays_from_seed() {
    let faults = FaultConfig {
        lost_write: 0.02,
        ..FaultConfig::default()
    };
    let runner = Runner::new("detects_injected_lost_write_and_replays_from_seed")
        .runs(200)
        .faults(faults.clone());
    let failures = runner.failures(crash_workload);
    assert!(
        !failures.is_empty(),
        "no injected lost write was detected in 200 seeds"
    );

    let detected = failures
        .iter()
        .find(|f| f.message.contains("lost write detected"))
        .expect("the store itself should detect at least one lost write");
    eprintln!("{detected}");

    // Replaying the printed seed reproduces exactly the same failure.
    for failure in [detected, &failures[0]] {
        let replay = run_seed(&failure.test, failure.seed, &faults, crash_workload)
            .expect_err("replaying the seed must fail again");
        assert_eq!(&replay, failure);
    }
}
