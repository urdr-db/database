//! Interactive shell (`urdr shell`).
//!
//! Layer: 7. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The shell connects with [`urdr_client`] and reads statements: XQuery
//! queries, ended by `;` at the end of a line (see [`split`] for the exact
//! rule), and backslash commands such as `\context dict haller/1.xml` or
//! `\help`, one per line (decision 54, like psql). Interactively it keeps a history,
//! completes commands and keywords with Tab and indents XML and JSON
//! results. With `-c`, `-f` or input that is not a terminal it runs the
//! statements once and stops at the first error, for scripts.
#![forbid(unsafe_code)]

mod admin;
mod bind;
mod commands;
mod pretty;
mod repl;
mod split;

use std::io::{IsTerminal as _, Read as _};
use std::path::PathBuf;

use urdr_client::{
    Bulk, Client, ClientError, Compaction, ConnectOptions, ImportFiles, ImportOptions,
    ImportReport, Query, v1,
};

/// How to reach and log in to the server, for `urdr shell` and
/// `urdr import`. The password comes from `URDR_PASSWORD` or is asked for;
/// with `URDR_TOKEN` set, the shell logs in with that login token instead
/// (decision `login-tokens`).
#[derive(Clone, Debug, clap::Args)]
pub struct ConnectArgs {
    /// Server address, `host` or `host:port`.
    #[arg(long, short = 'H', default_value = "localhost:7878")]
    pub host: String,
    /// User name.
    #[arg(long, short = 'u', default_value = "admin")]
    pub user: String,
    /// PEM certificate to trust, such as the server's self-signed
    /// `tls/server.crt`. Without it the system's roots are used.
    #[arg(long)]
    pub ca: Option<PathBuf>,
    /// Name the server certificate must carry, if not the host's.
    #[arg(long)]
    pub server_name: Option<String>,
}

impl ConnectArgs {
    /// Connects and logs in with `URDR_TOKEN`, or with the password,
    /// asking for it if needed.
    fn connect(&self, client_name: &str) -> Result<(tokio::runtime::Runtime, Client), ClientError> {
        let token = std::env::var(TOKEN_ENV).ok().filter(|t| !t.is_empty());
        let password = if token.is_some() {
            String::new()
        } else {
            password(&self.user)?
        };
        let mut options = ConnectOptions::new(&self.host, &self.user, &password);
        options.token = token;
        options.client_name = client_name.into();
        if let Some(ca) = &self.ca {
            options.ca_pem = Some(
                std::fs::read(ca)
                    .map_err(|e| ClientError::Config(format!("{}: {e}", ca.display())))?,
            );
        }
        if let Some(name) = &self.server_name {
            options.server_name.clone_from(name);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let client = runtime.block_on(Client::connect(&options))?;
        Ok((runtime, client))
    }
}

/// Command-line options of `urdr shell`.
#[derive(Clone, Debug, clap::Args)]
pub struct ShellArgs {
    /// The server to connect to.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// Run these statements and exit (repeatable). Each is one query or
    /// command; a query needs no `;`.
    #[arg(long, short = 'c')]
    pub command: Vec<String>,
    /// Run the statements in this file and exit.
    #[arg(long, short = 'f')]
    pub file: Option<PathBuf>,
    /// Output method: xml, json, adaptive, text, html or xhtml. Without
    /// it, each query's own `declare option output:method` applies, or xml.
    #[arg(long)]
    pub format: Option<String>,
    /// Print results exactly as the server sends them, without indenting.
    #[arg(long)]
    pub raw: bool,
    /// Let the server download schemas on plain http: when checking
    /// documents. Anyone on the way can read and change such a download,
    /// and the server's copy is then used by everyone; see
    /// `\http-schemas`.
    #[arg(long)]
    pub allow_http_schemas: bool,
}

/// Where the password comes from when not asked for on the terminal.
pub const PASSWORD_ENV: &str = "URDR_PASSWORD";

/// A login token to log in with instead of the password (protocol 1.9).
/// An environment variable, not an option, so that it does not show in the
/// system's process list.
pub const TOKEN_ENV: &str = "URDR_TOKEN";

/// Settings a session can change with commands.
#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub(crate) method: v1::OutputMethod,
    pub(crate) context: Option<(String, String)>,
    pub(crate) timing: bool,
    pub(crate) timeout_ms: u32,
    /// Most threads a query or stylesheet may use (`\cores`); 0 for the
    /// server's number.
    pub(crate) cores: u32,
    pub(crate) raw: bool,
    /// Check `xsl:assert` when stylesheets run (`\assertions`).
    pub(crate) assertions: bool,
    /// The open transaction, from `\begin`: its id and database.
    /// Queries, `\store`, `\get` and `\delete` are its steps.
    pub(crate) txn: Option<(u64, String)>,
    /// External variables from `\bind`, sent with every query.
    pub(crate) variables: Vec<bind::Binding>,
    /// The query language and its version, from `\language`; an empty
    /// version is the server default.
    pub(crate) language: v1::QueryLanguage,
    pub(crate) language_version: String,
    /// Serialization parameters from `\serialize`, sent with every query,
    /// in the order they were set.
    pub(crate) serialization: Vec<(String, String)>,
}

