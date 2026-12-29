//! The `urdr` server binary.
#![forbid(unsafe_code)]

/// The memory allocator (decision `memory-allocator`). Reading and
/// storing documents makes and frees millions of small allocations, which
/// mimalloc serves much faster than the system allocators: the 100 MB
/// dictionary benchmark loads in about 18 s instead of 25 s.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use urdr_engine::{
    BackupState, Engine, OpenOptions, QueryLimits, Sandbox, SandboxConfig, SchemaSites,
    SchemaSitesConfig,
};
use urdr_http_api::Api;
use urdr_security::users::ADMIN_PASSWORD_ENV;
use urdr_server::config::{self, LogFormat, LogLevel, Overrides, parse_size};
use urdr_server::datadir::{self, InitOptions};
use urdr_server::log::ServerLog;
use urdr_server::metrics::{self, Metrics};
use urdr_server::web::{Studio, Web};
use urdr_server::{Limits, Server, Shared, tls};

#[derive(Parser)]
#[command(name = "urdr", version, about = "The Urdr XML database server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
// Parsed once at start; `serve`'s many flags make it the large variant.
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Initialize a data directory and create the `admin` user.
    ///
    /// The password comes from the URDR_ADMIN_PASSWORD environment variable;
    /// without it a random password is written to
    /// <data-dir>/security/initial-admin-password.
    Init {
        /// The data directory.
        #[arg(long, default_value = "urdr-data")]
        data_dir: PathBuf,
        /// Generate a self-signed TLS certificate in <data-dir>/tls.
        #[arg(long)]
        self_signed: bool,
        /// Host name for the self-signed certificate (repeatable).
        #[arg(long = "hostname", default_values_t = vec!["localhost".to_owned()])]
        hostnames: Vec<String>,
        /// Do nothing, and succeed, if the data directory is already
        /// initialized; for scripts and containers that run init on every
        /// start.
        #[arg(long)]
        exists_ok: bool,
    },
    /// Run the server.
    Serve {
        /// The data directory.
        #[arg(long, default_value = "urdr-data")]
        data_dir: PathBuf,
        /// The configuration file; defaults to <data-dir>/urdr.toml if it
        /// exists. Flags given here win over the file.
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
        /// Address to listen on [default: 127.0.0.1:7878].
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// TLS certificate chain (PEM); defaults to <data-dir>/tls/server.crt.
        #[arg(long)]
        cert: Option<PathBuf>,
        /// TLS private key (PEM); defaults to <data-dir>/tls/server.key.
        #[arg(long)]
        key: Option<PathBuf>,
        /// A folder whose files queries may read, for users with the
        /// `files` grant (repeatable). Off by default; the data directory
        /// and TLS files are never reachable.
        #[arg(long = "allow-folder", value_name = "DIR")]
        allow_folders: Vec<PathBuf>,
        /// A folder queries may also write in: create, change, move and
        /// delete files, for users with the `files` grant (repeatable).
        /// Off by default.
        #[arg(long = "allow-folder-write", value_name = "DIR")]
        allow_write_folders: Vec<PathBuf>,
        /// A folder under which administrators may open more folders to
        /// queries while the server runs, read-only or for writing, from
        /// the shell, a client or Studio (repeatable). Opens nothing by
        /// itself. Off by default.
        #[arg(long = "allow-folder-root", value_name = "DIR")]
        allow_folder_roots: Vec<PathBuf>,
        /// A host queries may fetch from, for users with the `network`
        /// grant: `example.org`, `*.example.org`, optionally with `:PORT`,
        /// over https; `http://name[:PORT]` also allows plain http to that
        /// host (repeatable). Off by default.
        #[arg(long = "allow-host", value_name = "PATTERN")]
        allow_hosts: Vec<String>,
        /// A program queries may run, for users with the `processes` grant
        /// (repeatable). Off by default.
        #[arg(long = "allow-program", value_name = "PATH")]
        allow_programs: Vec<PathBuf>,
        /// A site schemas may be downloaded from over HTTPS, for every
        /// user who validates: `tei-c.org`, `*.example.org`, optionally
        /// with `:PORT` (repeatable). Needs no grant; each schema is
        /// downloaded once and kept. Off by default.
        #[arg(long = "allow-schema-host", value_name = "PATTERN")]
        allow_schema_hosts: Vec<String>,
        /// Largest schema document downloaded: bytes, or with KiB, MiB or
        /// GiB [default: 32MiB].
        #[arg(long = "max-schema-size", value_name = "SIZE", value_parser = parse_size)]
        max_schema_size: Option<u64>,
        /// Most memory one query may hold while it evaluates: the items
        /// it holds, counted roughly, and each XML document it parses, at
        /// the size of its tree (about 4 to 6 times its text). Bytes, or
        /// with KiB, MiB or GiB; 0 for no limit. Over it the query fails
        /// with urdr:LIMT0001 [default: 2GiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        max_query_memory: Option<u64>,
        /// Most memory all queries and transformations together may
        /// hold, counted as --max-query-memory counts it: bytes, or with
        /// KiB, MiB or GiB; 0 for no limit. A query that needs more while
        /// the others hold it all fails with urdr:LIMT0005 and may be sent
        /// again later [default: half the machine's or container's
        /// memory; 8GiB where it cannot be read].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        max_query_memory_total: Option<u64>,
        /// Most bytes of results one query may return: bytes, or with KiB,
        /// MiB or GiB; 0 for no limit. Over it the query fails with
        /// urdr:LIMT0002 [default: 256MiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        max_result_size: Option<u64>,
        /// Longest one query or transformation may run, including any wait
        /// for its turn: 500ms, 90s, 5m, 1h, or seconds; 0 for no limit. A
        /// client may ask for less, never more. Over it the query fails
        /// with urdr:TIME0001 [default: 5m].
        #[arg(long, value_name = "TIME", value_parser = urdr_server::config::parse_duration)]
        max_query_time: Option<std::time::Duration>,
        /// Most queries and transformations running at once, for all
        /// users together; more wait for their turn. 0 for no limit
        /// [default: four per processor core].
        #[arg(long, value_name = "N")]
        max_running_queries: Option<usize>,
        /// Most threads one query or transformation runs the turns of
        /// its loops on; 1 for one thread. The result is the same for
        /// every number. Each thread may hold --max-query-memory. A
        /// number given here holds; without one, or with 0, an
        /// administrator may set it while the server runs
        /// [default: 0, the machine's cores, up to 4].
        #[arg(long, value_name = "N")]
        max_query_cores: Option<usize>,
        /// Most threads all queries and transformations together start
        /// beside the one each runs on; 0 for none. A query that finds
        /// none free runs on the threads it has [default: one per
        /// processor core].
        #[arg(long, value_name = "N")]
        max_query_helper_threads: Option<usize>,
        /// Most connections open at once; more are closed straight away.
        /// 0 for no limit [default: 512].
        #[arg(long, value_name = "N")]
        max_connections: Option<usize>,
        /// Most connections open at once from one address (an IPv6 address
        /// counts by its /64). 0 for no limit [default: 64].
        #[arg(long, value_name = "N")]
        max_connections_per_address: Option<usize>,
        /// Most requests one connection may have in flight; more fail with
        /// urdr:LIMT0003. 0 for no limit [default: 64].
        #[arg(long, value_name = "N")]
        max_requests_per_connection: Option<usize>,
        /// Most bytes one connection's unfinished uploads, sent in pieces,
        /// may hold: bytes, or with KiB, MiB or GiB; 0 for no limit. Over
        /// it the upload fails with urdr:LIMT0004 [default: 512MiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        max_upload_buffer: Option<u64>,
        /// Longest an upload sent in pieces may wait for its next piece
        /// before it is dropped with urdr:TIME0002; 0 for no limit
        /// [default: 60s].
        #[arg(long, value_name = "TIME", value_parser = urdr_server::config::parse_duration)]
        upload_timeout: Option<std::time::Duration>,
        /// Most memory each database keeps its pages in: bytes, or with
        /// KiB, MiB or GiB. Taken only as pages are read; a bigger cache
        /// makes big loads and lookups faster [default: 1GiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        cache_size: Option<u64>,
        /// Most memory the documents read by the last requests are kept
        /// in, for all databases together, so that a query or
        /// transformation of the same documents does not read them
        /// again: bytes, or with KiB, MiB or GiB; 0 to keep none
        /// [default: 256MiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        document_cache: Option<u64>,
        /// Free disk space to leave: with less, requests that add data
        /// are refused, and reading, deleting and compacting go on.
        /// Bytes, or with KiB, MiB or GiB; 0 to use the disk to the end
        /// [default: 256MiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        disk_reserve: Option<u64>,
        /// Largest document that may be stored, over Ratatoskr or HTTP,
        /// and largest HTTP request body: bytes, or with KiB, MiB or GiB;
        /// 0 for no limit. The whole document is held in memory while it
        /// is stored [default: 512MiB].
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        max_document_size: Option<u64>,
        /// How long an open transaction may go unused before the server
        /// rolls it back, so a client that went away cannot hold up
        /// backups and compaction: seconds, or with ms, s, m or h; at
        /// least 1s
        /// [default: 5m].
        #[arg(long, value_name = "TIME", value_parser = config::parse_duration)]
        transaction_idle_time: Option<std::time::Duration>,
        /// Threads a full-text index build or a value index rebuild uses,
        /// up to 64; 0 for as many as the machine runs at once, up to 8.
        /// Fewer leave more CPU to queries while an index is built
        /// [default: 0].
        #[arg(long, value_name = "N")]
        index_build_threads: Option<usize>,
        /// The timezone queries assume for dates and times written without
        /// one, and report from current-dateTime(): an offset such as
        /// +01:00, -05:00 or Z [default: Z, that is UTC].
        #[arg(long, value_name = "OFFSET", value_parser = urdr_engine::parse_timezone, allow_hyphen_values = true)]
        timezone: Option<i16>,
        /// Serve Urðr Studio under /studio/ from this folder of a built
        /// Studio (the folder of a urdr-studio-VERSION.zip release). Off by
        /// default. The files are read once, at start.
        #[arg(long, value_name = "DIR")]
        studio: Option<PathBuf>,
        /// An origin besides the server's own whose web pages may connect
        /// over WebSocket, such as https://studio.example.org (repeatable).
        /// By default only pages the server itself serves may.
        #[arg(long = "allow-origin", value_name = "ORIGIN")]
        allow_origins: Vec<String>,
        /// Also append every login and request the server logs to this
        /// file, one JSON object per line. The server keeps its newest
        /// entries in memory either way (see --log-keep); administrators
        /// read them with ReadServerLog, as Studio's Logs page does.
        #[arg(long, value_name = "FILE")]
        log_file: Option<PathBuf>,
        /// How many of the newest logins and requests the server keeps in
        /// memory for ReadServerLog; 0 keeps none, though --log-file still
        /// gets every one [default: 10000].
        #[arg(long, value_name = "N")]
        log_keep: Option<usize>,
        /// How the server writes its own diagnostic log (start, stop,
        /// failures) to standard error: text, or json for log collectors
        /// [default: text].
        #[arg(long, value_name = "FORMAT")]
        log_format: Option<LogFormat>,
        /// The least severe diagnostic events written: error, warn, info,
        /// debug or trace [default: info].
        #[arg(long, value_name = "LEVEL")]
        log_level: Option<LogLevel>,
        /// Serve metrics for Prometheus at http://ADDR/metrics, in plain
        /// HTTP and without a login, so choose an address only your
        /// monitoring can reach, such as 127.0.0.1:9187. Off by default.
        #[arg(long, value_name = "ADDR")]
        metrics_listen: Option<SocketAddr>,
        /// The folder backups are kept in, such as a second disk or a
        /// network share mounted on this machine
        /// [default: <data-dir>/backups].
        #[arg(long, value_name = "DIR")]
        backups_folder: Option<PathBuf>,
        /// Back up every database (or those of --backup-database) this
        /// often: seconds, or with m, h or d, at least 1m. Requests are
        /// somewhat slower while a database is copied, so choose a quiet
        /// time with --backup-at. Off by default.
        #[arg(long, value_name = "TIME", value_parser = config::parse_duration)]
        backup_every: Option<std::time::Duration>,
        /// The time of day of the first scheduled backup, such as 03:00, in
        /// the server's timezone (--timezone). Without it, the first comes
        /// --backup-every after the server starts.
        #[arg(long, value_name = "HH:MM", value_parser = config::parse_time_of_day)]
        backup_at: Option<(u8, u8)>,
        /// How many scheduled backups of each database to keep: after each
        /// new one, older scheduled ones beyond this are deleted. Backups
        /// made by hand are never deleted. 0 keeps all [default: 7].
        #[arg(long, value_name = "N")]
        backup_keep: Option<usize>,
        /// A database the schedule backs up (repeatable). Without it,
        /// every database.
        #[arg(long = "backup-database", value_name = "NAME")]
        backup_databases: Vec<String>,
        /// Before serving, upgrade databases written in an older data
        /// format, as `urdr upgrade` does, instead of refusing to start.
        #[arg(long)]
        upgrade: bool,
    },
    /// Bring every database to this build's data format.
    ///
    /// An update of Urdr that changes how data is stored refuses to open
    /// databases in the older format until they are upgraded. Each such
    /// database is first backed up into the backups folder (<data-dir>/backups,
    /// or `[backups] folder` of <data-dir>/urdr.toml), then rewritten
    /// into a new copy that replaces it; that needs free disk space for one
    /// more copy of the largest database. Stop the server first. A crash
    /// leaves every database whole; run the command again to carry on.
    Upgrade {
        /// The data directory.
        #[arg(long, default_value = "urdr-data")]
        data_dir: PathBuf,
        /// Only report which databases need an upgrade; change nothing.
        #[arg(long)]
        check: bool,
    },
    /// Check that the backups are still as they were made.
    ///
    /// Reads every backup in the backups folder (<data-dir>/backups, or
    /// `[backups] folder` of <data-dir>/urdr.toml) and compares it with the
    /// checksums taken when it was made. The server may be running. Exits
    /// with 1 if a backup is damaged. Backups made by Urdr 0.5.3 or older
    /// have no checksums and are listed as such.
    VerifyBackups {
        /// Only the backups of this database.
        database: Option<String>,
        /// The data directory.
        #[arg(long, default_value = "urdr-data")]
        data_dir: PathBuf,
    },
    /// Connect to a server and run queries and commands.
    ///
    /// The password comes from URDR_PASSWORD or is asked for. With -c, -f
    /// or input that is not a terminal, the statements run once and the
    /// shell exits with 1 at the first error.
    Shell(urdr_shell::ShellArgs),
    /// Import a file or a folder of XML documents into a running server.
    ///
    /// A folder's .xml files are stored in COLLECTION and each sub-folder
    /// becomes a sub-collection; documents that exist are replaced. The
    /// password comes from URDR_PASSWORD or is asked for. Exits with 1 if
    /// some files failed, listing them.
    ///
    /// An import of 16 MB or more turns off the value index of each
    /// collection it fills while it stores the documents, several times
    /// faster, and builds it in one step at the end; --no-bulk keeps it
    /// on. Such an import then compacts the database, if the user may;
    /// --compact and --no-compact decide otherwise.
    Import(urdr_shell::ImportArgs),
    /// Export a database, or one collection, of a running server into a
    /// folder as plain files.
    ///
    /// Each collection becomes a folder, each XML document a file with
    /// its bytes exactly as stored, and each binary resource a file with
    /// its bytes; everything is read at one moment. Names that files cannot
    /// hold are written another way, and urdr-export.json lists every stored
    /// name, so `urdr import FOLDER DATABASE /` (or a collection, for a
    /// collection's export) gives back the same database. The folder must
    /// be new or empty. Only what the user may read is exported. Exits
    /// with 2 if the export failed; it then writes no urdr-export.json.
    Export(urdr_shell::ExportArgs),
    /// Compact a database of a running server: copy it, packed, into fresh
    /// files that replace the old ones, so it takes less disk space.
    ///
    /// Reads and writes go on meanwhile. The copy needs free disk space
    /// while it is made. Refused while a transaction is open. Needs
    /// `manage` on the database.
    Compact(urdr_shell::CompactArgs),
    /// Check that every index of a database of a running server holds what
    /// its documents say.
    ///
    /// Reads every document, works out the entries it should have in each
    /// index, and compares them with those stored. Changes nothing, and
    /// reads and writes go on meanwhile. Needs `manage` on the database.
    /// Exits with 0 if everything matches, 1 if something does not, 2 if
    /// the check failed.
    Check(urdr_shell::CheckArgs),
    /// Copy a backup of a database of a running server into a local
    /// folder, so it is kept off the server's machine.
    ///
    /// Backs the database up now, as `\backup` does, and downloads that
    /// backup; with --id, downloads a backup the server already has. The
    /// folder must be new or empty. `urdr upload-backup` brings it back, to
    /// this server or another. Administrators only. Exits with 2 if it
    /// failed.
    Backup(urdr_shell::BackupArgs),
    /// Copy a backup that `urdr backup` downloaded to a running server.
    ///
    /// The server keeps it as a backup of DATABASE, which need not exist,
    /// with the time it was taken; `\restore` makes a database from it.
    /// Administrators only. Exits with 2 if it failed; the server then
    /// keeps nothing of it.
    UploadBackup(urdr_shell::UploadBackupArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Command::Shell(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::main(args)).unwrap_or(2));
    }
    if let Command::Import(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::import_main(args)).unwrap_or(2));
    }
    if let Command::Export(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::export_main(args)).unwrap_or(2));
    }
    if let Command::Compact(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::compact_main(args)).unwrap_or(2));
    }
    if let Command::Check(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::check_main(args)).unwrap_or(2));
    }
    if let Command::Backup(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::backup_main(args)).unwrap_or(2));
    }
    if let Command::UploadBackup(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::upload_backup_main(args)).unwrap_or(2));
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if tracing::dispatcher::has_been_set() {
                tracing::error!("{e}");
            } else {
                eprintln!("urdr: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Command::Init {
            data_dir,
            self_signed,
            hostnames,
            exists_ok,
        } => {
            if exists_ok && datadir::is_initialized(&data_dir) {
                println!("{} is already initialized", data_dir.display());
                return Ok(());
            }
            let options = InitOptions {
                // Empty counts as unset, as a container passes it on.
                admin_password: std::env::var(ADMIN_PASSWORD_ENV)
                    .ok()
                    .filter(|p| !p.is_empty()),
                self_signed: self_signed.then_some(hostnames),
            };
            let report = datadir::init(&data_dir, &options)?;
            println!("initialized {}", data_dir.display());
            match report.password_file {
                Some(p) => println!(
                    "generated a password for user `admin`; it is in {} (readable only by you)",
                    p.display()
                ),
                None => println!("user `admin` has the password from {ADMIN_PASSWORD_ENV}"),
            }
            if let Some(c) = report.certificate {
                println!(
                    "wrote a self-signed certificate to {}; clients must trust it explicitly",
                    c.display()
                );
            }
            Ok(())
        }
        Command::Serve {
            data_dir,
            config,
            listen,
            cert,
            key,
            allow_folders,
            allow_write_folders,
            allow_folder_roots,
            allow_hosts,
            allow_programs,
            allow_schema_hosts,
            max_schema_size,
            max_query_memory,
            max_query_memory_total,
            max_result_size,
            max_query_time,
            max_running_queries,
            max_query_cores,
            max_query_helper_threads,
            max_connections,
            max_connections_per_address,
            max_requests_per_connection,
            max_upload_buffer,
            upload_timeout,
            cache_size,
            document_cache,
            disk_reserve,
            max_document_size,
            transaction_idle_time,
            index_build_threads,
            timezone,
            studio,
            allow_origins,
            log_file,
            log_keep,
            log_format,
            log_level,
            metrics_listen,
            backups_folder,
            backup_every,
            backup_at,
            backup_keep,
            backup_databases,
            upgrade,
        } => {
            let settings = config::load(
                &data_dir,
                config.as_deref(),
                Overrides {
                    listen,
                    cert,
                    key,
                    timezone,
                    query_memory: max_query_memory,
                    query_memory_total: max_query_memory_total,
                    result_size: max_result_size,
                    query_time: max_query_time,
                    running_queries: max_running_queries,
                    query_cores: max_query_cores,
                    query_helper_threads: max_query_helper_threads,
                    connections: max_connections,
                    connections_per_address: max_connections_per_address,
                    requests_per_connection: max_requests_per_connection,
                    upload_buffer: max_upload_buffer,
                    upload_timeout,
                    cache: cache_size,
                    document_cache,
                    disk_reserve,
                    document_size: max_document_size,
                    transaction_idle_time,
                    build_threads: index_build_threads,
                    log_keep,
                    folders: allow_folders,
                    write_folders: allow_write_folders,
                    folder_roots: allow_folder_roots,
                    hosts: allow_hosts,
                    programs: allow_programs,
                    schema_hosts: allow_schema_hosts,
                    schema_max_file: max_schema_size,
                    studio,
                    origins: allow_origins,
                    log_file,
                    log_format,
                    log_level,
                    metrics_listen,
                    backups_folder,
                    backup_every,
                    backup_at,
                    backup_keep,
                    backup_databases,
                },
            )?;
            urdr_server::diagnostics::init(settings.log_format, settings.log_level);
            let loaded = datadir::load(&data_dir)?;
            let studio = settings
                .studio
                .as_deref()
                .map(Studio::load)
                .transpose()?
                .map(std::sync::Arc::new);
            let tls = tls::server_config(&settings.cert, &settings.key)?;
            // What queries may reach outside the database (invariant 15).
            let sandbox = Sandbox::new(
                &SandboxConfig {
                    folders: settings.folders.clone(),
                    write_folders: settings.write_folders.clone(),
                    folder_roots: settings.folder_roots.clone(),
                    hosts: settings.hosts.clone(),
                    programs: settings.programs.clone(),
                },
                &[&data_dir, &settings.cert, &settings.key],
            )?;
            let (max_query_memory, max_result_size) = (settings.query_memory, settings.result_size);
            let listen = settings.listen;
            let sandbox_summary = sandbox.to_string();
            // Where schemas may be downloaded from (decision
            // `schema-sources`).
            let schema_sites = SchemaSites::new(&SchemaSitesConfig {
                hosts: settings.schema_hosts.clone(),
                max_file_bytes: settings.schema_max_file,
                ..SchemaSitesConfig::default()
            })?;
            let schema_summary = schema_sites.to_string();
            check_backups_folder(&data_dir, &settings.backups_folder)?;
            if upgrade {
                upgrade_databases(&data_dir, &settings.backups_folder, false)?;
            }
            let databases = datadir::databases_dir(&data_dir);
            let opening = std::time::Instant::now();
            let engine = Engine::open_with_options(
                datadir::databases_dir(&data_dir),
                loaded.users.clone(),
                &OpenOptions {
                    cache_bytes: settings.cache,
                    index_build_threads: settings.build_threads,
                    document_cache_bytes: settings.document_cache,
                    disk_reserve_bytes: settings.disk_reserve,
                },
            )?
            .with_backups(&settings.backups_folder)?
            .with_sandbox(sandbox)
            .with_schema_sites(
                schema_sites,
                std::sync::Arc::new(urdr_server::schema_tls::RustlsSchemaTls::new(None)?),
            )
            .with_limits(QueryLimits {
                memory: (max_query_memory > 0)
                    .then(|| usize::try_from(max_query_memory).unwrap_or(usize::MAX)),
                result_size: (max_result_size > 0).then_some(max_result_size),
                time: (!settings.query_time.is_zero()).then_some(settings.query_time),
                // 0: what the evaluator takes when nobody set a number.
                cores: std::num::NonZeroUsize::new(settings.query_cores),
            })
            .with_query_helper_threads(settings.query_helper_threads)
            .with_query_memory_budget(
                (settings.query_memory_total > 0)
                    .then(|| usize::try_from(settings.query_memory_total).unwrap_or(usize::MAX)),
            )
            .with_max_running(settings.running_queries)
            .with_implicit_timezone(settings.timezone)?
            .with_transaction_timeout(settings.transaction_idle_time);
            // The schedule's own handle on the engine.
            let scheduled = engine.clone();
            let ending = engine.clone();
            // The threads one query uses, for the line at startup.
            let engine_cores = engine.limits().threads();
            tracing::info!(
                "opened the databases in {} in {:.1} s",
                databases.display(),
                opening.elapsed().as_secs_f64()
            );
            for (name, e) in engine.unavailable_databases() {
                tracing::error!(
                    "database {name} is unavailable, the others are not affected: {e}. \
                     Requests for it try again now and then. If its files are damaged, \
                     drop it and restore a backup"
                );
            }
            let metrics = std::sync::Arc::new(
                Metrics::new(Some(databases.clone()))
                    .with_backups(Some(settings.backups_folder.clone())),
            );
            metrics.watch(engine.clone());
            let limits = Limits {
                max_connections: settings.connections,
                max_connections_per_address: settings.connections_per_address,
                max_requests: settings.requests_per_connection,
                max_upload_buffer: usize::try_from(settings.upload_buffer).unwrap_or(usize::MAX),
                upload_timeout: settings.upload_timeout,
                // 0 for no limit; `config::load` checked that it fits.
                max_document_size: match settings.document_size {
                    0 => usize::MAX,
                    n => usize::try_from(n).unwrap_or(usize::MAX),
                },
                ..Limits::default()
            };
            // The HTTP API takes request bodies up to the size of a stored
            // document (decision 75).
            // One token store for HTTP bearer tokens and Ratatoskr's TOKEN
            // login (decision `login-tokens`).
            let tokens = std::sync::Arc::new(urdr_http_api::Tokens::default());
            // One count of failed logins for both, so that an address
            // cannot go on guessing on the other one (security report M3).
            let logins = std::sync::Arc::new(urdr_http_api::Logins::default());
            let http = Api::with_logins(
                engine.clone(),
                loaded.users.clone(),
                loaded.login_secret.clone(),
                limits.max_document_size,
                std::sync::Arc::clone(&tokens),
                std::sync::Arc::clone(&logins),
            )
            .service();
            let shared = Shared {
                backend: std::sync::Arc::new(engine),
                users: loaded.users,
                login_secret: loaded.login_secret,
                limits,
                http: Some(http),
                tokens,
                logins,
                web: Web {
                    origins: settings.origins.clone(),
                    studio,
                },
                log: std::sync::Arc::new(
                    match &settings.log_file {
                        Some(file) => {
                            ServerLog::with_file(settings.log_keep, file).map_err(|e| {
                                urdr_server::ServerError::Io(format!(
                                    "cannot open the log file {}: {e}",
                                    file.display()
                                ))
                            })?
                        }
                        None => ServerLog::new(settings.log_keep),
                    }
                    .with_metrics(std::sync::Arc::clone(&metrics)),
                ),
            };
            // Queries run on the runtime's blocking threads. Their default
            // 2 MiB stack fits the deepest query the parser accepts only
            // in release builds; a stack overflow aborts the server.
            let runtime = urdr_server::runtime()?;
            runtime.block_on(async {
                let server = Server::bind(listen, tls, shared).await?;
                // Also on standard output, as before, where scripts and
                // tests look for the port.
                let addr = server.local_addr()?;
                println!("urdr {} listening on {addr}", env!("CARGO_PKG_VERSION"));
                tracing::info!("urdr {} listening on {addr}", env!("CARGO_PKG_VERSION"));
                if let Some(file) = &settings.file {
                    tracing::info!("configuration: {}", file.display());
                }
                tracing::info!("sandbox: {sandbox_summary}");
                tracing::info!("schemas: {schema_summary} to download from");
                if let Some(file) = &settings.log_file {
                    tracing::info!("request log: also written to {}", file.display());
                }
                if let Some(dir) = &settings.studio {
                    tracing::info!("studio: {} served under /studio/", dir.display());
                }
                if !settings.origins.is_empty() {
                    tracing::info!(
                        "web pages may also connect from: {}",
                        settings.origins.join(", ")
                    );
                }
                tracing::info!(
                    "query limits: memory {} each and {} for all together, results {}, time {}, {} running at once",
                    shown(max_query_memory),
                    shown(settings.query_memory_total),
                    shown(max_result_size),
                    shown_time(settings.query_time),
                    shown_count(settings.running_queries),
                );
                if settings.query_memory_total > 0
                    && (max_query_memory == 0 || max_query_memory > settings.query_memory_total)
                {
                    tracing::warn!(
                        "query_memory_total ({}) is less than one query may hold ({}): \
                         a query alone can use up the memory all queries share",
                        shown(settings.query_memory_total),
                        shown(max_query_memory),
                    );
                }
                tracing::info!(
                    "query threads: {} for one query, {} more for all queries together",
                    match engine_cores {
                        Some(n) => n.to_string(),
                        None => "1".to_owned(),
                    },
                    settings.query_helper_threads,
                );
                tracing::info!(
                    "connection limits: {} open, {} per address, {} requests each, uploads {} each and {} between pieces",
                    shown_count(settings.connections),
                    shown_count(settings.connections_per_address),
                    shown_count(settings.requests_per_connection),
                    shown(settings.upload_buffer),
                    shown_time(settings.upload_timeout),
                );
                tracing::info!(
                    "documents up to {}; {}; {}; unused transactions rolled back after {:?}; index build threads {}; {} log entries kept in memory",
                    shown(settings.document_size),
                    match settings.document_cache {
                        0 => "no read documents kept".to_owned(),
                        n => format!("read documents kept in up to {}", shown(n)),
                    },
                    match settings.disk_reserve {
                        0 => "no free disk space reserved".to_owned(),
                        n => format!("{} of free disk space reserved", shown(n)),
                    },
                    settings.transaction_idle_time,
                    match settings.build_threads {
                        0 => "automatic".to_owned(),
                        n => n.to_string(),
                    },
                    settings.log_keep
                );
                tracing::info!("backups: kept in {}", settings.backups_folder.display());
                let backup_task = settings.backup_schedule.clone().map(|schedule| {
                    tracing::info!(
                        "backups: {} every {}{}, keeping {} scheduled ones of each",
                        if schedule.databases.is_empty() {
                            "every database".to_owned()
                        } else {
                            schedule.databases.join(", ")
                        },
                        shown_time(schedule.every),
                        schedule.at.map_or(String::new(), |(h, m)| format!(
                            ", the first at {h:02}:{m:02}"
                        )),
                        match schedule.keep {
                            0 => "all".to_owned(),
                            n => n.to_string(),
                        },
                    );
                    tokio::spawn(urdr_server::schedule::run(
                        scheduled,
                        schedule,
                        settings.timezone,
                        std::sync::Arc::clone(&metrics),
                    ))
                });
                let metrics_task = match settings.metrics_listen {
                    Some(addr) => {
                        let listener = metrics::bind(addr).await.map_err(|e| {
                            urdr_server::ServerError::Io(format!(
                                "cannot serve metrics on {addr}: {e}"
                            ))
                        })?;
                        if !addr.ip().is_loopback() {
                            tracing::warn!(
                                "metrics are served without a login on {addr}, which other machines may reach"
                            );
                        }
                        tracing::info!("metrics: http://{addr}/metrics");
                        Some(tokio::spawn(metrics::serve(listener, metrics)))
                    }
                    None => None,
                };
                tokio::select! {
                    () = server.run() => {}
                    signal = stop_signal() => tracing::info!("shutting down on {signal}"),
                }
                ending.end_copies();
                if let Some(task) = metrics_task {
                    task.abort();
                }
                if let Some(task) = backup_task {
                    task.abort();
                }
                Ok::<(), Box<dyn std::error::Error>>(())
            })
        }
        Command::Upgrade { data_dir, check } => {
            if !data_dir.is_dir() {
                return Err(format!("{} is not a directory", data_dir.display()).into());
            }
            // Upgrades back up into the folder `urdr serve` keeps
            // backups in, so they can be restored as any other.
            let settings = config::load(&data_dir, None, Overrides::default())?;
            check_backups_folder(&data_dir, &settings.backups_folder)?;
            upgrade_databases(&data_dir, &settings.backups_folder, check)
        }
        Command::VerifyBackups { database, data_dir } => {
            if !data_dir.is_dir() {
                return Err(format!("{} is not a directory", data_dir.display()).into());
            }
            let settings = config::load(&data_dir, None, Overrides::default())?;
            verify_backups(&settings.backups_folder, database.as_deref())
        }
        Command::Shell(_)
        | Command::Import(_)
        | Command::Export(_)
        | Command::Compact(_)
        | Command::Check(_)
        | Command::Backup(_)
        | Command::UploadBackup(_) => Ok(()),
    }
}

