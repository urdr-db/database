//! The configuration file, `urdr.toml` (decision 72).
//!
//! `urdr serve` reads `<data-dir>/urdr.toml` if it exists, or the file
//! named with `--config`. Every setting has a command-line flag of the
//! same meaning; a flag given on the command line wins over the file, and
//! a list given there (such as `--allow-folder`) replaces the file's list.
//! Relative paths in the file are relative to the file's folder.
//!
//! ```toml
//! listen = "0.0.0.0:7878"
//! cert = "tls/server.crt"
//! key = "tls/server.key"
//! timezone = "+01:00"
//!
//! [limits]
//! query_memory = "2GiB"
//! query_memory_total = "8GiB"  # all queries together; half the machine's memory by default
//! result_size = "256MiB"
//! query_time = "5m"
//! running_queries = 32
//! query_cores = 0            # threads one query may use; 0: the machine's cores, up to 4,
//!                            # or what an administrator set while the server ran
//! query_helper_threads = 8   # threads all queries may start beside their own
//! connections = 512
//! connections_per_address = 64
//! requests_per_connection = 64
//! upload_buffer = "512MiB"
//! upload_timeout = "60s"
//! document_size = "512MiB"      # largest document stored or HTTP body
//! transaction_idle_time = "5m"  # an unused open transaction is rolled back
//!
//! [storage]
//! cache = "1GiB"
//! document_cache = "256MiB"   # read documents kept between requests; 0 for none
//!
//! [indexes]
//! build_threads = 0    # 0: as many as the machine runs at once, up to 8
//!
//! [sandbox]
//! folders = ["/srv/urdr/import"]           # read only
//! write_folders = ["/srv/urdr/export"]     # read and write
//! folder_roots = ["/srv/editions"]         # administrators open more here
//! hosts = ["*.example.org"]
//! programs = []
//!
//! [schemas]
//! hosts = ["tei-c.org", "www.tei-c.org"]
//! max_file_size = "32MiB"
//!
//! [studio]
//! dir = "/usr/share/urdr/studio"
//!
//! [websocket]
//! origins = ["https://studio.example.org"]
//!
//! [log]
//! file = "/var/log/urdr/requests.jsonl"
//! format = "text"      # the server's own diagnostic log: "text" or "json"
//! level = "info"       # "error", "warn", "info", "debug" or "trace"
//! keep = 10000         # requests kept in memory for ReadServerLog
//!
//! [metrics]
//! listen = "127.0.0.1:9187"
//!
//! [backups]
//! folder = "/mnt/nas/urdr-backups"   # <data-dir>/backups by default
//! every = "24h"        # scheduled backups of every database; none by default
//! at = "03:00"         # the time of day of the first, in `timezone`
//! keep = 7             # scheduled backups kept of each database; 0 keeps all
//! databases = []       # the databases backed up; empty for all
//! ```
//!
//! Unknown keys are refused, so a misspelled setting is not silently
//! ignored.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::ServerError;

/// Name of the configuration file in the data directory.
pub const FILE_NAME: &str = "urdr.toml";

/// Default address to listen on.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:7878";
/// Default memory limit of a query. A document a query parses counts
/// at the size of its tree, about four to six times its file, so this
/// lets a query read files of a few hundred megabytes.
pub const DEFAULT_QUERY_MEMORY: u64 = 2 << 30;

/// What [`default_query_memory_total`] is where the memory of the machine
/// cannot be read.
pub const FALLBACK_QUERY_MEMORY_TOTAL: u64 = 8 << 30;

/// Default memory all queries together may hold (decision
/// `query-memory-budget`): half the memory the server may use, which is
/// the machine's, or less where a container or a control group limits
/// it. That leaves the other half for the page caches, connections and
/// the system. Where it cannot be read (on systems other than Linux),
/// [`FALLBACK_QUERY_MEMORY_TOTAL`].
#[must_use]
pub fn default_query_memory_total() -> u64 {
    usable_memory().map_or(FALLBACK_QUERY_MEMORY_TOTAL, |m| m / 2)
}

/// The memory the server may use: the machine's, or the limit of its
/// control group if that is lower. `None` where it cannot be read.
fn usable_memory() -> Option<u64> {
    let machine = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| mem_total(&m));
    let group = [
        // Control groups version 2, then version 1.
        "/sys/fs/cgroup/memory.max",
        "/sys/fs/cgroup/memory/memory.limit_in_bytes",
    ]
    .iter()
    .find_map(|path| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| group_limit(&t))
    });
    match (machine, group) {
        (Some(m), Some(g)) => Some(m.min(g)),
        (m, g) => m.or(g),
    }
}

/// `MemTotal` of `/proc/meminfo`, in bytes.
fn mem_total(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    kib.checked_mul(1024)
}

/// The limit a control group file gives: none for `max`, or for the
/// near-endless number version 1 writes when there is none.
fn group_limit(text: &str) -> Option<u64> {
    let bytes: u64 = text.trim().parse().ok()?;
    (bytes < 1 << 60).then_some(bytes)
}
/// Default result-size limit of a query.
pub const DEFAULT_RESULT_SIZE: u64 = 256 << 20;
/// Default size of the largest document stored, and of an HTTP body.
pub const DEFAULT_DOCUMENT_SIZE: u64 = 512 << 20;
/// Most threads `indexes.build_threads` may ask for.
pub const MAX_BUILD_THREADS: usize = 64;

/// Most threads `limits.query_cores` may ask for.
pub const MAX_QUERY_CORES: usize = urdr_engine::MAX_QUERY_CORES;
/// Most threads `limits.query_helper_threads` may ask for.
pub const MAX_QUERY_HELPER_THREADS: usize = 1024;

/// Default number of threads all queries together may start beside
/// their own (decision `query-cores`): one per processor core.
#[must_use]
pub fn default_query_helper_threads() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// Default longest time a query may evaluate (security report M2).
pub const DEFAULT_QUERY_TIME: Duration = Duration::from_secs(5 * 60);