/// What a statement asks the shell to do next.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    Continue,
    Quit,
}

/// A connected shell.
pub(crate) struct Shell {
    pub(crate) runtime: tokio::runtime::Runtime,
    pub(crate) client: Client,
    pub(crate) settings: Settings,
    pub(crate) interrupts: Interrupts,
}

/// Ctrl+C. While a query runs it cancels the query on the server and the
/// shell carries on; at any other time it ends the shell, as it did before
/// the shell listened for it (exit code 130, as shells give for SIGINT).
/// At the prompt the line editor reads Ctrl+C as a key, so it never comes
/// here.
pub(crate) struct Interrupts {
    query_running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pressed: std::sync::Arc<tokio::sync::Notify>,
}

impl Interrupts {
    /// Starts listening; the listener runs whenever `runtime` does.
    fn listen(runtime: &tokio::runtime::Runtime) -> Self {
        use std::sync::atomic::Ordering;
        let query_running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pressed = std::sync::Arc::new(tokio::sync::Notify::new());
        let (running, notify) = (query_running.clone(), pressed.clone());
        runtime.spawn(async move {
            while tokio::signal::ctrl_c().await.is_ok() {
                if running.load(Ordering::SeqCst) {
                    notify.notify_one();
                } else {
                    eprintln!();
                    std::process::exit(130);
                }
            }
        });
        Self {
            query_running,
            pressed,
        }
    }
}

impl Shell {
    /// Runs one statement and prints its result to `out`.
    pub(crate) fn run(
        &mut self,
        statement: &str,
        out: &mut dyn std::io::Write,
    ) -> Result<Next, ClientError> {
        let statement = statement.trim();
        if let Some(command) = statement.strip_prefix('\\') {
            return commands::run(self, command, out);
        }
        if statement.is_empty() {
            return Ok(Next::Continue);
        }
        self.query(statement, out)?;
        Ok(Next::Continue)
    }

    /// Passes on a step's result; if the step failed in a way that ended
    /// the transaction (a write conflict, or it was over already), forgets
    /// the transaction and says so in the error.
    pub(crate) fn step_ended<T>(
        &mut self,
        result: Result<T, ClientError>,
    ) -> Result<T, ClientError> {
        if let Err(ClientError::Server(e)) = &result
            && matches!(e.code.as_str(), "urdr:TXN0001" | "urdr:TXN0003")
        {
            self.settings.txn = None;
            let mut e = e.clone();
            e.message
                .push_str(" (the transaction is over; \\begin a new one)");
            return Err(ClientError::Server(e));
        }
        result
    }

    /// `text` as a query with the session's settings.
    pub(crate) fn query_for(&self, text: &str) -> Query {
        let mut query = Query::new(text)
            .output(self.settings.method)
            .timeout_ms(self.settings.timeout_ms)
            .cores(self.settings.cores)
            .language(self.settings.language)
            .language_version(&self.settings.language_version);
        for (name, value) in &self.settings.serialization {
            query = query.parameter(name, value);
        }
        if let Some((db, path)) = &self.settings.context {
            query = query.context(db, path);
        }
        bind::apply(&self.settings.variables, query)
    }