/// Waits for a request to stop: Ctrl-C (SIGINT) anywhere, and on Unix also
/// SIGTERM, which `docker stop`, `systemctl stop` and `kill` send. Either
/// lets the server close its databases, which checkpoints them, so the
/// next start does not replay the log. Without a SIGTERM handler the
/// process died at once, and in a container, where the server is process
/// 1, the signal was ignored until the runtime killed it.
async fn stop_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => tokio::select! {
                _ = tokio::signal::ctrl_c() => "SIGINT",
                _ = term.recv() => "SIGTERM",
            },
            Err(e) => {
                tracing::warn!("cannot listen for SIGTERM: {e}");
                let _ = tokio::signal::ctrl_c().await;
                "SIGINT"
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "Ctrl-C"
    }
}

/// Refuses a backups folder that was set and does not exist: most often a
/// network share that is not mounted, where backups would otherwise fill
/// the local disk unseen. The default folder is created as needed.
fn check_backups_folder(
    data_dir: &std::path::Path,
    folder: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if folder != datadir::backups_dir(data_dir) && !folder.is_dir() {
        return Err(format!(
            "the backups folder {} does not exist; create it, or mount the disk or share it is on",
            folder.display()
        )
        .into());
    }
    Ok(())
}

/// Checks the backups in `folder` and says what it found on standard
/// output, one line each as it goes.
fn verify_backups(
    folder: &std::path::Path,
    database: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut all, mut damaged, mut unchecked) = (0, 0, 0);
    Engine::verify_backups(folder, database, |b| {
        all += 1;
        let what = match b.state {
            BackupState::Whole => "whole".to_owned(),
            BackupState::NoChecksums => {
                unchecked += 1;
                "not checked, it was made without checksums".to_owned()
            }
            BackupState::Damaged(why) => {
                damaged += 1;
                format!("DAMAGED: {why}")
            }
        };
        println!("{} {}: {what}", b.database, b.id);
    })?;
    println!("{all} backups: {damaged} damaged, {unchecked} without checksums");
    if damaged > 0 {
        return Err(format!(
            "{damaged} of {all} backups are damaged and cannot be restored; make new ones"
        )
        .into());
    }
    Ok(())
}

