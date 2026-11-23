//! The real `urdr serve`, started as an administrator would start it,
//! against hostile clients (security report M2 and M3).
//!
//! The protocol tests build the server's [`urdr_server::Limits`]
//! themselves; this test checks that the binary's defaults reach them, and
//! that the caps hold at full size: 64 connections from one address, 512
//! in all, and the login back-off. Connections come from several loopback
//! addresses (`127.0.0.2`, `127.0.0.3`, ...), which Linux routes to the
//! loopback interface without setup.
//!
//! Linux only: other systems route only `127.0.0.1` by default, and the
//! test holds about 1,000 sockets in one process.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt as _;
use tokio::net::{TcpSocket, TcpStream};
use urdr_client::{Client, ClientError, ConnectOptions, Query};

const PASSWORD: &str = "correct horse battery";
const URDR: &str = env!("CARGO_BIN_EXE_urdr");

/// The defaults the server must start with.
const PER_ADDRESS: usize = 64;
const CONNECTIONS: usize = 512;

/// `urdr serve`, stopped when dropped.
struct Served {
    child: Child,
    addr: SocketAddr,
    ca: Vec<u8>,
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// `urdr init` and `urdr serve` with nothing but a listen address, as the
/// guide starts a server.
fn serve(dir: &Path) -> Served {
    let data = dir.join("data");
    let init = Command::new(URDR)
        .args(["init", "--data-dir"])
        .arg(&data)
        .arg("--self-signed")
        .env("URDR_ADMIN_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    assert!(init.status.success(), "urdr init: {init:?}");
    let addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
    let log = std::fs::File::create(dir.join("server.log")).unwrap();
    let child = Command::new(URDR)
        .args(["serve", "--data-dir"])
        .arg(&data)
        .args(["--listen", &addr.to_string()])
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let ca = std::fs::read(data.join("tls").join("server.crt")).unwrap();
    let served = Served { child, addr, ca };
    let start = Instant::now();
    while std::net::TcpStream::connect(addr).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the server did not start: {}",
            std::fs::read_to_string(dir.join("server.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    served
}

fn options(served: &Served, password: &str) -> ConnectOptions {
    let mut o = ConnectOptions::new(&served.addr.to_string(), "admin", password);
    o.server_name = "localhost".into();
    o.ca_pem = Some(served.ca.clone());
    o.timeout = Duration::from_secs(10);
    o
}

/// Logs in from `127.0.0.1` and runs a query.
async fn works(served: &Served) -> Result<(), ClientError> {
    let mut client = Client::connect(&options(served, PASSWORD)).await?;
    let result = client.query(&Query::new("1 + 1")).await?;
    assert_eq!(result.items[0].text(), "2");
    Ok(())
}

/// A TCP connection from `127.0.0.<host>`, which sends nothing.
async fn open_from(host: u8, to: SocketAddr) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket
        .bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(127, 0, 0, host),
            0,
        )))
        .unwrap();
    socket.connect(to).await.unwrap()
}

/// Whether the server closes `stream` straight away, without waiting for
/// a TLS handshake.
async fn closed_at_once(stream: &mut TcpStream) -> bool {
    let mut byte = [0u8; 1];
    match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte)).await {
        Ok(Ok(0) | Err(_)) => true,
        Ok(Ok(_)) | Err(_) => false,
    }
}

/// Resident memory of a process in MiB, from `/proc`.
fn resident_mib(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kib: u64 = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap();
    kib / 1024
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_real_server_holds_its_default_caps() {
    let dir = tempfile::tempdir().unwrap();
    let served = serve(dir.path());
    works(&served).await.unwrap();

    // The defaults reach the server, as its startup log says.
    let log = std::fs::read_to_string(dir.path().join("server.log")).unwrap();
    assert!(
        log.contains(
            "connection limits: 512 open, 64 per address, 64 requests each, \
             uploads 512 MiB each and 1 min between pieces"
        ),
        "{log}"
    );
    assert!(log.contains("time 5 min"), "{log}");

    // One address may hold 64 connections; the 65th is closed before TLS,
    // and everyone else is still served.
    let mut held = Vec::new();
    for _ in 0..PER_ADDRESS {
        held.push(open_from(2, served.addr).await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut extra = open_from(2, served.addr).await;
    assert!(
        closed_at_once(&mut extra).await,
        "connection 65 from one address was kept"
    );
    works(&served).await.unwrap();

    // 512 in all: fill up from more addresses, then a new address and the
    // honest client are both turned away.
    let mut host = 3;
    while held.len() < CONNECTIONS {
        for _ in 0..PER_ADDRESS.min(CONNECTIONS - held.len()) {
            held.push(open_from(host, served.addr).await);
        }
        host += 1;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut extra = open_from(host, served.addr).await;
    assert!(closed_at_once(&mut extra).await, "connection 513 was kept");
    assert!(works(&served).await.is_err(), "connection 513 was served");
    let memory = resident_mib(served.child.id());
    assert!(memory < 512, "512 idle connections take {memory} MiB");

    // Once they go, the server takes connections again.
    drop(held);
    tokio::time::sleep(Duration::from_millis(500)).await;
    works(&served).await.unwrap();

    // Guessing passwords: after five failures the address waits a second
    // before its next login, even with the right password.
    for _ in 0..5 {
        let e = Client::connect(&options(&served, "wrong password"))
            .await
            .unwrap_err();
        assert_eq!(e.code(), Some("urdr:AUTH0001"), "{e}");
    }
    let e = Client::connect(&options(&served, PASSWORD))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("urdr:AUTH0004"), "{e}");
    assert!(e.to_string().contains("try again in"), "{e}");
}