    /// Runs a query, printing each item as it arrives; Ctrl+C cancels it.
    fn query(&mut self, text: &str, out: &mut dyn std::io::Write) -> Result<(), ClientError> {
        use std::sync::atomic::Ordering;
        let query = self.query_for(text);
        let started = std::time::Instant::now();
        let Self {
            runtime,
            client,
            settings,
            interrupts,
        } = self;
        let settings = &*settings;
        interrupts.query_running.store(true, Ordering::SeqCst);
        let ran = runtime.block_on(async {
            match &settings.txn {
                Some((id, db)) => {
                    let mut tx = client.transaction(*id, db);
                    let stream = tx.query_stream(&query).await?;
                    print_stream(stream, settings, &interrupts.pressed, out).await
                }
                None => {
                    let stream = client.query_stream(&query).await?;
                    print_stream(stream, settings, &interrupts.pressed, out).await
                }
            }
        });
        interrupts.query_running.store(false, Ordering::SeqCst);
        let ran = if self.settings.txn.is_some() {
            self.step_ended(ran)?
        } else {
            ran?
        };
        if ran.cancelled {
            // A cancelled step changed nothing, and an open transaction
            // stays open.
            writeln!(
                out,
                "(cancelled after {} item{})",
                ran.items,
                plural(ran.items)
            )?;
            return Ok(());
        }
        if ran.documents_changed > 0 {
            let n = ran.documents_changed;
            let saved = if self.settings.txn.is_some() {
                "in the transaction"
            } else {
                "saved"
            };
            writeln!(out, "({n} document{} changed, {saved})", plural(n))?;
        }
        if self.settings.timing {
            writeln!(
                out,
                "({} item{}, {:.1} ms on the server, {:.1} ms in all)",
                ran.items,
                plural(ran.items),
                ran.elapsed_micros as f64 / 1000.0,
                started.elapsed().as_secs_f64() * 1000.0
            )?;
        }
        Ok(())
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What a query run by [`print_stream`] came to.
struct Ran {
    items: u64,
    elapsed_micros: u64,
    documents_changed: u64,
    cancelled: bool,
}

/// Prints a query's items as they arrive, until it ends or `pressed` is
/// notified (Ctrl+C), which cancels it.
async fn print_stream(
    mut stream: urdr_client::QueryStream<'_>,
    settings: &Settings,
    pressed: &tokio::sync::Notify,
    out: &mut dyn std::io::Write,
) -> Result<Ran, ClientError> {
    let mut items = 0;
    loop {
        let next = tokio::select! {
            next = stream.next() => next?,
            () = pressed.notified() => {
                let cancelled = stream.cancel().await?;
                return Ok(Ran { items, elapsed_micros: 0, documents_changed: 0, cancelled });
            }
        };
        let Some(item) = next else { break };
        items += 1;
        writeln!(out, "{}", shown(&item, settings))?;
        out.flush()?;
    }
    Ok(Ran {
        items,
        elapsed_micros: stream.elapsed_micros().unwrap_or(0),
        documents_changed: stream.documents_changed().unwrap_or(0),
        cancelled: false,
    })
}

/// An item as the shell prints it.
fn shown(item: &urdr_client::Item, settings: &Settings) -> String {
    let text = item.text();
    if settings.raw {
        return text;
    }
    match settings.method {
        v1::OutputMethod::Json => pretty::json(&text),
        // The query may have declared its own method: indent what looks
        // like JSON or XML, as written.
        v1::OutputMethod::Unspecified if text.starts_with(['{', '[']) => pretty::json(&text),
        v1::OutputMethod::Unspecified if !text.starts_with('<') => text,
        _ if is_node(item.kind) => pretty::xml(&text),
        _ => text,
    }
}

fn is_node(kind: v1::ItemKind) -> bool {
    matches!(kind, v1::ItemKind::Document | v1::ItemKind::Element)
}

/// The output method named `name`; `auto` leaves it unspecified, so each
/// query's own declaration applies (decision `output-precedence`).
pub(crate) fn output_method(name: &str) -> Option<v1::OutputMethod> {
    Some(match name {
        "auto" => v1::OutputMethod::Unspecified,
        "xml" => v1::OutputMethod::Xml,
        "json" => v1::OutputMethod::Json,
        "adaptive" => v1::OutputMethod::Adaptive,
        "text" => v1::OutputMethod::Text,
        "html" => v1::OutputMethod::Html,
        "xhtml" => v1::OutputMethod::Xhtml,
        _ => return None,
    })
}

/// The name `\format` shows for a method.
pub(crate) fn output_method_name(method: v1::OutputMethod) -> &'static str {
    match method {
        v1::OutputMethod::Unspecified => "auto (the query's own, or xml)",
        v1::OutputMethod::Xml => "xml",
        v1::OutputMethod::Json => "json",
        v1::OutputMethod::Adaptive => "adaptive",
        v1::OutputMethod::Text => "text",
        v1::OutputMethod::Html => "html",
        v1::OutputMethod::Xhtml => "xhtml",
    }
}

/// Runs `urdr shell`; returns the process exit code: 0 on success, 1 if a
/// statement failed in one-shot mode, 2 if the shell could not start.
pub fn main(args: &ShellArgs) -> i32 {
    match start(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("urdr shell: {e}");
            2
        }
    }
}