/// Upgrades, or with `check` reports on, the databases of `data_dir`, and
/// says what it did on standard output.
fn upgrade_databases(
    data_dir: &std::path::Path,
    backups: &std::path::Path,
    check: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let reports = Engine::upgrade(
        datadir::databases_dir(data_dir),
        Some(backups),
        urdr_engine::DEFAULT_CACHE_BYTES,
        check,
    )?;
    let current = urdr_engine::DATA_FORMAT_VERSION;
    let mut pending = 0;
    for r in &reports {
        if r.from == r.to {
            if !check {
                continue;
            }
            println!("{}: data format {}, current", r.database, r.from);
        } else if check {
            pending += 1;
            println!(
                "{}: data format {}, needs an upgrade to {}",
                r.database, r.from, r.to
            );
        } else {
            let backup = r
                .backup
                .as_ref()
                .map_or(String::new(), |b| format!("; backup {}", b.id));
            println!(
                "{}: upgraded from data format {} to {}{backup}",
                r.database, r.from, r.to
            );
        }
    }
    if check {
        println!(
            "{} of {} databases need an upgrade to data format {current}",
            pending,
            reports.len()
        );
    }
    Ok(())
}

/// A size limit for people: `256 MiB`, or `none` for 0.
fn shown(bytes: u64) -> String {
    match bytes {
        0 => "none".into(),
        b if b % (1 << 30) == 0 => format!("{} GiB", b >> 30),
        b if b % (1 << 20) == 0 => format!("{} MiB", b >> 20),
        b if b % (1 << 10) == 0 => format!("{} KiB", b >> 10),
        b => format!("{b} bytes"),
    }
}

/// A limit on a count, for the startup log.
fn shown_count(n: usize) -> String {
    if n == 0 {
        "no limit".into()
    } else {
        n.to_string()
    }
}

/// A time limit, for the startup log.
fn shown_time(t: std::time::Duration) -> String {
    match t.as_millis() {
        0 => "none".into(),
        ms if ms % 3_600_000 == 0 => format!("{} h", ms / 3_600_000),
        ms if ms % 60_000 == 0 => format!("{} min", ms / 60_000),
        ms if ms % 1000 == 0 => format!("{} s", ms / 1000),
        ms => format!("{ms} ms"),
    }
}
