//! The server's metrics (decision `server-metrics`): counters and timings
//! an operator's monitoring reads, in the Prometheus text format.
//!
//! [`Metrics`] counts what passes through the server: connections, every
//! Ratatoskr request and login as the [server log](crate::log) records
//! it, and every HTTP API request. [`serve`] answers `GET /metrics` on a
//! listener of its own, in plain HTTP and without a login, so it is off
//! unless `--metrics-listen` names an address, and that address should be
//! one only the monitoring can reach, such as `127.0.0.1:9187`.
//!
//! The page holds no query text, document or user name. It names
//! databases, as they are named in the data directory, in
//! `urdr_database_size_bytes` and `urdr_database_log_bytes`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use urdr_engine::Engine;
use urdr_protocol::v1::{self, FrameType, ServerLogEntry, ServerLogOutcome};

/// Upper bounds, in seconds, of the duration histograms' buckets.
pub const BUCKETS: [f64; 11] = [
    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0, 30.0,
];

/// How a client reached the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Ratatoskr over TLS (ALPN `ratatoskr/1`).
    Ratatoskr,
    /// HTTP/1.1 over TLS: the HTTP API, Studio's files and WebSocket.
    Http,
}

impl Transport {
    fn index(self) -> usize {
        match self {
            Transport::Ratatoskr => 0,
            Transport::Http => 1,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Transport::Ratatoskr => "ratatoskr",
            Transport::Http => "http",
        }
    }
}

const TRANSPORTS: [Transport; 2] = [Transport::Ratatoskr, Transport::Http];

#[derive(Debug, Default, Clone)]
struct Histogram {
    /// Observations per bucket of [`BUCKETS`], not cumulative; the last
    /// slot counts those above every bound.
    buckets: [u64; BUCKETS.len() + 1],
    sum: f64,
    count: u64,
}

impl Histogram {
    fn observe(&mut self, seconds: f64) {
        let slot = BUCKETS
            .iter()
            .position(|&b| seconds <= b)
            .unwrap_or(BUCKETS.len());
        self.buckets[slot] += 1;
        self.sum += seconds;
        self.count += 1;
    }