fn start(args: &ShellArgs) -> Result<i32, ClientError> {
    let method = match &args.format {
        None => v1::OutputMethod::Unspecified,
        Some(f) => output_method(f).ok_or_else(|| {
            ClientError::Config(format!(
                "unknown format {f:?}; use auto, xml, json, adaptive, text, html or xhtml"
            ))
        })?,
    };
    let one_shot =
        !args.command.is_empty() || args.file.is_some() || !std::io::stdin().is_terminal();
    let (runtime, mut client) = args.connect.connect("urdr-shell")?;
    if args.allow_http_schemas {
        client.set_allow_http_schemas(true);
    }
    let interrupts = Interrupts::listen(&runtime);
    let mut shell = Shell {
        runtime,
        interrupts,
        client,
        settings: Settings {
            method,
            context: None,
            timing: false,
            assertions: false,
            timeout_ms: 0,
            cores: 0,
            raw: args.raw,
            txn: None,
            variables: Vec::new(),
            language: v1::QueryLanguage::Xquery,
            language_version: String::new(),
            serialization: Vec::new(),
        },
    };
    if !one_shot {
        return Ok(repl::run(&mut shell));
    }
    let mut statements: Vec<String> = Vec::new();
    for c in &args.command {
        // A query given with -c needs no ';', but may have one.
        statements.push(split::complete_query(c).unwrap_or(c).to_owned());
    }
    let script = match &args.file {
        Some(path) => Some(
            std::fs::read_to_string(path)
                .map_err(|e| ClientError::Config(format!("{}: {e}", path.display())))?,
        ),
        None if args.command.is_empty() => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            Some(text)
        }
        None => None,
    };
    if let Some(text) = script {
        statements.extend(split::split_script(&text));
    }
    Ok(run_script(&mut shell, &statements, &mut std::io::stdout()))
}

/// Command-line options of `urdr import`.
#[derive(Clone, Debug, clap::Args)]
pub struct ImportArgs {
    /// The server to import into.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// A file, or a folder whose XML documents, schemas, stylesheets and
    /// query files (with `--all`, every file) are imported, with each
    /// sub-folder as a sub-collection.
    pub source: PathBuf,
    /// The database.
    pub database: String,
    /// The collection to import into; created if it does not exist.
    pub collection: String,
    /// Compact the database afterwards, however little was imported.
    /// Without this, an import of 16 MB or more compacts it.
    #[arg(long, conflicts_with = "no_compact")]
    pub compact: bool,
    /// Do not compact the database afterwards.
    #[arg(long)]
    pub no_compact: bool,
    /// Keep the value index of each collection as documents are stored,
    /// however much is imported. Without this, an import of 16 MB or more
    /// turns it off while it stores the documents, several times faster,
    /// and builds it in one step at the end.
    #[arg(long)]
    pub no_bulk: bool,
    /// Store every other file too (images, PDFs, CSS, ...), byte for byte
    /// as a binary resource. Hidden files and folders are still skipped.
    /// Without this, only XML documents, schemas, stylesheets and query
    /// files are stored.
    #[arg(long)]
    pub all: bool,
    /// For an export's folder: leave out the full-text and range indexes
    /// and value index settings its manifest lists. Without this, they
    /// are declared again once the documents are stored, which needs
    /// `manage` on the collections.
    #[arg(long)]
    pub no_indexes: bool,
}

impl ImportArgs {
    fn options(&self) -> ImportOptions {
        let compaction = if self.compact {
            Compaction::Always
        } else if self.no_compact {
            Compaction::Never
        } else {
            Compaction::Auto
        };
        let bulk = if self.no_bulk {
            Bulk::Never
        } else {
            Bulk::Auto
        };
        let files = if self.all {
            ImportFiles::All
        } else {
            ImportFiles::Known
        };
        ImportOptions {
            compaction,
            bulk,
            files,
            skip_indexes: self.no_indexes,
        }
    }
}

