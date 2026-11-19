//! The `urdr` server binary.
#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use urdr_engine::Engine;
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
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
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
        } => {
            let loaded = datadir::load(&data_dir)?;
            let cert = cert.unwrap_or_else(|| datadir::certificate_file(&data_dir));
            let key = key.unwrap_or_else(|| datadir::key_file(&data_dir));
            let tls = tls::server_config(&cert, &key)?;
            let shared = Shared {
                backend: std::sync::Arc::new(Engine::open(
                    datadir::databases_dir(&data_dir),
                    loaded.users.clone(),
                )?),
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
                tokio::select! {
                    () = server.run() => {}
                    _ = tokio::signal::ctrl_c() => println!("shutting down"),
                }
                Ok::<(), Box<dyn std::error::Error>>(())
            })
        }
    }
}
