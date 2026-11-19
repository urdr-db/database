//! The `urdr` server binary.
#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use urdr_engine::{Engine, QueryLimits, Sandbox, SandboxConfig};
use urdr_security::users::ADMIN_PASSWORD_ENV;
use urdr_server::datadir::{self, InitOptions};
use urdr_server::{Limits, Server, Shared, tls};

#[derive(Parser)]
#[command(name = "urdr", version, about = "The Urdr XML database server")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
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
    },
    /// Run the server.
    Serve {
        /// The data directory.
        #[arg(long, default_value = "urdr-data")]
        data_dir: PathBuf,
        /// Address to listen on.
        #[arg(long, default_value = "127.0.0.1:7878")]
        listen: SocketAddr,
        /// TLS certificate chain (PEM); defaults to <data-dir>/tls/server.crt.
        #[arg(long)]
        cert: Option<PathBuf>,
        /// TLS private key (PEM); defaults to <data-dir>/tls/server.key.
        #[arg(long)]
        key: Option<PathBuf>,
        /// A folder whose files queries may read and write, for users with
        /// the `files` grant (repeatable). Off by default; the data
        /// directory and TLS files are never reachable.
        #[arg(long = "allow-folder", value_name = "DIR")]
        allow_folders: Vec<PathBuf>,
        /// A host queries may connect to, for users with the `network`
        /// grant: `example.org`, `*.example.org`, optionally with `:PORT`
        /// (repeatable). Off by default.
        #[arg(long = "allow-host", value_name = "PATTERN")]
        allow_hosts: Vec<String>,
        /// A program queries may run, for users with the `processes` grant
        /// (repeatable). Off by default.
        #[arg(long = "allow-program", value_name = "PATH")]
        allow_programs: Vec<PathBuf>,
        /// Most memory one query may hold in items while it evaluates,
        /// counted roughly: bytes, or with KiB, MiB or GiB; 0 for no limit.
        /// Over it the query fails with urdr:LIMT0001.
        #[arg(long, value_name = "SIZE", default_value = "1GiB", value_parser = parse_size)]
        max_query_memory: u64,
        /// Most bytes of results one query may return: bytes, or with KiB,
        /// MiB or GiB; 0 for no limit. Over it the query fails with
        /// urdr:LIMT0002.
        #[arg(long, value_name = "SIZE", default_value = "256MiB", value_parser = parse_size)]
        max_result_size: u64,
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
    Import(urdr_shell::ImportArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Command::Shell(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::main(args)).unwrap_or(2));
    }
    if let Command::Import(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::import_main(args)).unwrap_or(2));
    }
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("urdr: {e}");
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
        } => {
            let options = InitOptions {
                admin_password: std::env::var(ADMIN_PASSWORD_ENV).ok(),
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
            listen,
            cert,
            key,
            allow_folders,
            allow_hosts,
            allow_programs,
            max_query_memory,
            max_result_size,
        } => {
            let loaded = datadir::load(&data_dir)?;
            let cert = cert.unwrap_or_else(|| datadir::certificate_file(&data_dir));
            let key = key.unwrap_or_else(|| datadir::key_file(&data_dir));
            let tls = tls::server_config(&cert, &key)?;
            // What queries may reach outside the database (invariant 15).
            let sandbox = Sandbox::new(
                &SandboxConfig {
                    folders: allow_folders,
                    hosts: allow_hosts,
                    programs: allow_programs,
                },
                &[&data_dir, &cert, &key],
            )?;
            let sandbox_summary = sandbox.to_string();
            let shared = Shared {
                backend: std::sync::Arc::new(
                    Engine::open(datadir::databases_dir(&data_dir), loaded.users.clone())?
                        .with_sandbox(sandbox)
                        .with_limits(QueryLimits {
                            memory: (max_query_memory > 0)
                                .then(|| usize::try_from(max_query_memory).unwrap_or(usize::MAX)),
                            result_size: (max_result_size > 0).then_some(max_result_size),
                        }),
                ),
                users: loaded.users,
                login_secret: loaded.login_secret,
                limits: Limits::default(),
            };
            // Queries run on the runtime's blocking threads. Their default
            // 2 MiB stack fits the deepest query the parser accepts only
            // in release builds; a stack overflow aborts the server.
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(urdr_server::QUERY_THREAD_STACK)
                .build()?;
            runtime.block_on(async {
                let server = Server::bind(listen, tls, shared).await?;
                println!(
                    "urdr {} listening on {}",
                    env!("CARGO_PKG_VERSION"),
                    server.local_addr()?
                );
                eprintln!("sandbox: {sandbox_summary}");
                eprintln!(
                    "query limits: memory {}, results {}",
                    shown(max_query_memory),
                    shown(max_result_size)
                );
                tokio::select! {
                    () = server.run() => {}
                    _ = tokio::signal::ctrl_c() => println!("shutting down"),
                }
                Ok::<(), Box<dyn std::error::Error>>(())
            })
        }
        Command::Shell(_) | Command::Import(_) => Ok(()),
    }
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

/// A size such as `1048576`, `512KiB`, `256MiB` or `1GiB`.
fn parse_size(text: &str) -> Result<u64, String> {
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

#[cfg(test)]
mod tests {
    use super::parse_size;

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
}
