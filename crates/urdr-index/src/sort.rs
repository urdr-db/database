//! Sorting more key-value records than fit in memory, for an index
//! rebuild (decision `bulk-import`) and for the entries of a document too
//! big to index in memory.
//!
//! Records collect in one buffer until it holds the memory budget; then
//! they are sorted by key and written to a run file in the database
//! directory.
//! At the end the runs, and what is still in memory, are merged in key
//! order. Run files are named `~sort-run-N`, created in order and removed
//! newest first, so what a crash leaves behind is always runs 0 to some N,
//! and the next sort removes them before it starts.
//!
//! Sorting a buffer uses several threads (decision `parallel-builds`):
//! each sorts a slice of it, and the sorted slices are then merged.
//! Records with equal keys keep the order they were added in, so the
//! runs, and what the sorter hands back, are the same whatever the
//! number of threads.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io;
use std::path::{Path, PathBuf};

use urdr_io::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};
use urdr_txn::TxnError;

use crate::path::{IndexError, Result, corrupt};

/// Bytes read or written at once from a run file.
const BLOCK: usize = 1 << 20;

/// Each record is the key length and the value length (2 bytes each,
/// little-endian), the key and the value.
const HEADER: usize = 4;

/// Most threads a sort uses, the caller's included.
const MAX_SORT_THREADS: usize = 8;

/// Fewest records worth sorting on a thread of their own.
const MIN_PER_THREAD: usize = 16 * 1024;

fn io_error(e: io::Error) -> IndexError {
    IndexError::Txn(TxnError::Storage(e.into()))
}

fn opts() -> OpenOptions {
    OpenOptions {
        create: true,
        direct: DirectIo::Off,
    }
}

fn run_path(dir: &Path, name: &str, n: usize) -> PathBuf {
    dir.join(format!("~sort-{name}-{n}"))
}

/// The record at `at` of `buf`: key and value.
fn record(buf: &[u8], at: usize) -> (&[u8], &[u8]) {
    let k = usize::from(u16::from_le_bytes([buf[at], buf[at + 1]]));
    let v = usize::from(u16::from_le_bytes([buf[at + 2], buf[at + 3]]));
    let key = &buf[at + HEADER..at + HEADER + k];
    (key, &buf[at + HEADER + k..at + HEADER + k + v])
}

/// Collects records and hands them back in key order.
pub struct Sorter<F: Fs> {
    fs: F,
    dir: PathBuf,
    /// Run files are `~sort-<name>-N`.
    name: &'static str,
    budget: usize,
    buf: Vec<u8>,
    starts: Vec<usize>,
    /// Run files written so far, with their lengths in bytes.
    runs: Vec<(PathBuf, u64)>,
    /// Threads a sort may use, the caller's included.
    threads: usize,
}

impl<F: Fs> std::fmt::Debug for Sorter<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sorter")
            .field("name", &self.name)
            .field("runs", &self.runs.len())
            .finish_non_exhaustive()
    }
}

impl<F: Fs> Sorter<F> {
    /// A sorter spilling to run files in `dir` once `budget` bytes of
    /// records are in memory. Removes the runs an earlier sort left.
    pub async fn new(fs: F, dir: &Path, budget: usize) -> Result<Self> {
        Self::named(fs, dir, "run", budget).await
    }

    /// Like [`new`](Self::new), with run files `~sort-<name>-N`, so sorts
    /// with different names can run side by side.
    pub async fn named(fs: F, dir: &Path, name: &'static str, budget: usize) -> Result<Self> {
        for n in 0.. {
            match fs.remove(&run_path(dir, name, n)).await {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(io_error(e)),
            }
        }
        Ok(Self {
            fs,
            dir: dir.to_path_buf(),
            name,
            budget,
            buf: Vec::new(),
            starts: Vec::new(),
            runs: Vec::new(),
            threads: std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .min(MAX_SORT_THREADS),
        })
    }

    /// Adds a record.
    pub async fn push(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        let (Ok(k), Ok(v)) = (u16::try_from(key.len()), u16::try_from(value.len())) else {
            return Err(corrupt("sorted record over 64 KiB"));
        };
        if !self.buf.is_empty() && self.buf.len() + HEADER + key.len() + value.len() > self.budget {
            self.spill().await?;
        }
        self.starts.push(self.buf.len());
        self.buf.extend_from_slice(&k.to_le_bytes());
        self.buf.extend_from_slice(&v.to_le_bytes());
        self.buf.extend_from_slice(key);
        self.buf.extend_from_slice(value);
        Ok(())
    }