/// Command-line options of `urdr export`.
#[derive(Clone, Debug, clap::Args)]
pub struct ExportArgs {
    /// The server to export from.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// The database.
    pub database: String,
    /// The folder to write; created if it does not exist, and it must be
    /// empty if it does.
    pub folder: PathBuf,
    /// One collection to export, with the collections inside it. Without
    /// it, the whole database.
    pub collection: Option<String>,
}

/// Runs `urdr export`; returns the process exit code: 0 if everything was
/// exported, 2 if the export failed (it then writes no manifest).
pub fn export_main(args: &ExportArgs) -> i32 {
    let run = || -> Result<(), ClientError> {
        let (runtime, mut client) = args.connect.connect("urdr-export")?;
        let collection = args.collection.as_deref().unwrap_or("");
        let report = runtime.block_on(client.export(&args.database, collection, &args.folder))?;
        print_export(&report, &mut std::io::stdout())?;
        let _ = runtime.block_on(client.close());
        Ok(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("urdr export: {e}");
            2
        }
    }
}

/// What an export did: one line, then a line for each name written
/// another way and each resource missed, and a warning when the server
/// could not read everything at one moment.
pub(crate) fn print_export(
    report: &urdr_client::ExportReport,
    out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    #[allow(clippy::cast_precision_loss)] // Shown to one decimal.
    let mb = report.bytes as f64 / 1e6;
    writeln!(
        out,
        "exported {}, {} and {} ({mb:.1} MB) to {}",
        plural(report.documents, "document", "documents"),
        plural(report.binaries, "binary resource", "binary resources"),
        plural(report.collections, "collection", "collections"),
        report.folder.display()
    )?;
    if report.indexes > 0 {
        writeln!(
            out,
            "  with {}, which an import declares again",
            plural(
                report.indexes,
                "full-text or range index",
                "full-text and range indexes"
            )
        )?;
    }
    for (stored, file) in &report.renamed {
        writeln!(out, "  {stored} written as {file}")?;
    }
    for missed in &report.missed {
        writeln!(
            out,
            "  {missed} was deleted while the export ran, and is not in it"
        )?;
    }
    if !report.one_moment {
        writeln!(
            out,
            "note: this server is older than protocol 1.18, so documents stored while the \
             export ran may be missing; export again when nobody writes"
        )?;
    }
    Ok(())
}

/// Command-line options of `urdr backup`.
#[derive(Clone, Debug, clap::Args)]
pub struct BackupArgs {
    /// The server.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// The database.
    pub database: String,
    /// The local folder to write the backup into; created if it does not
    /// exist, and it must be empty if it does.
    pub folder: PathBuf,
    /// Download this backup, one the server has already made, instead of
    /// backing the database up now.
    #[arg(long)]
    pub id: Option<String>,
}

/// Runs `urdr backup`; returns the process exit code: 0 if the backup is
/// in the folder, 2 if not.
pub fn backup_main(args: &BackupArgs) -> i32 {
    let run = || -> Result<(), ClientError> {
        let (runtime, mut client) = args.connect.connect("urdr-backup")?;
        let mut out = std::io::stdout();
        let id = match &args.id {
            Some(id) => id.clone(),
            None => {
                let made = runtime.block_on(client.backup_database(&args.database))?;
                admin::print_backed_up(&made, &mut out)?;
                made.id
            }
        };
        let got = runtime.block_on(client.download_backup(&args.database, &id, &args.folder))?;
        admin::print_downloaded(&args.database, &id, &got, &mut out)?;
        let _ = runtime.block_on(client.close());
        Ok(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("urdr backup: {e}");
            2
        }
    }
}

/// Command-line options of `urdr upload-backup`.
#[derive(Clone, Debug, clap::Args)]
pub struct UploadBackupArgs {
    /// The server.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// The local folder `urdr backup` wrote.
    pub folder: PathBuf,
    /// The database the backup is kept for on the server; it need not
    /// exist.
    pub database: String,
}

/// Runs `urdr upload-backup`; returns the process exit code: 0 if the
/// server keeps the backup, 2 if not.
pub fn upload_backup_main(args: &UploadBackupArgs) -> i32 {
    let run = || -> Result<(), ClientError> {
        let (runtime, mut client) = args.connect.connect("urdr-upload-backup")?;
        let b = runtime.block_on(client.upload_backup(&args.folder, &args.database))?;
        admin::print_uploaded(&b, &mut std::io::stdout())?;
        let _ = runtime.block_on(client.close());
        Ok(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("urdr upload-backup: {e}");
            2
        }
    }
}