    fn render(&self, out: &mut String, name: &str, labels: &str) {
        let sep = if labels.is_empty() { "" } else { "," };
        let mut cumulative = 0;
        for (bound, n) in BUCKETS.iter().zip(self.buckets) {
            cumulative += n;
            let _ = writeln!(
                out,
                "{name}_bucket{{{labels}{sep}le=\"{bound}\"}} {cumulative}"
            );
        }
        let _ = writeln!(
            out,
            "{name}_bucket{{{labels}{sep}le=\"+Inf\"}} {}",
            self.count
        );
        let braces = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{labels}}}")
        };
        let _ = writeln!(out, "{name}_sum{braces} {}", self.sum);
        let _ = writeln!(out, "{name}_count{braces} {}", self.count);
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// Ratatoskr requests and logins by (request, outcome).
    requests: BTreeMap<(String, &'static str), u64>,
    /// Their durations by request.
    durations: BTreeMap<String, Histogram>,
    /// HTTP API requests by status code.
    http: BTreeMap<u16, u64>,
    http_durations: Histogram,
    /// Scheduled backups by (database, outcome) (decision
    /// `backup-schedule`).
    backups: BTreeMap<(String, &'static str), u64>,
    /// When each database's last scheduled backup succeeded, in seconds
    /// since the Unix epoch.
    backed_up: BTreeMap<String, f64>,
}

/// The server's counters, shared by every connection.
#[derive(Debug)]
pub struct Metrics {
    started: Instant,
    open: [AtomicU64; 2],
    accepted: [AtomicU64; 2],
    inner: Mutex<Inner>,
    /// The folder of the databases, whose sizes the page reports.
    databases: Option<PathBuf>,
    /// The folder of the backups, if the page reports its disk too.
    backups: Option<PathBuf>,
    /// The engine, which knows whether each database takes changes.
    engine: OnceLock<Engine>,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Metrics {
    /// Counters starting now. With `databases`, the folder holding one
    /// subfolder per database, the page also gives each database's size
    /// on disk.
    pub fn new(databases: Option<PathBuf>) -> Self {
        Self {
            started: Instant::now(),
            open: Default::default(),
            accepted: Default::default(),
            inner: Mutex::default(),
            databases,
            backups: None,
            engine: OnceLock::new(),
        }
    }

    /// Also reports the free space of the disk that holds `backups`.
    #[must_use]
    pub fn with_backups(mut self, backups: Option<PathBuf>) -> Self {
        self.backups = backups;
        self
    }

    /// Also reports whether each database of `engine` takes changes. The
    /// first engine given stays.
    pub fn watch(&self, engine: Engine) {
        let _ = self.engine.set(engine);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Every step leaves the counters consistent.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts a connection that has finished its TLS handshake; it counts
    /// as open until the guard is dropped.
    pub fn connection(self: &Arc<Self>, transport: Transport) -> ConnectionGuard {
        self.accepted[transport.index()].fetch_add(1, Ordering::Relaxed);
        self.open[transport.index()].fetch_add(1, Ordering::Relaxed);
        ConnectionGuard {
            metrics: Arc::clone(self),
            transport,
        }
    }

    /// Counts an entry of the server log: a login or a Ratatoskr request
    /// that ended.
    pub fn record(&self, entry: &ServerLogEntry) {
        // HTTP API requests are counted by status, in `record_http`.
        if entry.transport == crate::log::HTTP_TRANSPORT {
            return;
        }
        let request = request_label(entry.request);
        let outcome = outcome_label(entry.outcome);
        let seconds = Duration::from_micros(entry.elapsed_micros).as_secs_f64();
        let mut inner = self.lock();
        *inner
            .requests
            .entry((request.clone(), outcome))
            .or_default() += 1;
        inner.durations.entry(request).or_default().observe(seconds);
    }

    /// Counts an HTTP API request that was answered with `status` after
    /// `elapsed`.
    pub fn record_http(&self, status: u16, elapsed: Duration) {
        let mut inner = self.lock();
        *inner.http.entry(status).or_default() += 1;
        inner.http_durations.observe(elapsed.as_secs_f64());
    }

    /// Counts a scheduled backup of `database` that succeeded (`ok`) or
    /// failed, at `at`.
    pub fn record_backup(&self, database: &str, ok: bool, at: std::time::SystemTime) {
        let mut inner = self.lock();
        let outcome = if ok { "ok" } else { "failed" };
        *inner
            .backups
            .entry((database.to_owned(), outcome))
            .or_default() += 1;
        if ok {
            let seconds = at
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            inner.backed_up.insert(database.to_owned(), seconds);
        }
    }

    /// The counters as the protocol's `Metrics` message (spec/protocol
    /// §4d, from 1.3).
    pub fn snapshot(&self) -> v1::Metrics {
        let buckets = |h: &Histogram| h.buckets.to_vec();
        let micros = |seconds: f64| (seconds * 1e6).round() as u64;
        let mut out = v1::Metrics {
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            uptime_millis: u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
            connections: TRANSPORTS
                .iter()
                .map(|t| v1::ConnectionMetrics {
                    transport: t.label().to_owned(),
                    open: self.open[t.index()].load(Ordering::Relaxed),
                    total: self.accepted[t.index()].load(Ordering::Relaxed),
                })
                .collect(),
            bucket_bounds_seconds: BUCKETS.to_vec(),
            ..v1::Metrics::default()
        };
        {
            let inner = self.lock();
            let mut by_request: BTreeMap<i32, v1::RequestMetrics> = BTreeMap::new();
            for ((request, outcome), n) in &inner.requests {
                let Some(frame) = frame_of(request) else {
                    continue;
                };
                let m = by_request
                    .entry(frame)
                    .or_insert_with(|| v1::RequestMetrics {
                        request: frame,
                        ..v1::RequestMetrics::default()
                    });
                match *outcome {
                    "ok" => m.ok += n,
                    "error" => m.error += n,
                    "cancelled" => m.cancelled += n,
                    "disconnected" => m.disconnected += n,
                    _ => {}
                }
            }
            for (request, h) in &inner.durations {
                if let Some(m) = frame_of(request).and_then(|f| by_request.get_mut(&f)) {
                    m.total_micros = micros(h.sum);
                    m.buckets = buckets(h);
                }
            }
            out.requests = by_request.into_values().collect();
            out.http_statuses = inner
                .http
                .iter()
                .map(|(&status, &count)| v1::HttpStatusCount {
                    status: u32::from(status),
                    count,
                })
                .collect();
            out.http_total_micros = micros(inner.http_durations.sum);
            out.http_buckets = buckets(&inner.http_durations);
        }
        if let Some(dir) = &self.databases {
            let writable = self.writable();
            out.databases = database_sizes(dir)
                .into_iter()
                .map(|(database, bytes)| v1::DatabaseSize {
                    log_bytes: Some(log_size(&dir.join(&database))),
                    writable: writable.get(&database).copied(),
                    database,
                    bytes,
                })
                .collect();
        }
        out.disks = self.disks();
        out.memory_bytes = resident_memory();
        out
    }

    /// The metrics page, in the Prometheus text format 0.0.4.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# HELP urdr_build_info The running build.\n# TYPE urdr_build_info gauge\nurdr_build_info{{version=\"{}\"}} 1",
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(
            out,
            "# HELP urdr_uptime_seconds Seconds since the server started.\n# TYPE urdr_uptime_seconds gauge\nurdr_uptime_seconds {:.3}",
            self.started.elapsed().as_secs_f64()
        );
        out.push_str(
            "# HELP urdr_connections_open Client connections open now.\n# TYPE urdr_connections_open gauge\n",
        );
        for t in TRANSPORTS {
            let _ = writeln!(
                out,
                "urdr_connections_open{{transport=\"{}\"}} {}",
                t.label(),
                self.open[t.index()].load(Ordering::Relaxed)
            );
        }
        out.push_str(
            "# HELP urdr_connections_total Client connections accepted, after the TLS handshake.\n# TYPE urdr_connections_total counter\n",
        );
        for t in TRANSPORTS {
            let _ = writeln!(
                out,
                "urdr_connections_total{{transport=\"{}\"}} {}",
                t.label(),
                self.accepted[t.index()].load(Ordering::Relaxed)
            );
        }
        {
            let inner = self.lock();
            out.push_str(
                "# HELP urdr_requests_total Ratatoskr requests and logins that ended, by request and outcome.\n# TYPE urdr_requests_total counter\n",
            );
            for ((request, outcome), n) in &inner.requests {
                let _ = writeln!(
                    out,
                    "urdr_requests_total{{request=\"{request}\",outcome=\"{outcome}\"}} {n}"
                );
            }
            out.push_str(
                "# HELP urdr_request_duration_seconds How long Ratatoskr requests and logins took.\n# TYPE urdr_request_duration_seconds histogram\n",
            );
            for (request, h) in &inner.durations {
                h.render(
                    &mut out,
                    "urdr_request_duration_seconds",
                    &format!("request=\"{request}\""),
                );
            }
            out.push_str(
                "# HELP urdr_http_requests_total HTTP API requests, by status code.\n# TYPE urdr_http_requests_total counter\n",
            );
            for (status, n) in &inner.http {
                let _ = writeln!(out, "urdr_http_requests_total{{status=\"{status}\"}} {n}");
            }
            out.push_str(
                "# HELP urdr_http_request_duration_seconds How long HTTP API requests took.\n# TYPE urdr_http_request_duration_seconds histogram\n",
            );
            inner
                .http_durations
                .render(&mut out, "urdr_http_request_duration_seconds", "");
            if !inner.backups.is_empty() {
                out.push_str(
                    "# HELP urdr_scheduled_backups_total Scheduled backups, by database and outcome.\n# TYPE urdr_scheduled_backups_total counter\n",
                );
                for ((database, outcome), n) in &inner.backups {
                    let _ = writeln!(
                        out,
                        "urdr_scheduled_backups_total{{database=\"{}\",outcome=\"{outcome}\"}} {n}",
                        escape(database)
                    );
                }
            }
            if !inner.backed_up.is_empty() {
                out.push_str(
                    "# HELP urdr_scheduled_backup_last_success_timestamp_seconds When the last scheduled backup of each database succeeded.\n# TYPE urdr_scheduled_backup_last_success_timestamp_seconds gauge\n",
                );
                for (database, at) in &inner.backed_up {
                    let _ = writeln!(
                        out,
                        "urdr_scheduled_backup_last_success_timestamp_seconds{{database=\"{}\"}} {at:.0}",
                        escape(database)
                    );
                }
            }
        }
        if let Some(dir) = &self.databases {
            out.push_str(
                "# HELP urdr_database_size_bytes Bytes each database takes on disk.\n# TYPE urdr_database_size_bytes gauge\n",
            );
            for (name, bytes) in database_sizes(dir) {
                let _ = writeln!(
                    out,
                    "urdr_database_size_bytes{{database=\"{}\"}} {bytes}",
                    escape(&name)
                );
            }
            out.push_str(
                "# HELP urdr_database_log_bytes Bytes each database's write-ahead log takes on disk, part of its size.\n# TYPE urdr_database_log_bytes gauge\n",
            );
            for (name, _) in database_sizes(dir) {
                let _ = writeln!(
                    out,
                    "urdr_database_log_bytes{{database=\"{}\"}} {}",
                    escape(&name),
                    log_size(&dir.join(&name))
                );
            }
        }
        if self.engine.get().is_some() {
            out.push_str(
                "# HELP urdr_database_writable Whether each database takes changes: 0 after its disk was full or failed, or if it cannot be opened.\n# TYPE urdr_database_writable gauge\n",
            );
            for (name, writable) in self.writable() {
                let _ = writeln!(
                    out,
                    "urdr_database_writable{{database=\"{}\"}} {}",
                    escape(&name),
                    u8::from(writable)
                );
            }
        }
        self.render_disks(&mut out);
        if let Some(bytes) = resident_memory() {
            let _ = writeln!(
                out,
                "# HELP process_resident_memory_bytes Memory the server uses now.\n# TYPE process_resident_memory_bytes gauge\nprocess_resident_memory_bytes {bytes}"
            );
        }
        out
    }

    /// Whether each database takes changes, by the name of its folder, as
    /// [`database_sizes`] names them.
    fn writable(&self) -> BTreeMap<String, bool> {
        self.engine
            .get()
            .map(Engine::writable_databases)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(name, writable)| Some((urdr_engine::database_folder(&name)?, writable)))
            .collect()
    }

    /// The free space and size of the disks that hold the databases and the
    /// backups. One the system does not answer for is left out.
    fn disks(&self) -> Vec<v1::DiskSpace> {
        [("databases", &self.databases), ("backups", &self.backups)]
            .into_iter()
            .filter_map(|(folder, dir)| {
                let disk = fs4::statvfs(dir.as_ref()?).ok()?;
                Some(v1::DiskSpace {
                    folder: folder.to_owned(),
                    free_bytes: disk.available_space(),
                    size_bytes: disk.total_space(),
                })
            })
            .collect()
    }

    /// The lines of [`Self::disks`].
    fn render_disks(&self, out: &mut String) {
        let disks = self.disks();
        if disks.is_empty() {
            return;
        }
        out.push_str(
            "# HELP urdr_disk_free_bytes Bytes the server can still write on the disk of each folder.\n# TYPE urdr_disk_free_bytes gauge\n",
        );
        for d in &disks {
            let _ = writeln!(
                out,
                "urdr_disk_free_bytes{{folder=\"{}\"}} {}",
                d.folder, d.free_bytes
            );
        }
        out.push_str(
            "# HELP urdr_disk_size_bytes Size of the disk of each folder.\n# TYPE urdr_disk_size_bytes gauge\n",
        );
        for d in &disks {
            let _ = writeln!(
                out,
                "urdr_disk_size_bytes{{folder=\"{}\"}} {}",
                d.folder, d.size_bytes
            );
        }
    }
}

/// The memory this process has in use, where the system tells it in a file
/// (Linux); `None` elsewhere.
fn resident_memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024)
}