/// Default cap on queries evaluating at once: four per processor core
/// (security report M2).
#[must_use]
pub fn default_running_queries() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get) * 4
}

/// The file as written.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    listen: Option<String>,
    cert: Option<PathBuf>,
    key: Option<PathBuf>,
    timezone: Option<String>,
    #[serde(default)]
    limits: FileLimits,
    #[serde(default)]
    storage: FileStorage,
    #[serde(default)]
    indexes: FileIndexes,
    #[serde(default)]
    sandbox: FileSandbox,
    #[serde(default)]
    schemas: FileSchemas,
    #[serde(default)]
    studio: FileStudio,
    #[serde(default)]
    websocket: FileWebSocket,
    #[serde(default)]
    log: FileLog,
    #[serde(default)]
    metrics: FileMetrics,
    #[serde(default)]
    backups: FileBackups,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileBackups {
    folder: Option<PathBuf>,
    every: Option<Time>,
    at: Option<String>,
    keep: Option<usize>,
    databases: Option<Vec<String>>,
}

/// Scheduled backups default to keeping this many of each database.
pub const DEFAULT_BACKUP_KEEP: usize = 7;

/// The shortest time between scheduled backups.
pub const MIN_BACKUP_EVERY: Duration = Duration::from_secs(60);

/// When and what the server backs up by itself (decision
/// `backup-schedule`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSchedule {
    /// Time between scheduled backups; at least [`MIN_BACKUP_EVERY`].
    pub every: Duration,
    /// The time of day of the first, as hours and minutes in the server's
    /// `timezone`; `None` for `every` after the server starts.
    pub at: Option<(u8, u8)>,
    /// Scheduled backups kept of each database; 0 keeps every one.
    pub keep: usize,
    /// The databases backed up; empty for every database.
    pub databases: Vec<String>,
}

/// A time of day such as `03:00` or `23:30`, as hours and minutes.
///
/// # Errors
/// The text is not `HH:MM` with hours below 24 and minutes below 60.
pub fn parse_time_of_day(text: &str) -> Result<(u8, u8), String> {
    let bad = || format!("{text:?} is not a time of day such as 03:00");
    let (h, m) = text.trim().split_once(':').ok_or_else(bad)?;
    let (h, m): (u8, u8) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h > 23 || m > 59 || text.trim().len() != 5 {
        return Err(bad());
    }
    Ok((h, m))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileLog {
    file: Option<PathBuf>,
    format: Option<String>,
    level: Option<String>,
    keep: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIndexes {
    build_threads: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMetrics {
    listen: Option<String>,
}

/// How the server writes its diagnostic log to standard error (decision
/// `diagnostic-log`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LogFormat {
    /// One line of text per event, for people.
    #[default]
    Text,
    /// One JSON object per line, for log collectors.
    Json,
}

impl std::str::FromStr for LogFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            _ => Err(format!("`{s}` is not a log format; use text or json")),
        }
    }
}

/// The least severe events the diagnostic log keeps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    /// Only errors.
    Error,
    /// Errors and warnings.
    Warn,
    /// Also what the server does: start, stop, databases opened.
    #[default]
    Info,
    /// Also details for finding a fault.
    Debug,
    /// Everything.
    Trace,
}