/// Command-line options of `urdr compact`.
#[derive(Clone, Debug, clap::Args)]
pub struct CompactArgs {
    /// The server.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// The database to compact.
    pub database: String,
}

/// Runs `urdr compact`; returns the process exit code: 0 if the database
/// was compacted, 2 if not.
pub fn compact_main(args: &CompactArgs) -> i32 {
    let run = || -> Result<(), ClientError> {
        let (runtime, mut client) = args.connect.connect("urdr-compact")?;
        let report = runtime.block_on(client.compact_database(&args.database))?;
        print_compacted(&args.database, &report, &mut std::io::stdout())?;
        let _ = runtime.block_on(client.close());
        Ok(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("urdr compact: {e}");
            2
        }
    }
}

/// One line on what a compaction did.
pub(crate) fn print_compacted(
    database: &str,
    r: &v1::DatabaseCompacted,
    out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    // Sizes in decimal megabytes, as file managers show them.
    #[allow(clippy::cast_precision_loss)] // Shown to one decimal.
    let mb = |b: u64| b as f64 / 1e6;
    #[allow(clippy::cast_precision_loss)]
    let seconds = r.elapsed_micros as f64 / 1e6;
    writeln!(
        out,
        "compacted {database}: {} records, {:.1} MB -> {:.1} MB in {seconds:.1} s",
        r.records,
        mb(r.bytes_before),
        mb(r.bytes_after),
    )
}

/// Command-line options of `urdr check`.
#[derive(Clone, Debug, clap::Args)]
pub struct CheckArgs {
    /// The server.
    #[command(flatten)]
    pub connect: ConnectArgs,
    /// The database to check.
    pub database: String,
}

/// Runs `urdr check`; returns the process exit code: 0 if every index
/// matches the documents, 1 if some do not, 2 if the check failed.
pub fn check_main(args: &CheckArgs) -> i32 {
    let run = || -> Result<i32, ClientError> {
        let (runtime, mut client) = args.connect.connect("urdr-check")?;
        let report = runtime.block_on(client.check_indexes(&args.database))?;
        print_checked(&args.database, &report, &mut std::io::stdout())?;
        let _ = runtime.block_on(client.close());
        Ok(i32::from(report.problem_count > 0))
    };
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("urdr check: {e}");
            2
        }
    }
}

/// What a check of a database's indexes found: a line for each problem
/// and each collection left out, then one on the whole.
pub(crate) fn print_checked(
    database: &str,
    r: &v1::IndexesChecked,
    out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    let more = |shown: usize, all: u64| all.saturating_sub(shown as u64);
    for p in &r.problems {
        writeln!(out, "{}", problem_line(p))?;
    }
    match more(r.problems.len(), r.problem_count) {
        0 => {}
        n => writeln!(out, "and {n} more")?,
    }
    for c in &r.waiting {
        writeln!(out, "not checked, waits to be built: indexes of {c}")?;
    }
    match more(r.waiting.len(), r.waiting_count) {
        0 => {}
        n => writeln!(out, "and those of {n} more collections")?,
    }
    #[allow(clippy::cast_precision_loss)] // Shown to one decimal.
    let seconds = r.elapsed_micros as f64 / 1e6;
    let found = match r.problem_count {
        0 => "no problems".to_owned(),
        n => format!("{n} problem{}", plural(n)),
    };
    writeln!(
        out,
        "checked {database}: {} document{}, {} index entries in {seconds:.1} s: {found}",
        r.documents,
        plural(r.documents),
        r.entries,
    )
}