/// Keeps a connection counted as open.
#[derive(Debug)]
pub struct ConnectionGuard {
    metrics: Arc<Metrics>,
    transport: Transport,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.metrics.open[self.transport.index()].fetch_sub(1, Ordering::Relaxed);
    }
}

/// The frame type a label of [`request_label`] names.
fn frame_of(label: &str) -> Option<i32> {
    if label == "login" {
        return Some(FrameType::AuthStart as i32);
    }
    FrameType::from_str_name(&format!("FRAME_TYPE_{}", label.to_ascii_uppercase()))
        .map(|t| t as i32)
}

/// `FRAME_TYPE_EXECUTE` as `execute`; a login as `login`.
fn request_label(request: i32) -> String {
    match FrameType::try_from(request) {
        Ok(FrameType::AuthStart) => "login".to_owned(),
        Ok(t) => t
            .as_str_name()
            .trim_start_matches("FRAME_TYPE_")
            .to_ascii_lowercase(),
        Err(_) => "unknown".to_owned(),
    }
}

fn outcome_label(outcome: i32) -> &'static str {
    match ServerLogOutcome::try_from(outcome) {
        Ok(ServerLogOutcome::Ok) => "ok",
        Ok(ServerLogOutcome::Error) => "error",
        Ok(ServerLogOutcome::Cancelled) => "cancelled",
        Ok(ServerLogOutcome::Disconnected) => "disconnected",
        _ => "unknown",
    }
}