impl std::str::FromStr for LogLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "error" => Ok(Self::Error),
            "warn" => Ok(Self::Warn),
            "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            "trace" => Ok(Self::Trace),
            _ => Err(format!(
                "`{s}` is not a log level; use error, warn, info, debug or trace"
            )),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileStudio {
    dir: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileWebSocket {
    origins: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileStorage {
    cache: Option<Size>,
    document_cache: Option<Size>,
    disk_reserve: Option<Size>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileLimits {
    query_memory: Option<Size>,
    query_memory_total: Option<Size>,
    result_size: Option<Size>,
    query_time: Option<Time>,
    running_queries: Option<usize>,
    query_cores: Option<usize>,
    query_helper_threads: Option<usize>,
    connections: Option<usize>,
    connections_per_address: Option<usize>,
    requests_per_connection: Option<usize>,
    upload_buffer: Option<Size>,
    upload_timeout: Option<Time>,
    document_size: Option<Size>,
    transaction_idle_time: Option<Time>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSandbox {
    folders: Option<Vec<PathBuf>>,
    write_folders: Option<Vec<PathBuf>>,
    folder_roots: Option<Vec<PathBuf>>,
    hosts: Option<Vec<String>>,
    programs: Option<Vec<PathBuf>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSchemas {
    hosts: Option<Vec<String>>,
    max_file_size: Option<Size>,
}

/// A size written as a number of bytes or a string such as `"256MiB"`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Size {
    Bytes(u64),
    Text(String),
}

impl Size {
    fn bytes(&self) -> Result<u64, String> {
        match self {
            Size::Bytes(n) => Ok(*n),
            Size::Text(t) => parse_size(t),
        }
    }
}

/// A length of time written as a number of seconds or a string such as
/// `"90s"`, `"5m"` or `"1h"`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Time {
    Seconds(u64),
    Text(String),
}

impl Time {
    fn duration(&self) -> Result<Duration, String> {
        match self {
            Time::Seconds(n) => Ok(Duration::from_secs(*n)),
            Time::Text(t) => parse_duration(t),
        }
    }
}

/// Settings given on the command line; `None` or empty where not given.
#[derive(Debug, Default, Clone)]
pub struct Overrides {
    /// `--listen`.
    pub listen: Option<SocketAddr>,
    /// `--cert`.
    pub cert: Option<PathBuf>,
    /// `--key`.
    pub key: Option<PathBuf>,
    /// `--timezone`, in minutes east of UTC.
    pub timezone: Option<i16>,
    /// `--max-query-memory`.
    pub query_memory: Option<u64>,
    /// `--max-query-memory-total`.
    pub query_memory_total: Option<u64>,
    /// `--max-result-size`.
    pub result_size: Option<u64>,
    /// `--max-query-time`.
    pub query_time: Option<Duration>,
    /// `--max-running-queries`.
    pub running_queries: Option<usize>,
    /// `--max-query-cores`.
    pub query_cores: Option<usize>,
    /// `--max-query-helper-threads`.
    pub query_helper_threads: Option<usize>,
    /// `--max-connections`.
    pub connections: Option<usize>,
    /// `--max-connections-per-address`.
    pub connections_per_address: Option<usize>,
    /// `--max-requests-per-connection`.
    pub requests_per_connection: Option<usize>,
    /// `--max-upload-buffer`.
    pub upload_buffer: Option<u64>,
    /// `--upload-timeout`.
    pub upload_timeout: Option<Duration>,
    /// `--cache-size`.
    pub cache: Option<u64>,
    /// `--document-cache`.
    pub document_cache: Option<u64>,
    /// `--disk-reserve`.
    pub disk_reserve: Option<u64>,
    /// `--max-document-size`.
    pub document_size: Option<u64>,
    /// `--transaction-idle-time`.
    pub transaction_idle_time: Option<Duration>,
    /// `--index-build-threads`.
    pub build_threads: Option<usize>,
    /// `--log-keep`.
    pub log_keep: Option<usize>,
    /// `--allow-folder`.
    pub folders: Vec<PathBuf>,
    /// `--allow-folder-write`.
    pub write_folders: Vec<PathBuf>,
    /// `--allow-folder-root`.
    pub folder_roots: Vec<PathBuf>,
    /// `--allow-host`.
    pub hosts: Vec<String>,
    /// `--allow-program`.
    pub programs: Vec<PathBuf>,
    /// `--allow-schema-host`.
    pub schema_hosts: Vec<String>,
    /// `--max-schema-size`.
    pub schema_max_file: Option<u64>,
    /// `--studio`.
    pub studio: Option<PathBuf>,
    /// `--allow-origin`.
    pub origins: Vec<String>,
    /// `--log-file`.
    pub log_file: Option<PathBuf>,
    /// `--log-format`.
    pub log_format: Option<LogFormat>,
    /// `--log-level`.
    pub log_level: Option<LogLevel>,
    /// `--metrics-listen`.
    pub metrics_listen: Option<SocketAddr>,
    /// `--backups-folder`.
    pub backups_folder: Option<PathBuf>,
    /// `--backup-every`.
    pub backup_every: Option<Duration>,
    /// `--backup-at`.
    pub backup_at: Option<(u8, u8)>,
    /// `--backup-keep`.
    pub backup_keep: Option<usize>,
    /// `--backup-database`.
    pub backup_databases: Vec<String>,
}

/// The settings `urdr serve` runs with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Address to listen on.
    pub listen: SocketAddr,
    /// TLS certificate chain (PEM).
    pub cert: PathBuf,
    /// TLS private key (PEM).
    pub key: PathBuf,
    /// The implicit timezone of queries, in minutes east of UTC; 0 (UTC)
    /// by default (decision `implicit-timezone`).
    pub timezone: i16,
    /// Memory limit of a query in bytes; 0 for none.
    pub query_memory: u64,
    /// Memory all queries and transformations together may hold, in
    /// bytes; 0 for no such limit (decision `query-memory-budget`).
    pub query_memory_total: u64,
    /// Result-size limit of a query in bytes; 0 for none.
    pub result_size: u64,
    /// Longest a query or transformation may evaluate, which a request
    /// can only shorten; zero for no limit.
    pub query_time: Duration,
    /// Most queries and transformations evaluating at once; 0 for no cap.
    pub running_queries: usize,
    /// Most threads one query or transformation runs the turns of its
    /// loops on; 0 for as many as the machine has cores, up to 4
    /// (decision `query-cores`).
    pub query_cores: usize,
    /// Most threads all queries and transformations together start
    /// beside the one each runs on; 0 for none.
    pub query_helper_threads: usize,
    /// Most connections open at once; 0 for no cap.
    pub connections: usize,
    /// Most connections open at once from one address; 0 for no cap.
    pub connections_per_address: usize,
    /// Most requests in flight on one connection; 0 for no cap.
    pub requests_per_connection: usize,
    /// Most bytes one connection's unfinished uploads hold; 0 for no cap.
    pub upload_buffer: u64,
    /// Longest an unfinished upload waits for its next piece; zero for no
    /// limit.
    pub upload_timeout: Duration,
    /// Bytes of pages each database keeps in memory at most.
    pub cache: u64,
    /// Bytes the read documents kept between requests take at most, for
    /// all databases together; 0 to keep none (decision `document-cache`).
    pub document_cache: u64,
    /// Free disk space requests that add data leave, in bytes; 0 for none
    /// (decision `disk-reserve`).
    pub disk_reserve: u64,
    /// Largest document stored, over Ratatoskr or HTTP, and largest HTTP
    /// request body, in bytes; 0 for no limit.
    pub document_size: u64,
    /// How long an open transaction may go unused before it is rolled
    /// back; at least a second.
    pub transaction_idle_time: Duration,
    /// Threads an index build uses; 0 for as many as the machine runs at
    /// once, up to 8.
    pub build_threads: usize,
    /// Folders open to queries, for reading.
    pub folders: Vec<PathBuf>,
    /// Folders open to queries for writing too.
    pub write_folders: Vec<PathBuf>,
    /// Folders under which administrators may open more while the server
    /// runs.
    pub folder_roots: Vec<PathBuf>,
    /// Hosts open to queries.
    pub hosts: Vec<String>,
    /// Programs open to queries.
    pub programs: Vec<PathBuf>,
    /// Sites schemas may be downloaded from (decision `schema-sources`),
    /// separate from `hosts` and needing no grant.
    pub schema_hosts: Vec<String>,
    /// Largest schema document downloaded, in bytes.
    pub schema_max_file: u64,
    /// The folder of a built Urðr Studio, served under `/studio/`; `None`
    /// serves no Studio.
    pub studio: Option<PathBuf>,
    /// Origins besides the server's own whose pages may open a WebSocket,
    /// normalised by [`crate::web::parse_origin`].
    pub origins: Vec<String>,
    /// The file the server log is also appended to (decision
    /// `server-log`); `None` keeps it in memory only.
    pub log_file: Option<PathBuf>,
    /// How the diagnostic log is written.
    pub log_format: LogFormat,
    /// The least severe events the diagnostic log keeps.
    pub log_level: LogLevel,
    /// Requests the server log keeps in memory for `ReadServerLog`.
    pub log_keep: usize,
    /// Address of the metrics listener (decision `server-metrics`);
    /// `None`, the default, serves no metrics.
    pub metrics_listen: Option<SocketAddr>,
    /// The folder backups are kept in (decision `database-backup`).
    pub backups_folder: PathBuf,
    /// The backups the server makes by itself; `None`, the default, makes
    /// none.
    pub backup_schedule: Option<BackupSchedule>,
    /// The file the settings came from, if any.
    pub file: Option<PathBuf>,
}

/// Works out the settings for the data directory `data_dir`: the
/// command-line `overrides`, then the file (`config`, or
/// `<data-dir>/urdr.toml` if it exists), then the defaults.
///
/// # Errors
/// `config` names a file that cannot be read, or the file is not valid.
pub fn load(
    data_dir: &Path,
    config: Option<&Path>,
    overrides: Overrides,
) -> Result<Config, ServerError> {
    let default_file = data_dir.join(FILE_NAME);
    let path = match config {
        Some(p) => Some(p.to_owned()),
        None => default_file.exists().then_some(default_file),
    };
    let (file, base) = match &path {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| ServerError::Config(format!("{}: {e}", p.display())))?;
            let file: File = toml::from_str(&text)
                .map_err(|e| ServerError::Config(format!("{}: {e}", p.display())))?;
            let base = p.parent().map(Path::to_owned).unwrap_or_default();
            (file, base)
        }
        None => (File::default(), PathBuf::new()),
    };
    let bad = |what: &str, e: String| {
        let at = path
            .as_deref()
            .map_or(String::new(), |p| format!("{}: ", p.display()));
        ServerError::Config(format!("{at}{what}: {e}"))
    };
    let relative = |p: PathBuf| if p.is_absolute() { p } else { base.join(p) };

    let listen = match (overrides.listen, &file.listen) {
        (Some(a), _) => a,
        (None, Some(text)) => text
            .parse()
            .map_err(|e: std::net::AddrParseError| bad("listen", e.to_string()))?,
        (None, None) => DEFAULT_LISTEN
            .parse()
            .map_err(|e: std::net::AddrParseError| bad("listen", e.to_string()))?,
    };
    let cert = overrides
        .cert
        .or_else(|| file.cert.map(relative))
        .unwrap_or_else(|| crate::datadir::certificate_file(data_dir));
    let key = overrides
        .key
        .or_else(|| file.key.map(relative))
        .unwrap_or_else(|| crate::datadir::key_file(data_dir));
    let timezone = match (overrides.timezone, &file.timezone) {
        (Some(t), _) => t,
        (None, Some(text)) => urdr_engine::parse_timezone(text).map_err(|e| bad("timezone", e))?,
        (None, None) => 0,
    };
    let size = |flag: Option<u64>, written: Option<&Size>, default, what| match (flag, written) {
        (Some(n), _) => Ok(n),
        (None, Some(s)) => s.bytes().map_err(|e| bad(what, e)),
        (None, None) => Ok(default),
    };
    let query_memory = size(
        overrides.query_memory,
        file.limits.query_memory.as_ref(),
        DEFAULT_QUERY_MEMORY,
        "limits.query_memory",
    )?;
    let query_memory_total = size(
        overrides.query_memory_total,
        file.limits.query_memory_total.as_ref(),
        default_query_memory_total(),
        "limits.query_memory_total",
    )?;
    let result_size = size(
        overrides.result_size,
        file.limits.result_size.as_ref(),
        DEFAULT_RESULT_SIZE,
        "limits.result_size",
    )?;
    let time = |flag: Option<Duration>, written: Option<&Time>, default, what| match (flag, written)
    {
        (Some(d), _) => Ok(d),
        (None, Some(t)) => t.duration().map_err(|e| bad(what, e)),
        (None, None) => Ok(default),
    };
    let query_time = time(
        overrides.query_time,
        file.limits.query_time.as_ref(),
        DEFAULT_QUERY_TIME,
        "limits.query_time",
    )?;
    let upload_timeout = time(
        overrides.upload_timeout,
        file.limits.upload_timeout.as_ref(),
        crate::connection::DEFAULT_UPLOAD_TIMEOUT,
        "limits.upload_timeout",
    )?;
    let upload_buffer = size(
        overrides.upload_buffer,
        file.limits.upload_buffer.as_ref(),
        crate::connection::DEFAULT_MAX_UPLOAD_BUFFER as u64,
        "limits.upload_buffer",
    )?;
    let count = |flag: Option<usize>, written: Option<usize>, default: usize| {
        flag.or(written).unwrap_or(default)
    };
    let running_queries = count(
        overrides.running_queries,
        file.limits.running_queries,
        default_running_queries(),
    );
    let query_cores = count(overrides.query_cores, file.limits.query_cores, 0);
    if query_cores > MAX_QUERY_CORES {
        return Err(bad(
            "limits.query_cores",
            format!("{query_cores} is more than {MAX_QUERY_CORES}"),
        ));
    }
    let query_helper_threads = count(
        overrides.query_helper_threads,
        file.limits.query_helper_threads,
        default_query_helper_threads(),
    );
    if query_helper_threads > MAX_QUERY_HELPER_THREADS {
        return Err(bad(
            "limits.query_helper_threads",
            format!("{query_helper_threads} is more than {MAX_QUERY_HELPER_THREADS}"),
        ));
    }
    let connections = count(
        overrides.connections,
        file.limits.connections,
        crate::connection::DEFAULT_MAX_CONNECTIONS,
    );
    let connections_per_address = count(
        overrides.connections_per_address,
        file.limits.connections_per_address,
        crate::connection::DEFAULT_MAX_CONNECTIONS_PER_ADDRESS,
    );
    let requests_per_connection = count(
        overrides.requests_per_connection,
        file.limits.requests_per_connection,
        crate::connection::DEFAULT_MAX_REQUESTS,
    );
    let cache = size(
        overrides.cache,
        file.storage.cache.as_ref(),
        urdr_engine::DEFAULT_CACHE_BYTES,
        "storage.cache",
    )?;
    let document_cache = size(
        overrides.document_cache,
        file.storage.document_cache.as_ref(),
        urdr_engine::DEFAULT_DOCUMENT_CACHE_BYTES,
        "storage.document_cache",
    )?;
    let disk_reserve = size(
        overrides.disk_reserve,
        file.storage.disk_reserve.as_ref(),
        urdr_engine::DEFAULT_DISK_RESERVE_BYTES,
        "storage.disk_reserve",
    )?;
    let document_size = size(
        overrides.document_size,
        file.limits.document_size.as_ref(),
        DEFAULT_DOCUMENT_SIZE,
        "limits.document_size",
    )?;
    if document_size != 0 && usize::try_from(document_size).is_err() {
        return Err(bad(
            "limits.document_size",
            "is larger than this machine can address".into(),
        ));
    }
    let transaction_idle_time = match (
        overrides.transaction_idle_time,
        &file.limits.transaction_idle_time,
    ) {
        (Some(t), _) => t,
        (None, Some(t)) => t
            .duration()
            .map_err(|e| bad("limits.transaction_idle_time", e))?,
        (None, None) => urdr_engine::DEFAULT_IDLE_TIMEOUT,
    };
    if transaction_idle_time < Duration::from_secs(1) {
        return Err(bad(
            "limits.transaction_idle_time",
            "must be at least 1s; 0 is refused because an open transaction left by a client \
             that went away would hold up backups and compaction for good"
                .into(),
        ));
    }
    let build_threads = overrides
        .build_threads
        .or(file.indexes.build_threads)
        .unwrap_or(0);
    if build_threads > MAX_BUILD_THREADS {
        return Err(bad(
            "indexes.build_threads",
            format!("{build_threads} is more than {MAX_BUILD_THREADS}"),
        ));
    }
    let log_keep = overrides
        .log_keep
        .or(file.log.keep)
        .unwrap_or(crate::log::KEEP);
    let list = |flag: Vec<PathBuf>, written: Option<Vec<PathBuf>>| {
        if flag.is_empty() {
            written
                .unwrap_or_default()
                .into_iter()
                .map(relative)
                .collect()
        } else {
            flag
        }
    };
    let folders = list(overrides.folders, file.sandbox.folders);
    let write_folders = list(overrides.write_folders, file.sandbox.write_folders);
    let folder_roots = list(overrides.folder_roots, file.sandbox.folder_roots);
    let programs = list(overrides.programs, file.sandbox.programs);
    let hosts = if overrides.hosts.is_empty() {
        file.sandbox.hosts.unwrap_or_default()
    } else {
        overrides.hosts
    };
    let schema_hosts = if overrides.schema_hosts.is_empty() {
        file.schemas.hosts.unwrap_or_default()
    } else {
        overrides.schema_hosts
    };
    let schema_max_file = size(
        overrides.schema_max_file,
        file.schemas.max_file_size.as_ref(),
        urdr_engine::SchemaSitesConfig::default().max_file_bytes,
        "schemas.max_file_size",
    )?;
    let studio = overrides.studio.or_else(|| file.studio.dir.map(relative));
    let log_file = overrides.log_file.or_else(|| file.log.file.map(relative));
    let log_format = match (overrides.log_format, &file.log.format) {
        (Some(f), _) => f,
        (None, Some(text)) => text.parse().map_err(|e| bad("log.format", e))?,
        (None, None) => LogFormat::default(),
    };
    let log_level = match (overrides.log_level, &file.log.level) {
        (Some(l), _) => l,
        (None, Some(text)) => text.parse().map_err(|e| bad("log.level", e))?,
        (None, None) => LogLevel::default(),
    };
    let metrics_listen = match (overrides.metrics_listen, &file.metrics.listen) {
        (Some(a), _) => Some(a),
        (None, Some(text)) => Some(
            text.parse()
                .map_err(|e: std::net::AddrParseError| bad("metrics.listen", e.to_string()))?,
        ),
        (None, None) => None,
    };
    let backups_folder = overrides
        .backups_folder
        .or_else(|| file.backups.folder.map(relative))
        .unwrap_or_else(|| crate::datadir::backups_dir(data_dir));
    let backup_every = match (overrides.backup_every, &file.backups.every) {
        (Some(d), _) => Some(d),
        (None, Some(t)) => Some(t.duration().map_err(|e| bad("backups.every", e))?),
        (None, None) => None,
    };
    let backup_at = match (overrides.backup_at, &file.backups.at) {
        (Some(at), _) => Some(at),
        (None, Some(text)) => Some(parse_time_of_day(text).map_err(|e| bad("backups.at", e))?),
        (None, None) => None,
    };
    let backup_keep = overrides
        .backup_keep
        .or(file.backups.keep)
        .unwrap_or(DEFAULT_BACKUP_KEEP);
    let backup_databases = if overrides.backup_databases.is_empty() {
        file.backups.databases.unwrap_or_default()
    } else {
        overrides.backup_databases
    };
    let backup_schedule = match backup_every {
        Some(every) if every < MIN_BACKUP_EVERY => {
            return Err(bad(
                "backups.every",
                "must be at least 1m: each backup copies the whole database".into(),
            ));
        }
        Some(every) => Some(BackupSchedule {
            every,
            at: backup_at,
            keep: backup_keep,
            databases: backup_databases,
        }),
        None if backup_at.is_some() || !backup_databases.is_empty() => {
            return Err(bad(
                "backups.every",
                "is needed with backups.at and backups.databases: it says how often to back up"
                    .into(),
            ));
        }
        None => None,
    };
    let origins = if overrides.origins.is_empty() {
        file.websocket.origins.unwrap_or_default()
    } else {
        overrides.origins
    };
    let origins = origins
        .iter()
        .map(|o| crate::web::parse_origin(o))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| bad("websocket.origins", e))?;
    Ok(Config {
        listen,
        cert,
        key,
        timezone,
        query_memory,
        query_memory_total,
        result_size,
        query_time,
        running_queries,
        query_cores,
        query_helper_threads,
        connections,
        connections_per_address,
        requests_per_connection,
        upload_buffer,
        upload_timeout,
        cache,
        document_cache,
        disk_reserve,
        document_size,
        transaction_idle_time,
        build_threads,
        folders,
        write_folders,
        folder_roots,
        hosts,
        programs,
        schema_hosts,
        schema_max_file,
        studio,
        origins,
        log_file,
        log_format,
        log_level,
        log_keep,
        metrics_listen,
        backups_folder,
        backup_schedule,
        file: path,
    })
}