    /// The same sorter using up to `threads` threads to sort, its
    /// caller's included. What it hands back is the same whatever the
    /// number.
    #[cfg(test)]
    fn threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Sorts the records in memory by key, then by the order they were
    /// added in.
    fn sort(&mut self) {
        let buf = &self.buf;
        // Records start in increasing order, so comparing starts after
        // keys keeps equal keys in the order they came.
        let order = |a: &usize, b: &usize| record(buf, *a).0.cmp(record(buf, *b).0).then(a.cmp(b));
        let threads = self.threads.min(self.starts.len() / MIN_PER_THREAD).max(1);
        if threads == 1 {
            self.starts.sort_unstable_by(order);
            return;
        }
        let per = self.starts.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let mut parts = self.starts.chunks_mut(per);
            // The caller's thread sorts the first slice.
            let first = parts.next();
            for part in parts {
                // If no thread starts, the slice stays as it is, and the
                // stable sort below sorts it.
                let _ = std::thread::Builder::new()
                    .name("urdr-index-sort".into())
                    .spawn_scoped(scope, move || part.sort_unstable_by(order));
            }
            if let Some(first) = first {
                first.sort_unstable_by(order);
            }
        });
        // The slices are sorted runs, which a stable sort finds and
        // merges; this also sorts any slice no thread took.
        self.starts.sort_by(order);
    }

    /// Sorts what is in memory and writes it to the next run file.
    async fn spill(&mut self) -> Result<()> {
        self.sort();
        let path = run_path(&self.dir, self.name, self.runs.len());
        let file = self.fs.open(&path, opts()).await.map_err(io_error)?;
        // A crash that lost the entry of an earlier run may have left this
        // one behind; its old bytes must not follow the new ones.
        file.set_len(0).await.map_err(io_error)?;
        let mut out = Vec::with_capacity(BLOCK);
        let mut written = 0u64;
        for &at in &self.starts {
            let (k, v) = record(&self.buf, at);
            out.extend_from_slice(&self.buf[at..at + HEADER + k.len() + v.len()]);
            if out.len() >= BLOCK {
                written += write_block(&file, &mut out, written, false).await?;
            }
        }
        let len = written + out.len() as u64;
        write_block(&file, &mut out, written, true).await?;
        self.runs.push((path, len));
        self.buf.clear();
        self.starts.clear();
        Ok(())
    }

    /// Every record, in key order. Records with equal keys come in no
    /// particular order.
    pub async fn finish(mut self) -> Result<Merged<F>> {
        let mut sources = Vec::new();
        if !self.runs.is_empty() && !self.buf.is_empty() {
            self.spill().await?;
        }
        if self.runs.is_empty() {
            self.sort();
            sources.push(Source::Memory {
                buf: std::mem::take(&mut self.buf),
                starts: std::mem::take(&mut self.starts).into_iter(),
            });
        } else {
            for (path, len) in &self.runs {
                let file = self.fs.open(path, opts()).await.map_err(io_error)?;
                sources.push(Source::File {
                    file,
                    len: *len,
                    read: 0,
                    data: Vec::new(),
                    at: 0,
                });
            }
        }
        let mut merged = Merged {
            fs: self.fs,
            runs: self.runs.into_iter().map(|(p, _)| p).collect(),
            sources,
            heap: BinaryHeap::new(),
        };
        for i in 0..merged.sources.len() {
            if let Some(r) = merged.sources[i].next().await? {
                merged.heap.push(Reverse((r, i)));
            }
        }
        Ok(merged)
    }
}

/// Writes `out` at `offset`, all of it when `last` (padded to the
/// alignment), else the aligned part; keeps the rest in `out`. Returns the
/// bytes of records written.
async fn write_block<T: File>(file: &T, out: &mut Vec<u8>, offset: u64, last: bool) -> Result<u64> {
    let n = if last {
        out.len()
    } else {
        out.len() / IO_ALIGN * IO_ALIGN
    };
    if n == 0 {
        return Ok(0);
    }
    let mut io = IoBuf::with_len(n.div_ceil(IO_ALIGN) * IO_ALIGN);
    io.as_mut_slice()[..n].copy_from_slice(&out[..n]);
    let (_, r) = file.write_at(io, offset).await;
    r.map_err(io_error)?;
    out.drain(..n);
    Ok(n as u64)
}