/// A label value with `\`, `"` and line breaks escaped.
fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Each database folder under `dir` with the bytes of its files. Folders
/// of databases being created or dropped (named with a leading `~`) and
/// the engine's own (`#settings`, `#schemas`; a database's `#` is escaped)
/// are left out. Only file sizes are read; no database file is opened.
fn database_sizes(dir: &Path) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut sizes: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            (!name.starts_with(['~', '#'])).then(|| (name, folder_size(&e.path())))
        })
        .collect();
    sizes.sort();
    sizes
}

fn folder_size(dir: &Path) -> u64 {
    size_of_files(dir, |_| true)
}

/// Bytes of a database's write-ahead log, whose files are named `wal…`.
fn log_size(database: &Path) -> u64 {
    size_of_files(database, |name| name.starts_with("wal"))
}

/// Bytes of the files and folders in `dir` whose names `wanted` accepts.
fn size_of_files(dir: &Path, wanted: impl Fn(&str) -> bool) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| wanted(&e.file_name().to_string_lossy()))
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Longest request head the metrics listener reads.
const MAX_HEAD: usize = 8192;

/// How long a client of the metrics listener has to send its request.
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);

/// Binds the metrics listener on `addr` (port 0 picks a free port).
///
/// # Errors
/// The address cannot be bound.
pub async fn bind(addr: SocketAddr) -> std::io::Result<TcpListener> {
    TcpListener::bind(addr).await
}

