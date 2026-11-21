//! Sorting more key-value records than fit in memory, for an index
//! rebuild (decision `bulk-import`).
//!
//! Records collect in one buffer until it holds the memory budget; then
//! they are sorted by key and written to a run file in the database
//! directory.
//! At the end the runs, and what is still in memory, are merged in key
//! order. Run files are named `~sort-run-N`, created in order and removed
//! newest first, so what a crash leaves behind is always runs 0 to some N,
//! and the next sort removes them before it starts.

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

fn io_error(e: io::Error) -> IndexError {
    IndexError::Txn(TxnError::Storage(e.into()))
}

fn opts() -> OpenOptions {
    OpenOptions {
        create: true,
        direct: DirectIo::Off,
    }
}

fn run_path(dir: &Path, n: usize) -> PathBuf {
    dir.join(format!("~sort-run-{n}"))
}

/// The record at `at` of `buf`: key and value.
fn record(buf: &[u8], at: usize) -> (&[u8], &[u8]) {
    let k = usize::from(u16::from_le_bytes([buf[at], buf[at + 1]]));
    let v = usize::from(u16::from_le_bytes([buf[at + 2], buf[at + 3]]));
    let key = &buf[at + HEADER..at + HEADER + k];
    (key, &buf[at + HEADER + k..at + HEADER + k + v])
}

/// Collects records and hands them back in key order.
pub(crate) struct Sorter<F: Fs> {
    fs: F,
    dir: PathBuf,
    budget: usize,
    buf: Vec<u8>,
    starts: Vec<usize>,
    /// Run files written so far, with their lengths in bytes.
    runs: Vec<(PathBuf, u64)>,
}

impl<F: Fs> Sorter<F> {
    /// A sorter spilling to run files in `dir` once `budget` bytes of
    /// records are in memory. Removes the runs an earlier sort left.
    pub(crate) async fn new(fs: F, dir: &Path, budget: usize) -> Result<Self> {
        for n in 0.. {
            match fs.remove(&run_path(dir, n)).await {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(io_error(e)),
            }
        }
        Ok(Self {
            fs,
            dir: dir.to_path_buf(),
            budget,
            buf: Vec::new(),
            starts: Vec::new(),
            runs: Vec::new(),
        })
    }

    /// Adds a record.
    pub(crate) async fn push(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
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

    fn sort(&mut self) {
        let buf = &self.buf;
        self.starts
            .sort_unstable_by(|&a, &b| record(buf, a).0.cmp(record(buf, b).0));
    }

    /// Sorts what is in memory and writes it to the next run file.
    async fn spill(&mut self) -> Result<()> {
        self.sort();
        let path = run_path(&self.dir, self.runs.len());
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
    pub(crate) async fn finish(mut self) -> Result<Merged<F>> {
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
pub(crate) struct Merged<F: Fs> {
    fs: F,
    runs: Vec<PathBuf>,
    sources: Vec<Source<F::File>>,
    heap: BinaryHeap<Reverse<(Record, usize)>>,
}

impl<F: Fs> Merged<F> {
    /// The next record in key order.
    pub(crate) async fn next(&mut self) -> Result<Option<Record>> {
        let Some(Reverse((r, i))) = self.heap.pop() else {
            return Ok(None);
        };
        if let Some(n) = self.sources[i].next().await? {
            self.heap.push(Reverse((n, i)));
        }
        Ok(Some(r))
    }

    /// Removes the run files, newest first.
    pub(crate) async fn close(self) -> Result<()> {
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
        h.block_on(fs.open(&run_path(Path::new(DIR), n), opts))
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
        let mut s = Sorter::new(fs.clone(), Path::new(DIR), budget)
            .await
            .unwrap();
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