type Record = (Vec<u8>, Vec<u8>);

enum Source<T> {
    Memory {
        buf: Vec<u8>,
        starts: std::vec::IntoIter<usize>,
    },
    File {
        file: T,
        len: u64,
        /// Bytes of the file read so far.
        read: u64,
        /// Read bytes not yet consumed start at `at`.
        data: Vec<u8>,
        at: usize,
    },
}

impl<T: File> Source<T> {
    async fn next(&mut self) -> Result<Option<Record>> {
        match self {
            Self::Memory { buf, starts } => Ok(starts.next().map(|at| {
                let (k, v) = record(buf, at);
                (k.to_vec(), v.to_vec())
            })),
            Self::File {
                file,
                len,
                read,
                data,
                at,
            } => loop {
                let rest = &data[*at..];
                if rest.len() >= HEADER {
                    let k = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
                    let v = usize::from(u16::from_le_bytes([rest[2], rest[3]]));
                    if rest.len() >= HEADER + k + v {
                        let (key, value) = record(data, *at);
                        let r = (key.to_vec(), value.to_vec());
                        *at += HEADER + k + v;
                        return Ok(Some(r));
                    }
                }
                if *read >= *len {
                    if rest.is_empty() {
                        return Ok(None);
                    }
                    return Err(corrupt("sort run ends inside a record"));
                }
                data.drain(..*at);
                *at = 0;
                let want = BLOCK.min((*len - *read).div_ceil(IO_ALIGN as u64) as usize * IO_ALIGN);
                let (io, r) = file.read_at(IoBuf::with_len(want), *read).await;
                r.map_err(io_error)?;
                let got = want.min((*len - *read) as usize);
                data.extend_from_slice(&io.as_slice()[..got]);
                *read += got as u64;
            },
        }
    }
}

/// The records of a [`Sorter`] in key order. Removes its run files when
/// [`close`](Self::close)d.
pub struct Merged<F: Fs> {
    fs: F,
    runs: Vec<PathBuf>,
    sources: Vec<Source<F::File>>,
    heap: BinaryHeap<Reverse<(Record, usize)>>,
}

impl<F: Fs> std::fmt::Debug for Merged<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Merged")
            .field("runs", &self.runs.len())
            .finish_non_exhaustive()
    }
}

impl<F: Fs> Merged<F> {
    /// The next record in key order.
    pub async fn next(&mut self) -> Result<Option<Record>> {
        let Some(Reverse((r, i))) = self.heap.pop() else {
            return Ok(None);
        };
        if let Some(n) = self.sources[i].next().await? {
            self.heap.push(Reverse((n, i)));
        }
        Ok(Some(r))
    }

