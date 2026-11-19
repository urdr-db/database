//! The `urdr` server binary.
#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use urdr_engine::{Engine, Sandbox, SandboxConfig};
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
    },
    /// Connect to a server and run queries and commands.
    ///
    /// The password comes from URDR_PASSWORD or is asked for. With -c, -f
    /// or input that is not a terminal, the statements run once and the
    /// shell exits with 1 at the first error.
    Shell(urdr_shell::ShellArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Command::Shell(args) = &cli.command {
        return ExitCode::from(u8::try_from(urdr_shell::main(args)).unwrap_or(2));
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
                        .with_sandbox(sandbox),
                ),
                users: loaded.users,
                login_secret: loaded.login_secret,
                limits: Limits::default(),
            };
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(async {
                let server = Server::bind(listen, tls, shared).await?;
                println!(
                    "urdr {} listening on {}",
                    env!("CARGO_PKG_VERSION"),
                    server.local_addr()?
                );
                eprintln!("sandbox: {sandbox_summary}");
                tokio::select! {
                    () = server.run() => {}
                    _ = tokio::signal::ctrl_c() => println!("shutting down"),
                }
                Ok::<(), Box<dyn std::error::Error>>(())
            })
        }
        Command::Shell(_) => Ok(()),
    }
}