/// One problem a check found: where, and what.
fn problem_line(p: &v1::IndexProblem) -> String {
    let index = match p.kind() {
        v1::CheckedIndex::Document => "document".to_owned(),
        v1::CheckedIndex::Paths => "path index".to_owned(),
        v1::CheckedIndex::Values => "value index".to_owned(),
        v1::CheckedIndex::Range => format!("range index {}", p.index),
        v1::CheckedIndex::FullText => format!("full-text index {}", p.index),
        v1::CheckedIndex::Unspecified => "index".to_owned(),
    };
    let place = match (p.collection.as_str(), p.document.as_str()) {
        ("", "") => String::new(),
        (c, "") => format!(", {c}"),
        (c, d) => format!(", {c}/{d}"),
    };
    // A document that cannot be read has no entries to count.
    let counts = if p.kind() == v1::CheckedIndex::Document {
        String::new()
    } else if p.expected == p.stored {
        format!(": its {} entries are not all right", p.stored)
    } else {
        format!(": {} entries stored, {} expected", p.stored, p.expected)
    };
    let detail = match p.detail.as_str() {
        "" => String::new(),
        d => format!(": {d}"),
    };
    format!("{index}{place}{counts}{detail}")
}

/// Runs `urdr import`; returns the process exit code: 0 if everything was
/// imported, 1 if some files or folders failed, 2 if the import could
/// not run.
pub fn import_main(args: &ImportArgs) -> i32 {
    let run = || -> Result<i32, ClientError> {
        let (runtime, mut client) = args.connect.connect("urdr-import")?;
        let report = runtime.block_on(client.import_with(
            &args.source,
            &args.database,
            &args.collection,
            args.options(),
        ))?;
        print_report(&report, &mut std::io::stdout())?;
        if let Some(r) = &report.compacted {
            print_compacted(&args.database, r, &mut std::io::stdout())?;
        }
        for (path, e) in &report.failed {
            eprintln!("urdr import: {}: {e}", path.display());
        }
        // Point at --all when it would have stored some of the skipped
        // files, not for symbolic links or eXist-db descriptors alone.
        let would_store = |p: &std::path::Path| {
            std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
                && urdr_client::import_kind_with(p, ImportFiles::All)
                    != urdr_client::ImportKind::Skip
                && !urdr_client::is_exist_contents(p)
        };
        if !args.all && report.skipped.iter().any(|p| would_store(p)) {
            eprintln!(
                "urdr import: other files, such as images and PDFs, were skipped; \
                 --all stores them as binary resources"
            );
        }
        let _ = runtime.block_on(client.close());
        Ok(i32::from(!report.failed.is_empty()))
    };
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("urdr import: {e}");
            2
        }
    }
}

/// One line on what an import did.
pub(crate) fn print_report(
    report: &ImportReport,
    out: &mut dyn std::io::Write,
) -> std::io::Result<()> {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    writeln!(
        out,
        "stored {}, created {}, skipped {}, {} failed{}{}",
        plural(report.stored, "document", "documents"),
        plural(report.collections, "collection", "collections"),
        plural(report.skipped.len(), "file", "files"),
        report.failed.len(),
        if report.indexes > 0 {
            format!(", declared {}", plural(report.indexes, "index", "indexes"))
        } else {
            String::new()
        },
        if report.build_left_to_server {
            ", value index built by the server once the database is idle"
        } else if report.bulk {
            ", value index built at the end"
        } else {
            ""
        }
    )
}

/// Runs statements in order and stops at the first error; returns the
/// exit code.
pub(crate) fn run_script(
    shell: &mut Shell,
    statements: &[String],
    out: &mut dyn std::io::Write,
) -> i32 {
    for statement in statements {
        match shell.run(statement, out) {
            Ok(Next::Continue) => {}
            Ok(Next::Quit) => break,
            Err(e) => {
                let _ = out.flush();
                eprintln!("{}", describe(&e, statement));
                return 1;
            }
        }
    }
    let _ = out.flush();
    0
}

/// An error for people: the code, the message and, for query errors, the
/// line and column.
pub(crate) fn describe(e: &ClientError, statement: &str) -> String {
    match e {
        ClientError::Server(s) => {
            let at = match s.span {
                Some((line, col, ..)) if !statement.starts_with('\\') => {
                    format!(" (line {line}, column {col})")
                }
                _ => String::new(),
            };
            format!("{}{at}: {}", s.code, s.message)
        }
        other => other.to_string(),
    }
}

fn password(user: &str) -> Result<String, ClientError> {
    if let Ok(p) = std::env::var(PASSWORD_ENV) {
        return Ok(p);
    }
    if !std::io::stdin().is_terminal() && !std::io::stderr().is_terminal() {
        return Err(ClientError::Config(format!(
            "no password: set {PASSWORD_ENV} or run in a terminal"
        )));
    }
    rpassword::prompt_password(format!("Password for {user}: ")).map_err(ClientError::from)
}