    /// Removes the run files, newest first.
    pub async fn close(self) -> Result<()> {
        drop(self.sources);
        for path in self.runs.iter().rev() {
            self.fs.remove(path).await.map_err(io_error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use urdr_sim::{Sim, SimFs, SimHandle};

    const DIR: &str = "/db";

    fn exists(fs: &SimFs, h: &SimHandle, n: usize) -> bool {
        let opts = OpenOptions {
            create: false,
            direct: DirectIo::Off,
        };
        h.block_on(fs.open(&run_path(Path::new(DIR), "run", n), opts))
            .unwrap()
            .is_ok()
    }

    /// Random records, some keys repeated, some empty values, a few large.
    fn records(h: &SimHandle, n: usize) -> Vec<Record> {
        (0..n)
            .map(|_| {
                let klen = 1 + h.random_below(30) as usize;
                let key: Vec<u8> = (0..klen).map(|_| b'a' + h.random_below(3) as u8).collect();
                let vlen = match h.random_below(20) {
                    0 => 0,
                    1 => 5_000 + h.random_below(3_000) as usize,
                    _ => h.random_below(200) as usize,
                };
                (key, (0..vlen).map(|_| h.random_below(256) as u8).collect())
            })
            .collect()
    }

    async fn sort_all(fs: &SimFs, input: &[Record], budget: usize) -> (Vec<Record>, Merged<SimFs>) {
        sort_on(fs, input, budget, 1).await
    }

    async fn sort_on(
        fs: &SimFs,
        input: &[Record],
        budget: usize,
        threads: usize,
    ) -> (Vec<Record>, Merged<SimFs>) {
        let mut s = Sorter::new(fs.clone(), Path::new(DIR), budget)
            .await
            .unwrap()
            .threads(threads);
        for (k, v) in input {
            s.push(k, v).await.unwrap();
        }
        let mut m = s.finish().await.unwrap();
        let mut out = Vec::new();
        while let Some(r) = m.next().await.unwrap() {
            out.push(r);
        }
        (out, m)
    }

    #[test]
    fn records_come_back_in_key_order_from_memory_and_from_runs() {
        let sim = Sim::new(5);
        let fs = sim.fs();
        let h = sim.handle();
        let input = records(&h, 3_000);
        let mut want = input.clone();
        want.sort();
        // All in memory, one run per few records, and in between.
        for budget in [usize::MAX, 4_096, 300_000] {
            let (mut got, m) = h.block_on(sort_all(&fs, &input, budget)).unwrap();
            assert!(got.windows(2).all(|w| w[0].0 <= w[1].0), "budget {budget}");
            got.sort();
            assert_eq!(got, want, "budget {budget}");
            let runs = m.runs.len();
            assert_eq!(runs > 0, budget != usize::MAX);
            assert!(runs < 2 || exists(&fs, &h, runs - 1));
            h.block_on(m.close()).unwrap().unwrap();
            assert!(!exists(&fs, &h, 0));
        }
        // Nothing at all.
        let (got, m) = h.block_on(sort_all(&fs, &[], 64)).unwrap();
        assert!(got.is_empty() && m.runs.is_empty());
    }

    /// Enough records for several threads to sort, with many equal keys:
    /// every number of threads gives the same records in the same order,
    /// in memory equal keys in the order they were added.
    #[test]
    fn records_come_back_the_same_on_any_number_of_threads() {
        let sim = Sim::new(8);
        let fs = sim.fs();
        let h = sim.handle();
        let input: Vec<Record> = (0..4 * MIN_PER_THREAD + 123)
            .map(|i| {
                let key: Vec<u8> = (0..1 + h.random_below(4))
                    .map(|_| b'a' + h.random_below(4) as u8)
                    .collect();
                (key, (i as u32).to_le_bytes().to_vec())
            })
            .collect();
        let mut stable = input.clone();
        stable.sort_by(|a, b| a.0.cmp(&b.0));
        for budget in [usize::MAX, 600_000] {
            let mut first: Option<Vec<Record>> = None;
            for threads in [1, 2, 3, 4, 8] {
                let (got, m) = h.block_on(sort_on(&fs, &input, budget, threads)).unwrap();
                h.block_on(m.close()).unwrap().unwrap();
                if budget == usize::MAX {
                    assert_eq!(got, stable, "{threads} threads");
                }
                match &first {
                    Some(f) => assert_eq!(&got, f, "budget {budget}, {threads} threads"),
                    None => first = Some(got),
                }
            }
        }
    }

    #[test]
    fn a_new_sort_removes_the_runs_an_unfinished_one_left() {
        let sim = Sim::new(6);
        let fs = sim.fs();
        let h = sim.handle();
        let input = records(&h, 500);
        let (_, m) = h.block_on(sort_all(&fs, &input, 2_048)).unwrap();
        let runs = m.runs.len();
        assert!(runs > 3);
        drop(m);
        assert!(exists(&fs, &h, runs - 1));
        h.block_on(Sorter::new(fs.clone(), Path::new(DIR), 64))
            .unwrap()
            .unwrap();
        assert!((0..runs).all(|n| !exists(&fs, &h, n)));
    }

    #[test]
    fn records_over_64_kib_are_refused() {
        let sim = Sim::new(7);
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let mut s = Sorter::new(fs, Path::new(DIR), 1 << 20).await.unwrap();
            assert!(s.push(&[1; 70_000], b"").await.is_err());
            assert!(s.push(b"k", &[1; 70_000]).await.is_err());
            s.push(&[1; 65_535], &[2; 65_535]).await.unwrap();
        })
        .unwrap();
    }
}