/// Answers `GET /metrics` on `listener` with `metrics`' page until the
/// task is dropped. Any other path gets `404`, any other method `405`.
pub async fn serve(listener: TcpListener, metrics: Arc<Metrics>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let metrics = Arc::clone(&metrics);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(HEAD_TIMEOUT, answer(stream, &metrics)).await;
        });
    }
}

async fn answer(mut stream: TcpStream, metrics: &Metrics) -> std::io::Result<()> {
    let mut head = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    let (method, path) = loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&head) {
            Ok(httparse::Status::Complete(_)) => {
                break (
                    request.method.unwrap_or_default().to_owned(),
                    request.path.unwrap_or_default().to_owned(),
                );
            }
            Ok(httparse::Status::Partial) if head.len() < MAX_HEAD => {}
            _ => return respond(&mut stream, "400 Bad Request", "", false).await,
        }
    };
    let path = path.split('?').next().unwrap_or_default();
    match (method.as_str(), path) {
        ("GET" | "HEAD", "/metrics") => {
            respond(&mut stream, "200 OK", &metrics.render(), method == "HEAD").await
        }
        (_, "/metrics") => respond(&mut stream, "405 Method Not Allowed", "", false).await,
        _ => respond(&mut stream, "404 Not Found", "", false).await,
    }
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    body: &str,
    head_only: bool,
) -> std::io::Result<()> {
    let mut answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if !head_only {
        answer.push_str(body);
    }
    stream.write_all(answer.as_bytes()).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn entry(request: FrameType, outcome: ServerLogOutcome, micros: u64) -> ServerLogEntry {
        ServerLogEntry {
            request: request as i32,
            outcome: outcome as i32,
            elapsed_micros: micros,
            ..ServerLogEntry::default()
        }
    }

    #[test]
    fn counts_requests_by_kind_and_outcome() {
        let m = Metrics::default();
        m.record(&entry(FrameType::Execute, ServerLogOutcome::Ok, 2_000));
        m.record(&entry(FrameType::Execute, ServerLogOutcome::Ok, 3_000));
        m.record(&entry(FrameType::Execute, ServerLogOutcome::Error, 40_000));
        m.record(&entry(FrameType::AuthStart, ServerLogOutcome::Error, 1));
        let page = m.render();
        assert!(page.contains("urdr_requests_total{request=\"execute\",outcome=\"ok\"} 2\n"));
        assert!(page.contains("urdr_requests_total{request=\"execute\",outcome=\"error\"} 1\n"));
        assert!(page.contains("urdr_requests_total{request=\"login\",outcome=\"error\"} 1\n"));
        // 2 ms and 3 ms fall in the 5 ms bucket, 40 ms only from 50 ms on.
        assert!(page.contains(
            "urdr_request_duration_seconds_bucket{request=\"execute\",le=\"0.005\"} 2\n"
        ));
        assert!(
            page.contains(
                "urdr_request_duration_seconds_bucket{request=\"execute\",le=\"0.05\"} 3\n"
            )
        );
        assert!(
            page.contains(
                "urdr_request_duration_seconds_bucket{request=\"execute\",le=\"+Inf\"} 3\n"
            )
        );
        assert!(page.contains("urdr_request_duration_seconds_count{request=\"execute\"} 3\n"));
    }

    #[test]
    fn the_snapshot_holds_the_same_counts() {
        let m = Arc::new(Metrics::default());
        m.record(&entry(FrameType::Execute, ServerLogOutcome::Ok, 2_000));
        m.record(&entry(
            FrameType::Execute,
            ServerLogOutcome::Cancelled,
            3_000_000,
        ));
        m.record(&entry(FrameType::AuthStart, ServerLogOutcome::Error, 10));
        m.record_http(404, Duration::from_millis(2));
        let _open = m.connection(Transport::Http);
        let s = m.snapshot();
        assert_eq!(s.bucket_bounds_seconds, BUCKETS.to_vec());
        assert_eq!(s.connections[1].transport, "http");
        assert_eq!((s.connections[1].open, s.connections[1].total), (1, 1));
        let login = &s.requests[0];
        assert_eq!(login.request, FrameType::AuthStart as i32);
        assert_eq!((login.ok, login.error), (0, 1));
        let execute = &s.requests[1];
        assert_eq!(execute.request, FrameType::Execute as i32);
        assert_eq!((execute.ok, execute.cancelled), (1, 1));
        assert_eq!(execute.total_micros, 3_002_000);
        assert_eq!(execute.buckets.len(), BUCKETS.len() + 1);
        assert_eq!(execute.buckets.iter().sum::<u64>(), 2);
        assert_eq!(execute.buckets[1], 1, "2 ms is in the 5 ms bucket");
        assert_eq!(
            s.http_statuses,
            vec![v1::HttpStatusCount {
                status: 404,
                count: 1
            }]
        );
        assert_eq!(s.http_buckets.iter().sum::<u64>(), 1);
    }

    #[test]
    fn counts_open_connections() {
        let m = Arc::new(Metrics::default());
        let a = m.connection(Transport::Ratatoskr);
        let b = m.connection(Transport::Http);
        drop(b);
        let page = m.render();
        assert!(page.contains("urdr_connections_open{transport=\"ratatoskr\"} 1\n"));
        assert!(page.contains("urdr_connections_open{transport=\"http\"} 0\n"));
        assert!(page.contains("urdr_connections_total{transport=\"http\"} 1\n"));
        drop(a);
        assert!(
            m.render()
                .contains("urdr_connections_open{transport=\"ratatoskr\"} 0\n")
        );
    }

    #[test]
    fn counts_http_requests() {
        let m = Metrics::default();
        m.record_http(200, Duration::from_millis(1));
        m.record_http(401, Duration::from_millis(1));
        m.record_http(200, Duration::from_secs(60));
        let page = m.render();
        assert!(page.contains("urdr_http_requests_total{status=\"200\"} 2\n"));
        assert!(page.contains("urdr_http_requests_total{status=\"401\"} 1\n"));
        assert!(page.contains("urdr_http_request_duration_seconds_bucket{le=\"30\"} 2\n"));
        assert!(page.contains("urdr_http_request_duration_seconds_count 3\n"));
    }

    #[test]
    fn reports_database_sizes_without_temporary_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("books/sub")).unwrap();
        std::fs::write(dir.path().join("books/a"), [0u8; 100]).unwrap();
        std::fs::write(dir.path().join("books/sub/b"), [0u8; 20]).unwrap();
        std::fs::write(dir.path().join("books/wal-0"), [0u8; 7]).unwrap();
        std::fs::create_dir(dir.path().join("~creating-x")).unwrap();
        std::fs::create_dir(dir.path().join("#settings")).unwrap();
        let m = Metrics::new(Some(dir.path().to_owned()));
        let page = m.render();
        assert!(page.contains("urdr_database_size_bytes{database=\"books\"} 127\n"));
        assert!(page.contains("urdr_database_log_bytes{database=\"books\"} 7\n"));
        assert!(!page.contains("creating"));
        assert!(!page.contains("#settings"));
        assert_eq!(m.snapshot().databases.len(), 1);
    }

    #[test]
    fn a_snapshot_gives_the_health() {
        let dir = tempfile::tempdir().unwrap();
        let databases = dir.path().join("databases");
        let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
        let access = Arc::new(urdr_engine::AccessControl::in_memory(admin));
        let engine = Engine::open(&databases, access).unwrap();
        engine.session("admin").create_database("Books").unwrap();
        let m = Metrics::new(Some(databases)).with_backups(Some(dir.path().to_owned()));

        // Without an engine it is unknown whether a database takes changes.
        assert_eq!(m.snapshot().databases[0].writable, None);
        m.watch(engine);
        let s = m.snapshot();
        // Named by its folder, in which capitals are escaped.
        let [books] = s.databases.as_slice() else {
            panic!("{:?}", s.databases);
        };
        assert_eq!(books.database, "%42ooks");
        assert_eq!(books.writable, Some(true));
        assert!(books.log_bytes.unwrap() <= books.bytes);
        let folders: Vec<_> = s.disks.iter().map(|d| d.folder.as_str()).collect();
        assert_eq!(folders, ["databases", "backups"]);
        for d in &s.disks {
            assert!(d.size_bytes > 0 && d.free_bytes <= d.size_bytes, "{d:?}");
        }
        assert_eq!(s.memory_bytes.is_some(), cfg!(target_os = "linux"));
        assert!(
            m.render()
                .contains("urdr_database_writable{database=\"%42ooks\"} 1\n")
        );
    }

    /// The value of the line that starts with `name`.
    fn value(page: &str, name: &str) -> Option<u64> {
        let line = page.lines().find(|l| l.starts_with(&format!("{name} ")))?;
        line.rsplit(' ').next()?.parse().ok()
    }

    #[test]
    fn reports_free_disk_space_and_memory() {
        let dir = tempfile::tempdir().unwrap();
        let both = Metrics::new(Some(dir.path().to_owned()))
            .with_backups(Some(dir.path().to_owned()))
            .render();
        for folder in ["databases", "backups"] {
            let of = |name| value(&both, &format!("{name}{{folder=\"{folder}\"}}")).unwrap();
            assert!(of("urdr_disk_size_bytes") > 0);
            assert!(of("urdr_disk_free_bytes") <= of("urdr_disk_size_bytes"));
        }
        let memory = value(&both, "process_resident_memory_bytes");
        if cfg!(target_os = "linux") {
            assert!(memory.unwrap() > 1 << 20, "{memory:?}");
        }
        // A folder that is gone is left out; the rest of the page stays.
        // Windows answers for the drive it was on.
        let gone = Metrics::new(Some(dir.path().join("gone"))).render();
        assert_eq!(gone.contains("urdr_disk"), cfg!(windows), "{gone}");
        assert!(gone.contains("urdr_uptime_seconds"));
    }

    #[test]
    fn escapes_label_values() {
        assert_eq!(escape("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }

    #[tokio::test]
    async fn serves_the_page_over_http() {
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let metrics = Arc::new(Metrics::default());
        let task = tokio::spawn(serve(listener, Arc::clone(&metrics)));
        let get = |path: &'static str| async move {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            out
        };
        let page = get("/metrics").await;
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("urdr_uptime_seconds "));
        assert!(get("/other").await.starts_with("HTTP/1.1 404"));
        task.abort();
    }
}