/// A size such as `1048576`, `512KiB`, `256MiB` or `1GiB`.
///
/// # Errors
/// The text is not a whole number with one of those units, or too large.
pub fn parse_size(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let shift = match unit.trim() {
        "" | "B" => 0,
        "KiB" => 10,
        "MiB" => 20,
        "GiB" => 30,
        other => return Err(format!("unknown unit {other:?}; use KiB, MiB or GiB")),
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("{text:?} is not a size"))?;
    number
        .checked_mul(1 << shift)
        .ok_or_else(|| format!("{text:?} is too large"))
}

/// A length of time such as `300` (seconds), `500ms`, `90s`, `5m` (or
/// `5min`) or `1h`.
///
/// # Errors
/// The text is not a whole number with one of those units, or too large.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let millis: u64 = match unit.trim() {
        "ms" => 1,
        "" | "s" => 1000,
        "m" | "min" => 60_000,
        "h" => 3_600_000,
        other => return Err(format!("unknown unit {other:?}; use ms, s, m or h")),
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("{text:?} is not a length of time"))?;
    number
        .checked_mul(millis)
        .map(Duration::from_millis)
        .ok_or_else(|| format!("{text:?} is too long"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_memory_the_server_may_use() {
        let meminfo = "MemTotal:       16303908 kB\nMemFree:         7000000 kB\n";
        assert_eq!(mem_total(meminfo), Some(16_303_908 * 1024));
        assert_eq!(mem_total("nothing here"), None);
        // Version 2 writes `max` for no limit; version 1 a near-endless
        // number.
        assert_eq!(group_limit("max\n"), None);
        assert_eq!(group_limit("9223372036854771712\n"), None);
        assert_eq!(group_limit("4294967296\n"), Some(4 << 30));
        // Half of what can be read, or the fallback.
        let total = default_query_memory_total();
        match usable_memory() {
            Some(m) => assert_eq!(total, m / 2),
            None => assert_eq!(total, FALLBACK_QUERY_MEMORY_TOTAL),
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("0"), Ok(0));
        assert_eq!(parse_size("1500"), Ok(1500));
        assert_eq!(parse_size("512KiB"), Ok(512 << 10));
        assert_eq!(parse_size("256 MiB"), Ok(256 << 20));
        assert_eq!(parse_size("1GiB"), Ok(1 << 30));
        for bad in ["", "MiB", "1GB", "1.5GiB", "-1", "99999999999GiB"] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn defaults_without_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let c = load(dir.path(), None, Overrides::default()).unwrap();
        assert_eq!(c.listen, DEFAULT_LISTEN.parse().unwrap());
        assert_eq!(c.cert, crate::datadir::certificate_file(dir.path()));
        assert_eq!(c.query_memory, DEFAULT_QUERY_MEMORY);
        assert_eq!(c.query_memory, 2 << 30);
        assert_eq!(c.query_memory_total, default_query_memory_total());
        assert!(c.query_memory_total >= 1 << 20);
        assert_eq!(c.result_size, DEFAULT_RESULT_SIZE);
        assert_eq!(c.query_time, Duration::from_secs(300));
        assert_eq!(c.running_queries, default_running_queries());
        assert!(c.running_queries >= 4);
        assert_eq!(c.query_cores, 0);
        assert_eq!(c.query_helper_threads, default_query_helper_threads());
        assert!(c.query_helper_threads >= 1);
        assert_eq!(
            (
                c.connections,
                c.connections_per_address,
                c.requests_per_connection
            ),
            (512, 64, 64)
        );
        assert_eq!(c.upload_buffer, 512 << 20);
        assert_eq!(c.upload_timeout, Duration::from_secs(60));
        assert_eq!(c.cache, urdr_engine::DEFAULT_CACHE_BYTES);
        assert_eq!(c.document_cache, urdr_engine::DEFAULT_DOCUMENT_CACHE_BYTES);
        assert_eq!(c.disk_reserve, 256 << 20);
        assert_eq!(c.timezone, 0);
        assert!(c.folders.is_empty() && c.hosts.is_empty() && c.file.is_none());
        assert!(c.studio.is_none() && c.origins.is_empty());
        assert!(c.log_file.is_none());
        assert_eq!(
            (c.log_format, c.log_level),
            (LogFormat::Text, LogLevel::Info)
        );
        assert!(c.metrics_listen.is_none());
        assert_eq!(c.document_size, DEFAULT_DOCUMENT_SIZE);
        assert_eq!(c.transaction_idle_time, urdr_engine::DEFAULT_IDLE_TIMEOUT);
        assert_eq!(c.build_threads, 0);
        assert_eq!(c.log_keep, crate::log::KEEP);
        assert_eq!(c.backups_folder, crate::datadir::backups_dir(dir.path()));
        assert!(c.backup_schedule.is_none());
    }

    #[test]
    fn backup_schedules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE_NAME),
            "[backups]\nfolder = \"nas/urdr\"\nevery = \"24h\"\nat = \"03:00\"\nkeep = 14\ndatabases = [\"dict\"]\n",
        )
        .unwrap();
        let c = load(dir.path(), None, Overrides::default()).unwrap();
        assert_eq!(c.backups_folder, dir.path().join("nas/urdr"));
        assert_eq!(
            c.backup_schedule,
            Some(BackupSchedule {
                every: Duration::from_secs(86_400),
                at: Some((3, 0)),
                keep: 14,
                databases: vec!["dict".into()],
            })
        );
        let c = load(
            dir.path(),
            None,
            Overrides {
                backups_folder: Some("/srv/backups".into()),
                backup_every: Some(Duration::from_secs(3600)),
                backup_at: Some((23, 30)),
                backup_keep: Some(0),
                backup_databases: vec!["a".into(), "b".into()],
                ..Overrides::default()
            },
        )
        .unwrap();
        assert_eq!(c.backups_folder, PathBuf::from("/srv/backups"));
        let s = c.backup_schedule.unwrap();
        assert_eq!(
            (s.every, s.at, s.keep, s.databases),
            (
                Duration::from_secs(3600),
                Some((23, 30)),
                0,
                vec!["a".to_owned(), "b".to_owned()]
            )
        );
        // Every database, keeping the default number.
        std::fs::write(dir.path().join(FILE_NAME), "[backups]\nevery = \"6h\"\n").unwrap();
        let s = load(dir.path(), None, Overrides::default())
            .unwrap()
            .backup_schedule
            .unwrap();
        assert_eq!(
            (s.at, s.keep, s.databases.len()),
            (None, DEFAULT_BACKUP_KEEP, 0)
        );
        assert_eq!(parse_time_of_day("07:05"), Ok((7, 5)));
        for bad in ["7:05", "24:00", "12:60", "noon", "12:00:00", ""] {
            assert!(parse_time_of_day(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("0"), Ok(Duration::ZERO));
        assert_eq!(parse_duration("300"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_duration("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("2 h"), Ok(Duration::from_secs(7200)));
        assert_eq!(parse_duration("5min"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("500ms"), Ok(Duration::from_millis(500)));
        for bad in [
            "",
            "m",
            "5 minutes",
            "1.5h",
            "-1",
            "1d",
            "99999999999999999h",
        ] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_file_then_flags_win() {
        let dir = tempfile::tempdir().unwrap();
        // An absolute path on every platform; `/etc/…` has no drive on
        // Windows, so it would be relative to the data directory's drive.
        let key = dir.path().join("elsewhere").join("a.key");
        std::fs::write(
            dir.path().join(FILE_NAME),
            format!(
                r#"
listen = "0.0.0.0:9000"
cert = "certs/a.pem"
key = '{}'
timezone = "+01:00"

[limits]
query_memory = "64MiB"
query_memory_total = "3GiB"
result_size = 0
query_time = "1h"
running_queries = 3
query_cores = 2
query_helper_threads = 6
connections = 100
connections_per_address = 0
requests_per_connection = 8
upload_buffer = "64MiB"
upload_timeout = 30
document_size = "64MiB"
transaction_idle_time = "30m"

[storage]
cache = "256MiB"
document_cache = "64MiB"
disk_reserve = "1GiB"

[indexes]
build_threads = 2

[sandbox]
folders = ["import"]
write_folders = ["export"]
folder_roots = ["editions"]
hosts = ["*.example.org"]

[studio]
dir = "studio"

[websocket]
origins = ["https://Studio.Example.org"]

[log]
file = "logs/requests.jsonl"
format = "json"
level = "warn"
keep = 500

[metrics]
listen = "127.0.0.1:9187"
"#,
                key.display()
            ),
        )
        .unwrap();
        let c = load(dir.path(), None, Overrides::default()).unwrap();
        assert_eq!(c.listen, "0.0.0.0:9000".parse().unwrap());
        assert_eq!(c.cert, dir.path().join("certs/a.pem"));
        assert_eq!(c.key, key);
        assert_eq!(c.timezone, 60);
        assert_eq!((c.query_memory, c.result_size), (64 << 20, 0));
        assert_eq!(c.query_memory_total, 3 << 30);
        assert_eq!(c.query_time, Duration::from_secs(3600));
        assert_eq!(c.running_queries, 3);
        assert_eq!((c.query_cores, c.query_helper_threads), (2, 6));
        assert_eq!(
            (
                c.connections,
                c.connections_per_address,
                c.requests_per_connection
            ),
            (100, 0, 8)
        );
        assert_eq!(c.upload_buffer, 64 << 20);
        assert_eq!(c.upload_timeout, Duration::from_secs(30));
        assert_eq!(c.cache, 256 << 20);
        assert_eq!(c.document_cache, 64 << 20);
        assert_eq!(c.disk_reserve, 1 << 30);
        assert_eq!(c.folders, [dir.path().join("import")]);
        assert_eq!(c.write_folders, [dir.path().join("export")]);
        assert_eq!(c.folder_roots, [dir.path().join("editions")]);
        assert_eq!(c.hosts, ["*.example.org"]);
        assert_eq!(c.studio, Some(dir.path().join("studio")));
        assert_eq!(c.origins, ["https://studio.example.org"]);
        assert_eq!(c.log_file, Some(dir.path().join("logs/requests.jsonl")));
        assert_eq!(c.file, Some(dir.path().join(FILE_NAME)));
        assert_eq!(
            (c.log_format, c.log_level),
            (LogFormat::Json, LogLevel::Warn)
        );
        assert_eq!(c.metrics_listen, Some("127.0.0.1:9187".parse().unwrap()));
        assert_eq!(c.document_size, 64 << 20);
        assert_eq!(c.transaction_idle_time, Duration::from_secs(1800));
        assert_eq!((c.build_threads, c.log_keep), (2, 500));

        let c = load(
            dir.path(),
            None,
            Overrides {
                listen: Some("127.0.0.1:1".parse().unwrap()),
                query_memory: Some(5),
                query_memory_total: Some(0),
                query_time: Some(Duration::ZERO),
                connections: Some(7),
                cache: Some(1 << 20),
                document_cache: Some(0),
                disk_reserve: Some(0),
                timezone: Some(-300),
                hosts: vec!["api.test".into()],
                origins: vec!["http://localhost:5173".into()],
                log_file: Some("/tmp/requests.jsonl".into()),
                log_level: Some(LogLevel::Debug),
                metrics_listen: Some("127.0.0.1:1234".parse().unwrap()),
                document_size: Some(1 << 20),
                transaction_idle_time: Some(Duration::from_secs(60)),
                build_threads: Some(1),
                log_keep: Some(0),
                query_cores: Some(1),
                query_helper_threads: Some(0),
                ..Overrides::default()
            },
        )
        .unwrap();
        assert_eq!(c.listen, "127.0.0.1:1".parse().unwrap());
        assert_eq!(c.query_memory, 5);
        assert_eq!(c.query_memory_total, 0);
        assert_eq!(c.query_time, Duration::ZERO);
        assert_eq!(c.connections, 7);
        assert_eq!(c.requests_per_connection, 8, "the file's");
        assert_eq!(c.cache, 1 << 20);
        assert_eq!(c.document_cache, 0, "kept documents turned off");
        assert_eq!(c.disk_reserve, 0, "no reserve");
        assert_eq!(c.timezone, -300);
        assert_eq!(c.hosts, ["api.test"]);
        assert_eq!(c.origins, ["http://localhost:5173"]);
        assert_eq!(c.log_file, Some("/tmp/requests.jsonl".into()));
        assert_eq!(c.log_level, LogLevel::Debug);
        assert_eq!(c.metrics_listen, Some("127.0.0.1:1234".parse().unwrap()));
        assert_eq!(c.log_format, LogFormat::Json);
        assert_eq!(c.document_size, 1 << 20);
        assert_eq!(c.transaction_idle_time, Duration::from_secs(60));
        assert_eq!((c.build_threads, c.log_keep), (1, 0));
        assert_eq!((c.query_cores, c.query_helper_threads), (1, 0));
        // Not overridden: still the file's.
        assert_eq!(c.folders, [dir.path().join("import")]);
        assert_eq!(c.studio, Some(dir.path().join("studio")));
    }

    #[test]
    fn mistakes_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.toml");
        for (text, what) in [
            ("lisen = \"1.2.3.4:5\"", "unknown field"),
            ("listen = \"nowhere\"", "listen"),
            ("[limits]\nquery_memory = \"1GB\"", "limits.query_memory"),
            ("[storage]\ncache = \"lots\"", "storage.cache"),
            (
                "[storage]\ndocument_cache = \"some\"",
                "storage.document_cache",
            ),
            ("[storage]\ndisk_reserve = \"5%\"", "storage.disk_reserve"),
            ("[limits]\nquery_time = \"5 days\"", "limits.query_time"),
            (
                "[limits]\nupload_timeout = \"soon\"",
                "limits.upload_timeout",
            ),
            ("[limits]\nconnections = -1", "c.toml"),
            ("listen = ", "c.toml"),
            ("timezone = \"Europe/Prague\"", "timezone"),
            (
                "[websocket]\norigins = [\"https://example.org/studio\"]",
                "websocket.origins",
            ),
            ("[studio]\nfolder = \"x\"", "unknown field"),
            ("[log]\nformat = \"xml\"", "log.format"),
            ("[log]\nlevel = \"loud\"", "log.level"),
            ("[metrics]\nlisten = \"here\"", "metrics.listen"),
            ("[limits]\ndocument_size = \"big\"", "limits.document_size"),
            (
                "[limits]\ntransaction_idle_time = 0",
                "limits.transaction_idle_time",
            ),
            (
                "[limits]\ntransaction_idle_time = \"500ms\"",
                "limits.transaction_idle_time",
            ),
            (
                "[limits]\ntransaction_idle_time = \"5 minutes\"",
                "limits.transaction_idle_time",
            ),
            ("[indexes]\nbuild_threads = 1000", "indexes.build_threads"),
            ("[limits]\nquery_cores = 65", "limits.query_cores"),
            (
                "[limits]\nquery_helper_threads = 5000",
                "limits.query_helper_threads",
            ),
            ("[indexes]\nthreads = 2", "unknown field"),
            ("[log]\nkeep = -1", "c.toml"),
            ("[backups]\nevery = \"30s\"", "backups.every"),
            ("[backups]\nevery = \"soon\"", "backups.every"),
            ("[backups]\nat = \"03:00\"", "backups.every"),
            ("[backups]\ndatabases = [\"dict\"]", "backups.every"),
            ("[backups]\nevery = \"24h\"\nat = \"3am\"", "backups.at"),
            ("[backups]\nschedule = \"daily\"", "unknown field"),
        ] {
            std::fs::write(&path, text).unwrap();
            let e = load(dir.path(), Some(&path), Overrides::default())
                .unwrap_err()
                .to_string();
            assert!(e.contains(what), "{text}: {e}");
        }
        let e = load(
            dir.path(),
            Some(&dir.path().join("missing.toml")),
            Overrides::default(),
        );
        assert!(e.is_err());
    }
}
