//! The server against a Rust test client over real TLS: handshake, SCRAM
//! login with channel binding, resource requests, query streaming, errors.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use urdr_engine::{
    BackupInfo, CancelToken, CollectionIndexes, CompactReport, Engine, EngineError, Executed,
    FullTextSpec, Grant, IndexReport, ItemKind, KeyField, QueryRequest, Resource, ResourceInfo,
    SerializedItem, StoreMode, TransformOutput, TransformRequest, UserInfo, Version,
};
use urdr_protocol::v1;
use urdr_protocol::{DEFAULT_MAX_FRAME_SIZE, Frame, Message};
use urdr_security::access::AccessControl;
use urdr_security::sandbox::{Sandbox, SandboxConfig};
use urdr_security::scram::{
    ChannelBinding, ScramClient, ScramCredential, TLS_EXPORTER_LABEL, TLS_EXPORTER_LEN,
};
use urdr_server::backend::{
    BackupTransferAnswer, BackupTransferCommand, TxnHandle, UserCommand, run_user_command,
};
use urdr_server::{Backend, Limits, Server, Shared, tls};

const PASSWORD: &str = "correct horse battery";
const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

/// The real engine, plus a scripted query: `items N SIZE` returns N
/// string items of SIZE bytes each, slowly when SIZE is 0 (for cancel).
struct TestBackend(Engine);

impl Backend for TestBackend {
    fn create_database(&self, u: &str, n: &str) -> Result<(), EngineError> {
        self.0.create_database(u, n)
    }
    fn drop_database(&self, u: &str, n: &str) -> Result<(), EngineError> {
        self.0.drop_database(u, n)
    }
    fn create_collection(&self, u: &str, d: &str, p: &str) -> Result<(), EngineError> {
        self.0.create_collection(u, d, p)
    }
    fn drop_collection(&self, u: &str, d: &str, p: &str) -> Result<(), EngineError> {
        self.0.drop_collection(u, d, p)
    }
    fn store_document(
        &self,
        u: &str,
        d: &str,
        p: &str,
        m: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.0.store_document(u, d, p, m, data, expected)
    }
    fn validate(
        &self,
        u: &str,
        d: &str,
        p: &str,
        data: &[u8],
        schema: &str,
        http: bool,
    ) -> Result<urdr_engine::ValidationReport, EngineError> {
        self.0.validate(u, d, p, data, schema, http)
    }
    fn describe_schema(
        &self,
        u: &str,
        d: &str,
        p: &str,
        data: &[u8],
        schema: &str,
        http: bool,
    ) -> Result<urdr_engine::SchemaDescription, EngineError> {
        self.0.describe_schema(u, d, p, data, schema, http)
    }
    fn store_binary(
        &self,
        u: &str,
        d: &str,
        p: &str,
        m: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.0.store_binary(u, d, p, m, data, expected)
    }
    fn retrieve(&self, u: &str, d: &str, p: &str) -> Result<(Resource, Version), EngineError> {
        self.0.retrieve(u, d, p)
    }
    fn manage_schemas(
        &self,
        u: &str,
        command: urdr_server::backend::SchemaCommand,
    ) -> Result<(urdr_engine::SchemaSiteList, Vec<urdr_engine::CachedSchema>), EngineError> {
        self.0.manage_schemas(u, command)
    }
    fn manage_sandbox(
        &self,
        u: &str,
        command: urdr_server::backend::SandboxCommand,
    ) -> Result<urdr_engine::SandboxList, EngineError> {
        self.0.manage_sandbox(u, command)
    }
    fn manage_limits(
        &self,
        u: &str,
        command: urdr_server::backend::LimitsCommand,
    ) -> Result<urdr_engine::QueryCoresState, EngineError> {
        self.0.manage_limits(u, command)
    }
    fn delete_document(
        &self,
        u: &str,
        d: &str,
        p: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError> {
        self.0.delete_document(u, d, p, expected)
    }
    fn check_indexes(
        &self,
        u: &str,
        n: &str,
        cancel: &CancelToken,
    ) -> Result<IndexReport, EngineError> {
        self.0.check_indexes(u, n, cancel)
    }
    fn compact_database(&self, u: &str, n: &str) -> Result<CompactReport, EngineError> {
        self.0.compact_database(u, n)
    }
    fn create_fulltext_index(
        &self,
        u: &str,
        d: &str,
        c: &str,
        n: &str,
        spec: &FullTextSpec,
    ) -> Result<(), EngineError> {
        self.0.create_fulltext_index(u, d, c, n, spec)
    }
    fn drop_fulltext_index(&self, u: &str, d: &str, c: &str, n: &str) -> Result<(), EngineError> {
        self.0.drop_fulltext_index(u, d, c, n)
    }
    fn create_range_index(
        &self,
        u: &str,
        d: &str,
        c: &str,
        n: &str,
        target: &str,
        fields: Vec<KeyField>,
    ) -> Result<(), EngineError> {
        self.0.create_range_index(u, d, c, n, target, fields)
    }
    fn drop_range_index(&self, u: &str, d: &str, c: &str, n: &str) -> Result<(), EngineError> {
        self.0.drop_range_index(u, d, c, n)
    }
    fn set_collection_settings(
        &self,
        u: &str,
        d: &str,
        c: &str,
        value_index: Option<bool>,
    ) -> Result<(), EngineError> {
        self.0.set_collection_settings(u, d, c, value_index)
    }
    fn defer_value_index(&self, u: &str, d: &str, c: &str) -> Result<(), EngineError> {
        self.0.defer_value_index(u, d, c)
    }
    fn build_value_indexes(&self, u: &str, d: &str, c: &str) -> Result<(), EngineError> {
        self.0.build_value_indexes(u, d, c)
    }
    fn list_indexes(
        &self,
        u: &str,
        d: &str,
        c: &str,
    ) -> Result<Vec<CollectionIndexes>, EngineError> {
        self.0.list_indexes(u, d, c)
    }
    fn execute(
        &self,
        u: &str,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError> {
        let words: Vec<&str> = request.query.split(' ').collect();
        let ["items", n, size] = words[..] else {
            return self.0.execute(u, request, cancel);
        };
        let n: usize = n.parse().unwrap();
        let size: usize = size.parse().unwrap();
        let items = Box::new((0..n).map(move |i| {
            if size == 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(SerializedItem {
                kind: ItemKind::Atomic,
                type_name: Some("xs:string".into()),
                data: vec![b'a' + (i % 26) as u8; size],
            })
        }));
        Ok(Executed {
            items,
            documents_changed: 0,
        })
    }
    fn begin(&self, u: &str, d: &str) -> Result<Box<dyn TxnHandle>, EngineError> {
        self.0.begin(u, d)
    }
    fn manage_users(&self, u: &str, command: UserCommand) -> Result<(), EngineError> {
        run_user_command(&self.0.session(u), command)
    }
    fn list_databases(&self, u: &str) -> Result<Vec<String>, EngineError> {
        self.0.list_databases(u)
    }
    fn list_collection(
        &self,
        u: &str,
        d: &str,
        p: &str,
    ) -> Result<(Vec<String>, Vec<ResourceInfo>), EngineError> {
        self.0.list_collection(u, d, p)
    }
    fn list_users(&self, u: &str) -> Result<Vec<UserInfo>, EngineError> {
        self.0.list_users(u)
    }
    fn explain(&self, u: &str, r: &QueryRequest) -> Result<String, EngineError> {
        self.0.explain(u, r)
    }
    fn transform(
        &self,
        u: &str,
        r: &TransformRequest,
        cancel: &CancelToken,
        messages: &mut Vec<String>,
    ) -> Result<TransformOutput, EngineError> {
        self.0.transform(u, r, cancel, messages)
    }
    fn list_roles(&self, u: &str) -> Result<Vec<(String, Vec<Grant>)>, EngineError> {
        self.0.list_roles(u)
    }
    fn privileges(&self, u: &str) -> Result<(Vec<String>, Vec<Grant>), EngineError> {
        self.0.privileges(u)
    }
    fn backup_database(&self, u: &str, n: &str) -> Result<BackupInfo, EngineError> {
        self.0.backup_database(u, n)
    }
    fn list_backups(&self, u: &str, d: Option<&str>) -> Result<Vec<BackupInfo>, EngineError> {
        self.0.list_backups(u, d)
    }
    fn restore_database(&self, u: &str, d: &str, id: &str, n: &str) -> Result<(), EngineError> {
        self.0.restore_database(u, d, id, n)
    }
    fn delete_backup(&self, u: &str, d: &str, id: &str) -> Result<(), EngineError> {
        self.0.delete_backup(u, d, id)
    }
    fn transfer_backup(
        &self,
        u: &str,
        command: BackupTransferCommand,
    ) -> Result<BackupTransferAnswer, EngineError> {
        self.0.transfer_backup(u, command)
    }
}

struct TestServer {
    addr: SocketAddr,
    cert: CertificateDer<'static>,
    _dir: tempfile::TempDir,
}

async fn start() -> TestServer {
    start_with(Limits {
        chunk_size: 64 << 10,
        ..Limits::default()
    })
    .await
}

async fn start_with(limits: Limits) -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let (cert_pem, key_pem) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let cert_path = dir.path().join("c.pem");
    let key_path = dir.path().join("k.pem");
    std::fs::write(&cert_path, &cert_pem).unwrap();
    std::fs::write(&key_path, &key_pem).unwrap();
    let config = tls::server_config(&cert_path, &key_path).unwrap();
    let users = Arc::new(AccessControl::in_memory(
        ScramCredential::new(PASSWORD, 4096).unwrap(),
    ));
    // Administrators may open folders under `editions` (P1-21).
    std::fs::create_dir_all(dir.path().join("editions/letters")).unwrap();
    std::fs::create_dir_all(dir.path().join("db")).unwrap();
    let sandbox = Sandbox::new(
        &SandboxConfig {
            folder_roots: vec![dir.path().join("editions")],
            ..SandboxConfig::default()
        },
        &[&dir.path().join("db")],
    )
    .unwrap();
    let shared = Shared {
        backend: Arc::new(TestBackend(
            Engine::open(dir.path().join("db"), users.clone())
                .unwrap()
                .with_backups(dir.path().join("backups"))
                .unwrap()
                .with_sandbox(sandbox),
        )),
        users,
        login_secret: vec![1; 32],
        limits,
        http: None,
        tokens: Default::default(),
        logins: Default::default(),
        web: Default::default(),
        log: Default::default(),
    };
    let server = Server::bind("127.0.0.1:0".parse().unwrap(), config, shared)
        .await
        .unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.run());
    TestServer {
        addr,
        cert: CertificateDer::from_pem_slice(cert_pem.as_bytes()).unwrap(),
        _dir: dir,
    }
}

struct Client {
    stream: TlsStream<TcpStream>,
    buf: Vec<u8>,
    binding: Vec<u8>,
}

impl Client {
    async fn connect(server: &TestServer) -> Client {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(server.cert.clone()).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![tls::ALPN.to_vec()];
        let tcp = TcpStream::connect(server.addr).await.unwrap();
        let stream = TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        assert_eq!(stream.get_ref().1.alpn_protocol(), Some(tls::ALPN));
        let mut binding = [0u8; TLS_EXPORTER_LEN];
        stream
            .get_ref()
            .1
            .export_keying_material(&mut binding, TLS_EXPORTER_LABEL, Some(&[]))
            .unwrap();
        Client {
            stream,
            buf: Vec::new(),
            binding: binding.to_vec(),
        }
    }

    async fn send(&mut self, request_id: u32, message: Message) {
        let bytes = Frame::new(request_id, message)
            .to_bytes(DEFAULT_MAX_FRAME_SIZE)
            .unwrap();
        self.stream.write_all(&bytes).await.unwrap();
        // TLS may keep the end of a large frame buffered until a flush.
        self.stream.flush().await.unwrap();
    }

    /// The next frame, or `None` when the server closed the connection.
    async fn recv(&mut self) -> Option<Frame> {
        loop {
            if let Some((frame, used)) = Frame::decode(&self.buf, DEFAULT_MAX_FRAME_SIZE).unwrap() {
                self.buf.drain(..used);
                return Some(frame);
            }
            // On the heap: a 64 KiB array held across the await would make
            // every future that awaits a frame 64 KiB bigger.
            let mut chunk = vec![0u8; 65536];
            let read = tokio::time::timeout(Duration::from_secs(10), self.stream.read(&mut chunk))
                .await
                .expect("server answers within 10 s");
            match read {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
            }
        }
    }

    async fn hello(&mut self, max_frame_size: u32) -> v1::Welcome {
        self.hello_at(max_frame_size, 0).await
    }

    /// Says hello offering protocol 1.`minor`.
    async fn hello_at(&mut self, max_frame_size: u32, minor: u32) -> v1::Welcome {
        self.send(
            0,
            Message::Hello(v1::Hello {
                versions: vec![v1::ProtocolVersion { major: 1, minor }],
                client_name: "test".into(),
                client_version: "0".into(),
                max_frame_size,
            }),
        )
        .await;
        match self.recv().await.unwrap().message {
            Message::Welcome(w) => w,
            other => panic!("expected Welcome, got {other:?}"),
        }
    }

    /// Logs in; returns the server's answer to the last step.
    async fn login(&mut self, user: &str, password: &str, plus: bool) -> Message {
        let binding = if plus {
            ChannelBinding::TlsExporter(self.binding.clone())
        } else {
            ChannelBinding::None
        };
        let (scram, first) = ScramClient::start(user, password, binding).unwrap();
        self.send(
            0,
            Message::AuthStart(v1::AuthStart {
                mechanism: scram.mechanism().into(),
                initial_response: first,
            }),
        )
        .await;
        let Message::AuthChallenge(challenge) = self.recv().await.unwrap().message else {
            panic!("expected AuthChallenge");
        };
        let (verifier, last) = scram.respond(&challenge.data).unwrap();
        self.send(0, Message::AuthResponse(v1::AuthResponse { data: last }))
            .await;
        let answer = self.recv().await.unwrap().message;
        if let Message::Ready(ready) = &answer {
            verifier.verify(&ready.final_data).unwrap();
        }
        answer
    }

    async fn ready(server: &TestServer, max_frame_size: u32) -> Client {
        Client::ready_at(server, max_frame_size, 0).await
    }

    /// Like [`Client::ready`], at protocol 1.`minor`.
    async fn ready_at(server: &TestServer, max_frame_size: u32, minor: u32) -> Client {
        let mut c = Client::connect(server).await;
        c.hello_at(max_frame_size, minor).await;
        let answer = c.login("admin", PASSWORD, true).await;
        assert!(matches!(answer, Message::Ready(_)), "{answer:?}");
        c
    }

    /// Sends a request and returns its final frame (ResourceDone or Error).
    async fn request(&mut self, rid: u32, message: Message) -> Message {
        self.send(rid, message).await;
        let frame = self.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        frame.message
    }
}

fn error_code(message: &Message) -> String {
    match message {
        Message::Error(e) => format!("{}:{}", e.prefix, e.local_name),
        other => panic!("expected Error, got {other:?}"),
    }
}

#[tokio::test]
async fn login_with_channel_binding() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    let welcome = c.hello(0).await;
    assert_eq!(
        welcome.version,
        Some(v1::ProtocolVersion { major: 1, minor: 0 })
    );
    assert_eq!(
        welcome.auth_mechanisms,
        ["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256"]
    );
    let Message::Ready(ready) = c.login("admin", PASSWORD, true).await else {
        panic!("login failed");
    };
    assert_eq!(ready.user, "admin");
    assert_eq!(ready.session_id.len(), 16);
}

#[tokio::test]
async fn login_without_channel_binding() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    // A client that cannot bind (WebSocket) uses the plain mechanism and
    // says so with the `n` flag.
    assert!(matches!(
        c.login("admin", PASSWORD, false).await,
        Message::Ready(_)
    ));
}

#[tokio::test]
async fn wrong_password_and_unknown_user_fail_the_same_way() {
    let server = start().await;
    for (user, password) in [("admin", "wrong password"), ("nobody", PASSWORD)] {
        let mut c = Client::connect(&server).await;
        c.hello(0).await;
        let answer = c.login(user, password, true).await;
        assert_eq!(error_code(&answer), "urdr:AUTH0001");
        let Message::Error(e) = answer else {
            unreachable!()
        };
        assert!(e.fatal);
        assert_eq!(e.message, "authentication failed");
        let Message::Goodbye(g) = c.recv().await.unwrap().message else {
            panic!("expected Goodbye");
        };
        assert_eq!(g.reason(), v1::GoodbyeReason::Normal);
        assert!(c.recv().await.is_none(), "connection closed");
    }
}

#[tokio::test]
async fn no_common_version() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    c.send(
        0,
        Message::Hello(v1::Hello {
            versions: vec![v1::ProtocolVersion { major: 2, minor: 0 }],
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(
        error_code(&c.recv().await.unwrap().message),
        "urdr:PROT0001"
    );
}

#[tokio::test]
async fn queries_before_login_are_refused() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    c.send(1, Message::Execute(v1::Execute::default())).await;
    let frame = c.recv().await.unwrap();
    assert_eq!(error_code(&frame.message), "urdr:PROT0003");
    let Message::Goodbye(g) = c.recv().await.unwrap().message else {
        panic!("expected Goodbye");
    };
    assert_eq!(g.reason(), v1::GoodbyeReason::ProtocolError);
}

#[tokio::test]
async fn garbage_is_a_fatal_protocol_error() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    // Length 6, type 1 (Hello), a reserved flag set.
    c.stream
        .write_all(&[0, 0, 0, 6, 1, 0x80, 0, 0, 0, 0])
        .await
        .unwrap();
    c.stream.flush().await.unwrap();
    assert_eq!(
        error_code(&c.recv().await.unwrap().message),
        "urdr:PROT0003"
    );
}

#[tokio::test]
async fn store_and_retrieve_the_haller_fixture_in_pieces() {
    let server = start().await;
    // A 64 KiB client limit makes the server send the 170 KB document in
    // several pieces.
    let mut c = Client::ready(&server, 64 << 10).await;
    let fixture = std::fs::read(HALLER).unwrap();

    let done = c
        .request(
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "dict".into(),
            }),
        )
        .await;
    assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    let done = c
        .request(
            2,
            Message::CreateCollection(v1::CreateCollection {
                database: "dict".into(),
                path: "haller".into(),
            }),
        )
        .await;
    assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");

    // Upload in three pieces.
    let pieces: Vec<&[u8]> = fixture.chunks(fixture.len() / 3 + 1).collect();
    c.send(
        3,
        Message::StoreDocument(v1::StoreDocument {
            database: "dict".into(),
            path: "haller/haller1.xml".into(),
            mode: v1::StoreMode::Create as i32,
            data: pieces[0].to_vec(),
            continued: true,
            ..Default::default()
        }),
    )
    .await;
    for (i, piece) in pieces[1..].iter().enumerate() {
        c.send(
            3,
            Message::DocumentData(v1::DocumentData {
                data: piece.to_vec(),
                continued: i + 2 < pieces.len(),
            }),
        )
        .await;
    }
    let done = c.recv().await.unwrap();
    assert_eq!(done.request_id, 3);
    assert!(matches!(done.message, Message::ResourceDone(_)), "{done:?}");

    c.send(
        4,
        Message::RetrieveDocument(v1::RetrieveDocument {
            database: "dict".into(),
            path: "haller/haller1.xml".into(),
            transaction: 0,
        }),
    )
    .await;
    let mut fetched = Vec::new();
    let mut frames = 0;
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, 4);
        match frame.message {
            Message::DocumentData(d) => {
                assert!(d.data.len() <= 64 << 10);
                fetched.extend_from_slice(&d.data);
                frames += 1;
                if !d.continued {
                    break;
                }
            }
            other => panic!("expected DocumentData, got {other:?}"),
        }
    }
    assert!(frames >= 3, "{frames} pieces");
    // Invariant 21: the same document, markup choices included.
    let events = |xml: &[u8]| {
        urdr_xml_parse::parse_to_events(xml, urdr_xml_parse::ParseOptions::default()).unwrap()
    };
    assert_eq!(events(&fetched), events(&fixture), "round trip");
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));

    // Its indexes hold what it says.
    let checked = c
        .request(
            7,
            Message::CheckIndexes(v1::CheckIndexes {
                name: "dict".into(),
            }),
        )
        .await;
    let Message::IndexesChecked(report) = checked else {
        panic!("expected IndexesChecked, got {checked:?}");
    };
    assert_eq!(report.documents, 1);
    assert!(report.entries > 0, "{report:?}");
    assert_eq!((report.problem_count, report.waiting_count), (0, 0));

    // Compacting keeps the document.
    let compacted = c
        .request(
            5,
            Message::CompactDatabase(v1::CompactDatabase {
                name: "dict".into(),
            }),
        )
        .await;
    let Message::DatabaseCompacted(report) = compacted else {
        panic!("expected DatabaseCompacted, got {compacted:?}");
    };
    assert!(report.records > 0 && report.bytes_after > 0, "{report:?}");
    c.send(
        6,
        Message::RetrieveDocument(v1::RetrieveDocument {
            database: "dict".into(),
            path: "haller/haller1.xml".into(),
            transaction: 0,
        }),
    )
    .await;
    let mut again = Vec::new();
    loop {
        match c.recv().await.unwrap().message {
            Message::DocumentData(d) => again.extend_from_slice(&d.data),
            Message::ResourceDone(_) => break,
            other => panic!("expected DocumentData, got {other:?}"),
        }
    }
    assert_eq!(again, fetched);

    // Bulk import mode (decision `bulk-import`): defer the collection's
    // value index, then build it; a missing collection is an error.
    for (rid, message) in [
        (
            7,
            Message::DeferValueIndex(v1::DeferValueIndex {
                database: "dict".into(),
                collection: "haller".into(),
            }),
        ),
        (
            8,
            Message::BuildValueIndexes(v1::BuildValueIndexes {
                database: "dict".into(),
                collection: "haller".into(),
            }),
        ),
    ] {
        let answer = c.request(rid, message).await;
        assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    }
    let answer = c
        .request(
            9,
            Message::DeferValueIndex(v1::DeferValueIndex {
                database: "dict".into(),
                collection: "none".into(),
            }),
        )
        .await;
    let Message::Error(e) = answer else {
        panic!("expected Error, got {answer:?}");
    };
    assert_eq!(e.local_name, "RES0001", "{e:?}");
}

/// Backups over the wire (spec/protocol §4c): back up, list, restore under
/// a new name, delete.
#[tokio::test]
async fn backups_are_made_listed_restored_and_deleted() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    c.login("admin", PASSWORD, true).await;
    for (rid, m) in [
        (
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "dict".into(),
            }),
        ),
        (
            2,
            Message::CreateCollection(v1::CreateCollection {
                database: "dict".into(),
                path: "c".into(),
            }),
        ),
        (
            3,
            Message::StoreDocument(v1::StoreDocument {
                database: "dict".into(),
                path: "c/a.xml".into(),
                data: b"<a>before</a>".to_vec(),
                ..v1::StoreDocument::default()
            }),
        ),
    ] {
        let answer = c.request(rid, m).await;
        assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    }
    let answer = c
        .request(
            4,
            Message::BackupDatabase(v1::BackupDatabase {
                name: "dict".into(),
            }),
        )
        .await;
    let Message::DatabaseBackedUp(done) = answer else {
        panic!("expected DatabaseBackedUp, got {answer:?}");
    };
    let backup = done.backup.unwrap();
    assert_eq!(backup.database, "dict");
    assert!(backup.records > 0 && backup.bytes > 0 && backup.created_unix_millis > 0);

    c.send(5, Message::ListBackups(v1::ListBackups::default()))
        .await;
    let Message::BackupList(list) = c.recv().await.unwrap().message else {
        panic!("expected BackupList");
    };
    assert_eq!(list.backups, std::slice::from_ref(&backup));
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));

    let restore = |rid, name: &str| {
        (
            rid,
            Message::RestoreDatabase(v1::RestoreDatabase {
                database: "dict".into(),
                id: backup.id.clone(),
                name: name.into(),
            }),
        )
    };
    let (rid, m) = restore(6, "dict");
    assert_eq!(error_code(&c.request(rid, m).await), "urdr:RES0002");
    let (rid, m) = restore(7, "copy");
    let answer = c.request(rid, m).await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    c.send(
        8,
        Message::RetrieveDocument(v1::RetrieveDocument {
            database: "copy".into(),
            path: "c/a.xml".into(),
            transaction: 0,
        }),
    )
    .await;
    let Message::DocumentData(data) = c.recv().await.unwrap().message else {
        panic!("expected DocumentData");
    };
    assert_eq!(data.data, b"<a>before</a>");
    c.recv().await.unwrap();

    let delete = Message::DeleteBackup(v1::DeleteBackup {
        database: "dict".into(),
        id: backup.id.clone(),
    });
    let answer = c.request(9, delete.clone()).await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    assert_eq!(error_code(&c.request(10, delete).await), "urdr:RES0001");
}

/// Copying a backup over the wire (spec/protocol §4c, decision
/// `backup-transfer`): each step is one BackupTransfer, then ResourceDone;
/// a read never outgrows the client's frames; paths stay in the backup.
#[tokio::test]
async fn backups_are_copied_out_and_back_in() {
    let server = start().await;
    let mut c = Client::ready(&server, 64 * 1024).await;
    for (rid, m) in [
        (
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "dict".into(),
            }),
        ),
        (
            2,
            Message::CreateCollection(v1::CreateCollection {
                database: "dict".into(),
                path: "c".into(),
            }),
        ),
    ] {
        let answer = c.request(rid, m).await;
        assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    }
    for n in 0..40u32 {
        let body = format!("<d n=\"{n}\">{}</d>", "a few words ".repeat(400));
        let m = Message::StoreDocument(v1::StoreDocument {
            database: "dict".into(),
            path: format!("c/{n}.xml"),
            data: body.into_bytes(),
            ..v1::StoreDocument::default()
        });
        let answer = c.request(100 + n, m).await;
        assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    }
    let Message::DatabaseBackedUp(done) = c
        .request(
            3,
            Message::BackupDatabase(v1::BackupDatabase {
                name: "dict".into(),
            }),
        )
        .await
    else {
        panic!("expected DatabaseBackedUp");
    };
    let backup = done.backup.unwrap();

    let transfer = |action: v1::BackupTransferAction| v1::TransferBackup {
        action: action as i32,
        database: "dict".into(),
        id: backup.id.clone(),
        ..v1::TransferBackup::default()
    };
    async fn answer(
        c: &mut Client,
        rid: u32,
        m: v1::TransferBackup,
    ) -> Result<v1::BackupTransfer, String> {
        c.send(rid, Message::TransferBackup(m)).await;
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        let got = match frame.message {
            Message::BackupTransfer(t) => t,
            m => return Err(error_code(&m)),
        };
        let end = c.recv().await.unwrap();
        assert!(matches!(end.message, Message::ResourceDone(_)), "{end:?}");
        Ok(got)
    }

    let listed = answer(&mut c, 4, transfer(v1::BackupTransferAction::ListFiles))
        .await
        .unwrap();
    assert_eq!(
        listed.files.iter().map(|f| f.size).sum::<u64>(),
        backup.bytes
    );
    let biggest = listed.files.iter().max_by_key(|f| f.size).unwrap().clone();
    assert!(biggest.size > 64 * 1024, "{biggest:?}");

    // A read is cut to what fits in one of the client's frames.
    let mut read = transfer(v1::BackupTransferAction::Read);
    read.path.clone_from(&biggest.path);
    read.length = 1 << 20;
    let piece = answer(&mut c, 5, read.clone()).await.unwrap();
    assert!(
        !piece.data.is_empty() && piece.data.len() < 64 * 1024,
        "{}",
        piece.data.len()
    );

    // Paths that leave the backup are refused.
    for (rid, path) in [
        (6, "../../../etc/passwd"),
        (7, "database/../../x"),
        (8, "x"),
    ] {
        let mut bad = read.clone();
        bad.path = path.into();
        assert_eq!(
            answer(&mut c, rid, bad).await.unwrap_err(),
            "urdr:RES0003",
            "{path}"
        );
    }
    let mut none = transfer(v1::BackupTransferAction::Unspecified);
    none.path = "backup.json".into();
    assert_eq!(answer(&mut c, 9, none).await.unwrap_err(), "urdr:RES0003");

    // Copied into an upload, a piece at a time, it becomes a backup.
    let mut start = transfer(v1::BackupTransferAction::StartUpload);
    start.database = "copy".into();
    let upload = answer(&mut c, 10, start).await.unwrap().upload;
    assert_eq!(upload.len(), 32);
    let mut rid = 200;
    for f in &listed.files {
        let mut offset = 0;
        loop {
            let mut r = read.clone();
            r.path.clone_from(&f.path);
            r.offset = offset;
            rid += 1;
            let data = answer(&mut c, rid, r).await.unwrap().data;
            let mut w = transfer(v1::BackupTransferAction::Write);
            w.database = "copy".into();
            w.upload.clone_from(&upload);
            w.path.clone_from(&f.path);
            w.offset = offset;
            offset += data.len() as u64;
            let last = data.is_empty();
            w.data = data;
            rid += 1;
            assert_eq!(
                answer(&mut c, rid, w).await.unwrap(),
                v1::BackupTransfer::default()
            );
            if last || offset == f.size {
                break;
            }
        }
    }
    let mut finish = transfer(v1::BackupTransferAction::FinishUpload);
    finish.database = "copy".into();
    finish.upload.clone_from(&upload);
    finish.files.clone_from(&listed.files);
    let copied = answer(&mut c, 11, finish.clone())
        .await
        .unwrap()
        .backup
        .unwrap();
    assert_eq!(
        (copied.database.as_str(), copied.id.as_str(), copied.records),
        ("copy", backup.id.as_str(), backup.records)
    );
    // Finished, the upload is gone.
    assert_eq!(
        answer(&mut c, 12, finish).await.unwrap_err(),
        "urdr:RES0001"
    );
    let restore = Message::RestoreDatabase(v1::RestoreDatabase {
        database: "copy".into(),
        id: copied.id,
        name: "copy".into(),
    });
    let done = c.request(13, restore).await;
    assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
}

#[tokio::test]
async fn resource_errors_carry_codes() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    let missing = c
        .request(
            1,
            Message::RetrieveDocument(v1::RetrieveDocument {
                database: "nope".into(),
                path: "a/b.xml".into(),
                transaction: 0,
            }),
        )
        .await;
    assert_eq!(error_code(&missing), "urdr:RES0001");
    let missing = c
        .request(
            8,
            Message::CompactDatabase(v1::CompactDatabase {
                name: "nope".into(),
            }),
        )
        .await;
    assert_eq!(error_code(&missing), "urdr:RES0001");
    c.request(
        2,
        Message::CreateDatabase(v1::CreateDatabase { name: "d".into() }),
    )
    .await;
    let dup = c
        .request(
            3,
            Message::CreateDatabase(v1::CreateDatabase { name: "d".into() }),
        )
        .await;
    assert_eq!(error_code(&dup), "urdr:RES0002");
    let bad = c
        .request(
            4,
            Message::CreateCollection(v1::CreateCollection {
                database: "d".into(),
                path: "../x".into(),
            }),
        )
        .await;
    assert_eq!(error_code(&bad), "urdr:RES0003");
    c.request(
        5,
        Message::CreateCollection(v1::CreateCollection {
            database: "d".into(),
            path: "c".into(),
        }),
    )
    .await;
    let not_xml = c
        .request(
            6,
            Message::StoreDocument(v1::StoreDocument {
                database: "d".into(),
                path: "c/x.xml".into(),
                data: b"<a>".to_vec(),
                ..Default::default()
            }),
        )
        .await;
    assert_eq!(error_code(&not_xml), "urdr:DOC0001");
    // The connection is still usable after request errors.
    let ok = c
        .request(
            7,
            Message::StoreDocument(v1::StoreDocument {
                database: "d".into(),
                path: "c/x.xml".into(),
                data: b"<a/>".to_vec(),
                ..Default::default()
            }),
        )
        .await;
    assert!(matches!(ok, Message::ResourceDone(_)));
}

fn wire_credential(password: &str) -> v1::ScramCredential {
    let c = ScramCredential::new(password, 4096).unwrap();
    v1::ScramCredential {
        iterations: c.iterations(),
        salt: c.salt().to_vec(),
        stored_key: c.stored_key().to_vec(),
        server_key: c.server_key().to_vec(),
    }
}

fn read_on(database: &str) -> v1::PermissionGrant {
    v1::PermissionGrant {
        privilege: v1::Privilege::Read.into(),
        database: database.into(),
        collection: String::new(),
    }
}

#[tokio::test]
async fn users_roles_and_grants_over_the_wire() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let done = |m: Message| assert!(matches!(m, Message::ResourceDone(_)), "{m:?}");
    let ada = "ada's long password";
    done(
        admin
            .request(
                1,
                Message::CreateUser(v1::CreateUser {
                    name: "ada".into(),
                    credential: Some(wire_credential(ada)),
                }),
            )
            .await,
    );
    done(
        admin
            .request(
                2,
                Message::CreateRole(v1::CreateRole {
                    name: "readers".into(),
                }),
            )
            .await,
    );
    done(
        admin
            .request(
                3,
                Message::AddRole(v1::AddRole {
                    user: "ada".into(),
                    role: "readers".into(),
                }),
            )
            .await,
    );
    done(
        admin
            .request(
                4,
                Message::Grant(v1::Grant {
                    grant: Some(read_on("d")),
                    holder: Some(v1::grant::Holder::Role("readers".into())),
                }),
            )
            .await,
    );
    done(
        admin
            .request(
                5,
                Message::CreateDatabase(v1::CreateDatabase { name: "d".into() }),
            )
            .await,
    );

    // The new user logs in with the password the server never saw.
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    let answer = c.login("ada", ada, true).await;
    assert!(matches!(answer, Message::Ready(_)), "{answer:?}");
    let denied = c
        .request(
            1,
            Message::DropDatabase(v1::DropDatabase { name: "d".into() }),
        )
        .await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");
    let denied = c.request(2, Message::ListUsers(v1::ListUsers {})).await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");
    // Users change their own password.
    done(
        c.request(
            3,
            Message::SetCredential(v1::SetCredential {
                name: "ada".into(),
                credential: Some(wire_credential("a new long password")),
            }),
        )
        .await,
    );

    // Any user may ask for their own privileges: roles, and every grant
    // that applies, through roles too.
    c.send(4, Message::ShowPrivileges(v1::ShowPrivileges {}))
        .await;
    let Message::Privileges(mine) = c.recv().await.unwrap().message else {
        panic!("expected Privileges");
    };
    assert_eq!(mine.user, "ada");
    assert_eq!(mine.roles, ["readers"]);
    assert_eq!(mine.grants, [read_on("d")]);
    done(c.recv().await.unwrap().message);
    admin
        .send(11, Message::ShowPrivileges(v1::ShowPrivileges {}))
        .await;
    let Message::Privileges(theirs) = admin.recv().await.unwrap().message else {
        panic!("expected Privileges");
    };
    assert_eq!(
        (theirs.user.as_str(), theirs.roles.as_slice()),
        ("admin", ["admin".to_string()].as_slice())
    );
    done(admin.recv().await.unwrap().message);

    // Lists come as list frames, then ResourceDone.
    admin.send(6, Message::ListUsers(v1::ListUsers {})).await;
    let Message::UserList(list) = admin.recv().await.unwrap().message else {
        panic!("expected UserList");
    };
    let names: Vec<&str> = list.users.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["admin", "ada"]);
    assert_eq!(list.users[1].roles, ["readers"]);
    done(admin.recv().await.unwrap().message);
    admin.send(7, Message::ListRoles(v1::ListRoles {})).await;
    let Message::RoleList(list) = admin.recv().await.unwrap().message else {
        panic!("expected RoleList");
    };
    assert_eq!(list.roles[0].grants, [read_on("d")]);
    done(admin.recv().await.unwrap().message);

    // Malformed requests are refused without changing anything.
    let bad = admin
        .request(
            8,
            Message::Grant(v1::Grant {
                grant: Some(read_on("")),
                holder: Some(v1::grant::Holder::User("ada".into())),
            }),
        )
        .await;
    assert_eq!(error_code(&bad), "urdr:RES0003");
    let mut weak = wire_credential("whatever it is");
    weak.iterations = 1000;
    let bad = admin
        .request(
            9,
            Message::CreateUser(v1::CreateUser {
                name: "bob".into(),
                credential: Some(weak),
            }),
        )
        .await;
    assert_eq!(error_code(&bad), "urdr:RES0003");
    let bad = admin
        .request(
            10,
            Message::DropUser(v1::DropUser {
                name: "admin".into(),
            }),
        )
        .await;
    assert_eq!(error_code(&bad), "urdr:RES0003");
    done(
        admin
            .request(11, Message::DropUser(v1::DropUser { name: "ada".into() }))
            .await,
    );
}

/// Sends a listing request and gathers its `ResourceList` frames; any other
/// answer, such as an error, comes back as it is (boxed: `Message` is large).
async fn listing(
    c: &mut Client,
    rid: u32,
    message: Message,
) -> Result<v1::ResourceList, Box<Message>> {
    c.send(rid, message).await;
    let mut all = v1::ResourceList::default();
    loop {
        match c.recv().await.unwrap().message {
            Message::ResourceList(l) => {
                all.databases.extend(l.databases);
                all.collections.extend(l.collections);
                all.resources.extend(l.resources);
            }
            Message::ResourceDone(_) => return Ok(all),
            other => return Err(Box::new(other)),
        }
    }
}

fn list_collection(database: &str, path: &str) -> Message {
    list_collection_in(database, path, 0)
}

fn list_collection_in(database: &str, path: &str, transaction: u64) -> Message {
    Message::ListCollection(v1::ListCollection {
        database: database.into(),
        path: path.into(),
        transaction,
    })
}

#[tokio::test]
async fn listing_shows_only_what_a_user_may_read() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let done = |m: Message| assert!(matches!(m, Message::ResourceDone(_)), "{m:?}");
    let mut rid = 0;
    let mut next = || {
        rid += 1;
        rid
    };
    for name in ["d", "secret"] {
        let m = Message::CreateDatabase(v1::CreateDatabase { name: name.into() });
        done(admin.request(next(), m).await);
    }
    for path in ["b", "a", "a/x", "a/x/deep"] {
        let m = Message::CreateCollection(v1::CreateCollection {
            database: "d".into(),
            path: path.into(),
        });
        done(admin.request(next(), m).await);
    }
    for (path, data) in [("a/2.xml", "<e n='2'/>"), ("a/1.xml", "<e n='1'/>")] {
        let m = Message::StoreDocument(v1::StoreDocument {
            database: "d".into(),
            path: path.into(),
            mode: v1::StoreMode::Create as i32,
            data: data.as_bytes().to_vec(),
            continued: false,
            ..Default::default()
        });
        done(admin.request(next(), m).await);
    }
    let ada = "ada's long password";
    let m = Message::CreateUser(v1::CreateUser {
        name: "ada".into(),
        credential: Some(wire_credential(ada)),
    });
    done(admin.request(next(), m).await);
    let m = Message::Grant(v1::Grant {
        grant: Some(v1::PermissionGrant {
            privilege: v1::Privilege::Read.into(),
            database: "d".into(),
            collection: "a".into(),
        }),
        holder: Some(v1::grant::Holder::User("ada".into())),
    });
    done(admin.request(next(), m).await);

    // The administrator sees everything, in name order.
    let all = listing(
        &mut admin,
        next(),
        Message::ListDatabases(v1::ListDatabases {}),
    )
    .await
    .unwrap();
    assert_eq!(all.databases, ["d", "secret"]);
    let top = listing(&mut admin, next(), list_collection("d", ""))
        .await
        .unwrap();
    assert_eq!(top.collections, ["a", "b"]);
    assert!(top.resources.is_empty());
    let a = listing(&mut admin, next(), list_collection("d", "a"))
        .await
        .unwrap();
    assert_eq!(a.collections, ["a/x"]);
    let names: Vec<&str> = a.resources.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["1.xml", "2.xml"]);
    assert_eq!(a.resources[0].kind(), v1::ResourceKind::Xml);
    assert!(a.resources[0].size > 0);
    assert!(a.resources[0].created_unix_micros > 0);
    assert_eq!(
        a.resources[0].created_unix_micros,
        a.resources[0].changed_unix_micros
    );
    let missing = listing(&mut admin, next(), list_collection("d", "nope")).await;
    assert_eq!(error_code(&missing.unwrap_err()), "urdr:RES0001");

    // A reader of one collection sees that database and that collection
    // only, and learns nothing about the rest.
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    let mine = listing(&mut c, 1, Message::ListDatabases(v1::ListDatabases {}))
        .await
        .unwrap();
    assert_eq!(mine.databases, ["d"]);
    let top = listing(&mut c, 2, list_collection("d", "")).await.unwrap();
    assert_eq!(top.collections, ["a"]);
    let a = listing(&mut c, 3, list_collection("d", "a/x"))
        .await
        .unwrap();
    assert_eq!(a.collections, ["a/x/deep"]);
    for (rid, database, path) in [(4, "d", "b"), (5, "secret", ""), (6, "nothing", "")] {
        let denied = listing(&mut c, rid, list_collection(database, path)).await;
        assert_eq!(error_code(&denied.unwrap_err()), "urdr:PERM0001");
    }
}

/// Sends `ListIndexes` and gathers its `IndexList` frames; any other
/// answer comes back as it is.
async fn index_listing(
    c: &mut Client,
    rid: u32,
    database: &str,
    collection: &str,
) -> Result<Vec<v1::CollectionIndexes>, Box<Message>> {
    let m = Message::ListIndexes(v1::ListIndexes {
        database: database.into(),
        collection: collection.into(),
    });
    c.send(rid, m).await;
    let mut all = Vec::new();
    loop {
        match c.recv().await.unwrap().message {
            Message::IndexList(l) => all.extend(l.collections),
            Message::ResourceDone(_) => return Ok(all),
            other => return Err(Box::new(other)),
        }
    }
}

#[tokio::test]
async fn indexes_are_listed_as_declared() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let done = |m: Message| assert!(matches!(m, Message::ResourceDone(_)), "{m:?}");
    let m = Message::CreateDatabase(v1::CreateDatabase { name: "d".into() });
    done(admin.request(1, m).await);
    for (rid, path) in [(2, "a"), (3, "b")] {
        let m = Message::CreateCollection(v1::CreateCollection {
            database: "d".into(),
            path: path.into(),
        });
        done(admin.request(rid, m).await);
    }
    let m = Message::CreateFullTextIndex(v1::CreateFullTextIndex {
        database: "d".into(),
        collection: "a".into(),
        name: "entries".into(),
        units: vec!["//entry".into(), "//sense/example".into()],
        inline: vec!["seg".into()],
        skip: vec!["note".into()],
        language: "la".into(),
        no_latin_rules: true,
        lemmas: true,
        ..Default::default()
    });
    done(admin.request(4, m).await);
    let m = Message::DeferValueIndex(v1::DeferValueIndex {
        database: "d".into(),
        collection: "b".into(),
    });
    done(admin.request(5, m).await);

    let a = v1::CollectionIndexes {
        collection: "a".into(),
        value_index: true,
        value_index_deferred: false,
        full_text: vec![v1::FullTextIndexInfo {
            name: "entries".into(),
            units: vec!["//entry".into(), "//sense/example".into()],
            inline: vec!["seg".into()],
            replace_inline: false,
            skip: vec!["note".into()],
            language: "la".into(),
            no_latin_rules: true,
            lemmas: true,
        }],
        range: Vec::new(),
    };
    let b = v1::CollectionIndexes {
        collection: "b".into(),
        value_index: true,
        value_index_deferred: true,
        full_text: Vec::new(),
        range: Vec::new(),
    };
    let all = index_listing(&mut admin, 6, "d", "").await.unwrap();
    assert_eq!(all, [a.clone(), b]);
    let one = index_listing(&mut admin, 7, "d", "a").await.unwrap();
    assert_eq!(one, std::slice::from_ref(&a));
    let missing = index_listing(&mut admin, 8, "d", "nope").await;
    assert_eq!(error_code(&missing.unwrap_err()), "urdr:RES0001");

    // A reader of one collection sees its indexes only.
    let ada = "ada's long password";
    let m = Message::CreateUser(v1::CreateUser {
        name: "ada".into(),
        credential: Some(wire_credential(ada)),
    });
    done(admin.request(9, m).await);
    let m = Message::Grant(v1::Grant {
        grant: Some(v1::PermissionGrant {
            privilege: v1::Privilege::Read.into(),
            database: "d".into(),
            collection: "a".into(),
        }),
        holder: Some(v1::grant::Holder::User("ada".into())),
    });
    done(admin.request(10, m).await);
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    assert_eq!(index_listing(&mut c, 1, "d", "").await.unwrap(), [a]);
    let denied = index_listing(&mut c, 2, "d", "b").await;
    assert_eq!(error_code(&denied.unwrap_err()), "urdr:PERM0001");
}

fn key(expr: &str, ty: v1::RangeKeyType, collation: &str) -> v1::RangeKeyField {
    v1::RangeKeyField {
        expr: expr.into(),
        r#type: ty.into(),
        collation: collation.into(),
    }
}

/// Range indexes and the value index switch (decision `index-admin`):
/// declared, listed, used by queries, dropped, and refused without
/// `manage` on the collection.
#[tokio::test]
async fn range_indexes_and_collection_settings_are_managed() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let done = |m: Message| assert!(matches!(m, Message::ResourceDone(_)), "{m:?}");
    let m = Message::CreateDatabase(v1::CreateDatabase { name: "d".into() });
    done(admin.request(1, m).await);
    let m = Message::CreateCollection(v1::CreateCollection {
        database: "d".into(),
        path: "c".into(),
    });
    done(admin.request(2, m).await);
    let m = Message::StoreDocument(v1::StoreDocument {
        database: "d".into(),
        path: "c/1.xml".into(),
        mode: v1::StoreMode::Create.into(),
        data: br#"<r><entry date="1850-02-01"/><entry date="1870-01-01"/></r>"#.to_vec(),
        ..Default::default()
    });
    done(admin.request(3, m).await);

    let fields = vec![
        key("@date", v1::RangeKeyType::Date, ""),
        key(
            ".",
            v1::RangeKeyType::String,
            "http://www.w3.org/2013/collation/UCA?lang=cs",
        ),
    ];
    let create = |name: &str, target: &str, fields: Vec<v1::RangeKeyField>| {
        Message::CreateRangeIndex(v1::CreateRangeIndex {
            database: "d".into(),
            collection: "c".into(),
            name: name.into(),
            target: target.into(),
            fields,
        })
    };
    done(
        admin
            .request(4, create("dates", "//entry", fields.clone()))
            .await,
    );
    // A taken name, a bad target, no fields, no type, a collation on a
    // date field.
    let refused = [
        (create("dates", "//entry", fields.clone()), "urdr:RES0002"),
        (create("x", "//entry[1]", fields.clone()), "urdr:INDX0001"),
        (create("x", "//entry", Vec::new()), "urdr:INDX0001"),
        (
            create(
                "x",
                "//entry",
                vec![key("@date", v1::RangeKeyType::Unspecified, "")],
            ),
            "urdr:INDX0001",
        ),
        (
            create(
                "x",
                "//entry",
                vec![key("@date", v1::RangeKeyType::Date, "http://x")],
            ),
            "urdr:INDX0001",
        ),
    ];
    for (rid, (m, code)) in (5..).zip(refused) {
        assert_eq!(error_code(&admin.request(rid, m).await), code);
    }

    let plain = vec![key("@date", v1::RangeKeyType::String, "")];
    done(
        admin
            .request(19, create("plain", "//entry", plain.clone()))
            .await,
    );
    let listed = index_listing(&mut admin, 20, "d", "c").await.unwrap();
    let info = |name: &str, fields: &[v1::RangeKeyField]| v1::RangeIndexInfo {
        name: name.into(),
        target: "//entry".into(),
        fields: fields.to_vec(),
    };
    assert_eq!(
        listed[0].range,
        [info("dates", &fields), info("plain", &plain)]
    );
    let plan = admin
        .request(
            21,
            Message::Execute(v1::Execute {
                query: "//entry[@date = '1870-01-01']".into(),
                context_database: "d".into(),
                context_path: "c/1.xml".into(),
                explain: true,
                ..Default::default()
            }),
        )
        .await;
    let Message::ResultChunk(plan) = plan else {
        panic!("{plan:?}")
    };
    let plan = String::from_utf8(plan.items[0].data.clone()).unwrap();
    assert!(plan.contains("RangeScan"), "{plan}");
    assert!(matches!(
        admin.recv().await.unwrap().message,
        Message::ResultEnd(_)
    ));

    // The value index switch: off, then on again (built at once for an
    // administrator); nothing set changes nothing.
    let settings = |collection: &str, value_index: Option<bool>| {
        Message::SetCollectionSettings(v1::SetCollectionSettings {
            database: "d".into(),
            collection: collection.into(),
            value_index,
        })
    };
    done(admin.request(22, settings("c", Some(false))).await);
    let c = &index_listing(&mut admin, 23, "d", "c").await.unwrap()[0];
    assert!(!c.value_index && !c.value_index_deferred);
    done(admin.request(24, settings("c", None)).await);
    done(admin.request(25, settings("c", Some(true))).await);
    let c = &index_listing(&mut admin, 26, "d", "c").await.unwrap()[0];
    assert!(c.value_index && !c.value_index_deferred);
    let missing = admin.request(27, settings("nope", Some(true))).await;
    assert_eq!(error_code(&missing), "urdr:RES0001");

    // A writer may not; a collection manager may.
    let ada = "ada's long password";
    let m = Message::CreateUser(v1::CreateUser {
        name: "ada".into(),
        credential: Some(wire_credential(ada)),
    });
    done(admin.request(28, m).await);
    let grant = |privilege: v1::Privilege| {
        Message::Grant(v1::Grant {
            grant: Some(v1::PermissionGrant {
                privilege: privilege.into(),
                database: "d".into(),
                collection: "c".into(),
            }),
            holder: Some(v1::grant::Holder::User("ada".into())),
        })
    };
    done(admin.request(29, grant(v1::Privilege::Write)).await);
    let empty = admin.request(31, settings("nope", None)).await;
    assert_eq!(error_code(&empty), "urdr:RES0001");
    let mut u = Client::connect(&server).await;
    u.hello(0).await;
    assert!(matches!(u.login("ada", ada, true).await, Message::Ready(_)));
    let drop = |name: &str| {
        Message::DropRangeIndex(v1::DropRangeIndex {
            database: "d".into(),
            collection: "c".into(),
            name: name.into(),
        })
    };
    for (rid, m) in [
        (1, drop("dates")),
        (2, create("y", "//entry", fields.clone())),
        (3, settings("c", Some(false))),
        (9, settings("c", None)),
    ] {
        assert_eq!(error_code(&u.request(rid, m).await), "urdr:PERM0001");
    }
    done(admin.request(30, grant(v1::Privilege::Manage)).await);
    done(u.request(4, settings("c", Some(false))).await);
    done(u.request(5, drop("dates")).await);
    done(u.request(8, drop("plain")).await);
    assert_eq!(
        error_code(&u.request(6, drop("dates")).await),
        "urdr:RES0001"
    );
    let c = &index_listing(&mut u, 7, "d", "c").await.unwrap()[0];
    assert!(c.range.is_empty() && !c.value_index, "{c:?}");
}

#[tokio::test]
async fn query_errors_carry_w3c_codes_and_spans() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    let answer = c
        .request(
            1,
            Message::Execute(v1::Execute {
                query: "1 +\n  ]".into(),
                ..Default::default()
            }),
        )
        .await;
    assert_eq!(error_code(&answer), "err:XPST0003");
    let Message::Error(e) = answer else {
        unreachable!()
    };
    assert!(!e.fatal);
    assert_eq!(e.namespace_uri, "http://www.w3.org/2005/xqt-errors");
    let span = e.span.expect("syntax errors have a span");
    assert!(
        span.start_line >= 1 && span.end_line >= span.start_line,
        "{span:?}"
    );

    // `//` needs a context document.
    let answer = c
        .request(
            2,
            Message::Execute(v1::Execute {
                query: "//lemma".into(),
                ..Default::default()
            }),
        )
        .await;
    assert_eq!(error_code(&answer), "err:XPDY0002");
}

/// A deeply nested query is refused with a syntax error; it must not
/// overflow the stack, which would abort the whole server. The runtime has
/// the threads the `urdr` binary gives its runtime: in a debug build the
/// default 2 MiB is too little for the deepest query the parser accepts.
#[test]
fn deeply_nested_queries_are_refused_and_the_server_lives_on() {
    urdr_server::runtime()
        .unwrap()
        .block_on(deeply_nested_queries());
}

async fn deeply_nested_queries() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    for (id, (open, close)) in [("(", ")"), ("<a>{", "}</a>"), ("f(", ")")]
        .into_iter()
        .enumerate()
    {
        let answer = c
            .request(
                u32::try_from(id).unwrap() + 1,
                Message::Execute(v1::Execute {
                    query: format!("{}1{}", open.repeat(10_000), close.repeat(10_000)),
                    ..Default::default()
                }),
            )
            .await;
        assert_eq!(error_code(&answer), "err:XPST0003", "{open}");
    }
    let mut again = Client::ready(&server, 0).await;
    let answer = again
        .request(
            1,
            Message::Execute(v1::Execute {
                query: "((1))".into(),
                ..Default::default()
            }),
        )
        .await;
    assert!(matches!(answer, Message::ResultChunk(_)), "{answer:?}");
}

/// The server's threads say what stack they have, so the limit on nested
/// function calls is measured there, not counted. A function that calls
/// itself without end stops with `urdr:LIMT0002` before the stack runs
/// out, also where one level is large (a count of 200 such levels needs
/// more than the threads have in a debug build), and the server lives on.
/// And 201 levels run, one more than a thread gets that says nothing.
#[test]
fn nested_calls_are_measured_on_the_servers_threads() {
    urdr_server::runtime().unwrap().block_on(nested_calls());
}

async fn nested_calls() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    let endless = [
        "declare function local:f($n) { 1 + local:f($n + 1) }; local:f(1)",
        "declare function local:f($n) { <a>{ local:f($n + 1) }</a> }; local:f(1)",
        "declare function local:f($n) {
           map { 'a': [ local:f($n + 1) ] }?a?1 }; local:f(1)",
    ];
    for (id, query) in endless.into_iter().enumerate() {
        let answer = c
            .request(
                u32::try_from(id).unwrap() + 1,
                Message::Execute(v1::Execute {
                    query: query.into(),
                    ..Default::default()
                }),
            )
            .await;
        assert_eq!(error_code(&answer), "urdr:LIMT0002", "{query}");
    }
    let mut again = Client::ready(&server, 0).await;
    let answer = again
        .request(
            1,
            Message::Execute(v1::Execute {
                query: "declare function local:f($n) {
                          <a>{ if ($n = 0) then () else local:f($n - 1) }</a> };
                        count(local:f(201)/descendant-or-self::a)"
                    .into(),
                ..Default::default()
            }),
        )
        .await;
    let Message::ResultChunk(chunk) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(chunk.items[0].data, b"202");
}

#[tokio::test]
async fn results_stream_in_chunks_and_large_items_split() {
    let server = start().await;
    let mut c = Client::ready(&server, 64 << 10).await;
    // 3 items of 100 KB: each must be split to fit the 64 KiB limit.
    c.send(
        9,
        Message::Execute(v1::Execute {
            query: "items 3 100000".into(),
            ..Default::default()
        }),
    )
    .await;
    let mut items: Vec<Vec<u8>> = Vec::new();
    let mut open = false;
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, 9);
        match frame.message {
            Message::ResultChunk(chunk) => {
                for piece in chunk.items {
                    assert_eq!(piece.type_name, "xs:string");
                    if open {
                        items.last_mut().unwrap().extend_from_slice(&piece.data);
                    } else {
                        items.push(piece.data);
                    }
                    open = piece.continued;
                }
            }
            Message::ResultEnd(end) => {
                assert_eq!(end.item_count, 3);
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(!open);
    assert_eq!(items.len(), 3);
    for (i, item) in items.iter().enumerate() {
        assert_eq!(item.len(), 100_000);
        assert!(item.iter().all(|&b| b == b'a' + i as u8));
    }
}

#[tokio::test]
async fn requests_interleave_and_ids_are_checked() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    c.send(
        5,
        Message::Execute(v1::Execute {
            query: "items 50 0".into(),
            ..Default::default()
        }),
    )
    .await;
    // Same id while 5 is running.
    c.send(5, Message::Execute(v1::Execute::default())).await;
    // Id 0 is never valid for a request.
    c.send(0, Message::Execute(v1::Execute::default())).await;
    let mut codes = Vec::new();
    while codes.len() < 2 {
        let frame = c.recv().await.unwrap();
        if let Message::Error(e) = frame.message {
            codes.push((frame.request_id, e.local_name, e.fatal));
        }
    }
    assert_eq!(
        codes,
        [
            (5, "PROT0005".to_owned(), false),
            (0, "PROT0005".to_owned(), false)
        ]
    );
    // Cancel the slow query.
    c.send(5, Message::Cancel(v1::Cancel {})).await;
    loop {
        let frame = c.recv().await.unwrap();
        match frame.message {
            Message::ResultChunk(_) => {}
            Message::Error(e) => {
                assert_eq!(e.local_name, "CANC0001");
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    // Cancelling a finished request is ignored; the connection still works.
    c.send(5, Message::Cancel(v1::Cancel {})).await;
    let answer = c
        .request(
            6,
            Message::CreateDatabase(v1::CreateDatabase { name: "x".into() }),
        )
        .await;
    assert!(matches!(answer, Message::ResourceDone(_)));
}

#[tokio::test]
async fn goodbye_closes_the_connection() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    c.send(0, Message::Goodbye(v1::Goodbye::default())).await;
    assert!(c.recv().await.is_none());
}

#[tokio::test]
async fn slice_1_query_over_the_wire() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    let fixture = std::fs::read(HALLER).unwrap();
    for (rid, message) in [
        (
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "dict".into(),
            }),
        ),
        (
            2,
            Message::CreateCollection(v1::CreateCollection {
                database: "dict".into(),
                path: "haller".into(),
            }),
        ),
        (
            3,
            Message::StoreDocument(v1::StoreDocument {
                database: "dict".into(),
                path: "haller/haller1.xml".into(),
                data: fixture,
                ..Default::default()
            }),
        ),
    ] {
        let answer = c.request(rid, message).await;
        assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    }
    c.send(
        4,
        Message::Execute(v1::Execute {
            query: "//lemma[. = 'všemír']/ancestor::entry/@num".into(),
            output: Some(v1::OutputOptions {
                method: v1::OutputMethod::Json as i32,
                parameters: Vec::new(),
            }),
            context_database: "dict".into(),
            context_path: "haller/haller1.xml".into(),
            ..Default::default()
        }),
    )
    .await;
    let Message::ResultChunk(chunk) = c.recv().await.unwrap().message else {
        panic!("expected a result chunk");
    };
    assert_eq!(chunk.items.len(), 1);
    assert_eq!(chunk.items[0].kind(), v1::ItemKind::Attribute);
    assert_eq!(chunk.items[0].data, br#""1""#);
    let Message::ResultEnd(end) = c.recv().await.unwrap().message else {
        panic!("expected ResultEnd");
    };
    assert_eq!(end.item_count, 1);

    // The same search with the word as an external variable.
    let word = |w: &str| v1::ExternalVariable {
        namespace_uri: String::new(),
        local_name: "word".into(),
        value: Some(v1::Value {
            items: vec![v1::ValueItem {
                kind: Some(v1::value_item::Kind::String(w.into())),
            }],
        }),
    };
    let query = "declare variable $word as xs:string external;\n\
                 //lemma[. = $word]/ancestor::entry/@num";
    for (rid, w, expected) in [(5, "všemír", 1), (6, "'] | //entry | //lemma['", 0)] {
        c.send(
            rid,
            Message::Execute(v1::Execute {
                query: query.into(),
                variables: vec![word(w)],
                output: Some(v1::OutputOptions {
                    method: v1::OutputMethod::Json as i32,
                    parameters: Vec::new(),
                }),
                context_database: "dict".into(),
                context_path: "haller/haller1.xml".into(),
                ..Default::default()
            }),
        )
        .await;
        let mut items = Vec::new();
        loop {
            match c.recv().await.unwrap().message {
                Message::ResultChunk(chunk) => items.extend(chunk.items),
                Message::ResultEnd(end) => {
                    assert_eq!(end.item_count, expected);
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(items.len() as u64, expected);
    }

    // A time limit stops a long query; the connection carries on. The
    // query runs until it is stopped, however fast the machine and the
    // node store are: a count over a range too long to finish, which the
    // evaluator walks (`! .`), as in the engine's limit tests.
    let answer = c
        .request(
            7,
            Message::Execute(v1::Execute {
                query: "count((1 to 1000000000000000000) ! .)".into(),
                timeout_ms: 100,
                context_database: "dict".into(),
                context_path: "haller/haller1.xml".into(),
                ..Default::default()
            }),
        )
        .await;
    assert_eq!(error_code(&answer), "urdr:TIME0001");
    let Message::Error(e) = answer else {
        unreachable!()
    };
    assert!(!e.fatal);
    let answer = c
        .request(
            8,
            Message::Execute(v1::Execute {
                query: "1".into(),
                ..Default::default()
            }),
        )
        .await;
    assert!(matches!(answer, Message::ResultChunk(_)), "{answer:?}");

    // A request may ask for fewer threads than the server's number
    // (protocol 1.16), or for more, which it does not get: a loop long
    // enough to be handed to other threads gives the same items.
    let rows = "declare function local:r($s) { for $x in $s return <r n='{$x}'>{ sum(for $i in 1 to 40 return $i * $x) }</r> }; let $r := local:r(1 to 3000) return (count($r), string($r[3000]), every $i in 2 to 3000 satisfies $r[$i - 1] << $r[$i])";
    let mut answers = Vec::new();
    for (rid, cores) in [(9, 0), (10, 1), (11, 2), (12, 1000)] {
        c.send(
            rid,
            Message::Execute(v1::Execute {
                query: rows.into(),
                cores,
                ..Default::default()
            }),
        )
        .await;
        let mut items = Vec::new();
        loop {
            let frame = c.recv().await.unwrap();
            if frame.request_id != rid {
                // The end of the request before.
                continue;
            }
            match frame.message {
                Message::ResultChunk(chunk) => {
                    items.extend(chunk.items.into_iter().map(|i| i.data));
                }
                Message::ResultEnd(_) => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        answers.push(items);
    }
    assert_eq!(
        answers[0],
        [b"3000".to_vec(), b"2460000".to_vec(), b"true".to_vec()]
    );
    assert!(answers.iter().all(|a| a == &answers[0]), "{answers:?}");
}

/// Reads the whole server log as `reader`: its entries and `last_id`.
async fn read_log(
    reader: &mut Client,
    rid: u32,
    after: u64,
    limit: u32,
) -> (Vec<v1::ServerLogEntry>, u64) {
    reader
        .send(
            rid,
            Message::ReadServerLog(v1::ReadServerLog { after, limit }),
        )
        .await;
    let mut entries = Vec::new();
    let mut last = 0;
    loop {
        match reader.recv().await.unwrap().message {
            Message::ServerLog(log) => {
                entries.extend(log.entries);
                last = log.last_id;
            }
            Message::ResourceDone(_) => return (entries, last),
            other => panic!("expected ServerLog or ResourceDone, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn the_server_log_records_logins_and_requests() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let ada = "ada's long password";
    let created = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");
    // Even managing users is not enough to read the log.
    let granted = admin
        .request(
            2,
            Message::Grant(v1::Grant {
                grant: Some(v1::PermissionGrant {
                    privilege: v1::Privilege::ManageUsers.into(),
                    ..v1::PermissionGrant::default()
                }),
                holder: Some(v1::grant::Holder::User("ada".into())),
            }),
        )
        .await;
    assert!(matches!(granted, Message::ResourceDone(_)), "{granted:?}");

    // A wrong password, then a login and a failing request.
    let mut wrong = Client::connect(&server).await;
    wrong.hello(0).await;
    let refused = wrong.login("ada", "not the password", true).await;
    assert_eq!(error_code(&refused), "urdr:AUTH0001");
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    let Message::Ready(ready) = c.login("ada", ada, true).await else {
        panic!("expected Ready");
    };
    let denied = c
        .request(
            1,
            Message::DropDatabase(v1::DropDatabase { name: "d".into() }),
        )
        .await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");

    // Only administrators may read the log.
    let denied = c
        .request(2, Message::ReadServerLog(v1::ReadServerLog::default()))
        .await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");

    // A query, with its text and item count.
    admin
        .send(
            3,
            Message::Execute(v1::Execute {
                query: "1 to 3".into(),
                ..v1::Execute::default()
            }),
        )
        .await;
    while !matches!(admin.recv().await.unwrap().message, Message::ResultEnd(_)) {}

    let (entries, last) = read_log(&mut admin, 4, 0, 0).await;
    let kinds: Vec<_> = entries
        .iter()
        .map(|e| (e.request(), e.user.as_str(), e.outcome()))
        .collect();
    use v1::{FrameType as T, ServerLogOutcome as O};
    // A ReadServerLog that succeeds is not logged; ada's refused one is.
    assert_eq!(
        kinds,
        [
            (T::AuthStart, "admin", O::Ok),
            (T::CreateUser, "admin", O::Ok),
            (T::Grant, "admin", O::Ok),
            (T::AuthStart, "ada", O::Error),
            (T::AuthStart, "ada", O::Ok),
            (T::DropDatabase, "ada", O::Error),
            (T::ReadServerLog, "ada", O::Error),
            (T::Execute, "admin", O::Ok),
        ]
    );
    assert_eq!(last, entries.last().unwrap().id);
    assert_eq!(entries[1].detail, "user ada");
    assert_eq!(entries[2].detail, "manage-users to user ada");
    assert_eq!(entries[3].error.as_ref().unwrap().local_name, "AUTH0001");
    assert!(entries[3].session.is_empty());
    assert_eq!(entries[4].session, ready.session_id);
    assert_eq!(entries[4].detail, "SCRAM-SHA-256-PLUS");
    assert_eq!(entries[4].address, "127.0.0.1");
    assert_eq!(entries[5].database, "d");
    assert_eq!(entries[5].error.as_ref().unwrap().local_name, "PERM0001");
    assert_eq!((entries[7].query.as_str(), entries[7].items), ("1 to 3", 3));

    // `after` and `limit` give the newest entries, in id order.
    let (newest, _) = read_log(&mut admin, 5, 0, 2).await;
    assert_eq!(newest, entries[6..]);
    let (since, _) = read_log(&mut admin, 6, entries[5].id, 0).await;
    assert_eq!(since, entries[6..]);

    // A request still running when its connection closes is logged too.
    c.send(
        3,
        Message::Execute(v1::Execute {
            query: "items 500 0".into(),
            ..v1::Execute::default()
        }),
    )
    .await;
    // Its 500 items take 10 s: it is still running when the client leaves.
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(c);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (after, _) = read_log(&mut admin, 7, last, 0).await;
        if let Some(e) = after.iter().find(|e| e.request() == T::Execute) {
            assert_eq!(e.outcome(), O::Disconnected);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{after:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `Validate` checks a text against the schema its hints name, in pieces
/// like `StoreDocument`, and stores nothing (decision `validate-request`).
#[tokio::test]
async fn validate_checks_a_text_against_its_schema() {
    let server = start().await;
    let mut c = Client::ready(&server, 64 << 10).await;
    for (rid, m) in [
        (
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "archive".into(),
            }),
        ),
        (
            2,
            Message::CreateCollection(v1::CreateCollection {
                database: "archive".into(),
                path: "letters".into(),
            }),
        ),
        (
            3,
            Message::StoreDocument(v1::StoreDocument {
                database: "archive".into(),
                path: "letters/letters.xsd".into(),
                data: br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                    <xs:element name="letter"><xs:complexType>
                      <xs:attribute name="n" type="xs:positiveInteger"/>
                    </xs:complexType></xs:element></xs:schema>"#
                    .to_vec(),
                ..v1::StoreDocument::default()
            }),
        ),
    ] {
        let done = c.request(rid, m).await;
        assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    }

    let text = br#"<letter xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
        xsi:noNamespaceSchemaLocation="letters.xsd" n="0"/>"#;
    let (first, rest) = text.split_at(20);
    c.send(
        4,
        Message::Validate(v1::Validate {
            database: "archive".into(),
            path: "letters/new.xml".into(),
            data: first.to_vec(),
            continued: true,
            schema: String::new(),
            allow_http: false,
        }),
    )
    .await;
    c.send(
        4,
        Message::DocumentData(v1::DocumentData {
            data: rest.to_vec(),
            continued: false,
        }),
    )
    .await;
    let report = c.recv().await.unwrap();
    assert_eq!(report.request_id, 4);
    let Message::ValidationReport(r) = report.message else {
        panic!("expected ValidationReport, got {report:?}");
    };
    assert_eq!(r.status, v1::ValidationStatus::Invalid as i32);
    assert_eq!(r.schemas, ["/archive/letters/letters.xsd"]);
    assert_eq!(r.issues.len(), 1, "{r:?}");
    assert_eq!(r.issues[0].path, "/letter[1]/@n");
    // Protocol 1.7: the language of each issue and of the check.
    assert_eq!(r.issues[0].language(), v1::SchemaLanguage::Xsd);
    assert_eq!(r.issues[0].severity(), v1::ValidationSeverity::Error);
    assert_eq!(r.languages, [v1::SchemaLanguage::Xsd as i32]);
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));

    // Nothing was stored, and a text that is not well-formed is an error.
    let none = c
        .request(
            5,
            Message::RetrieveDocument(v1::RetrieveDocument {
                database: "archive".into(),
                path: "letters/new.xml".into(),
                transaction: 0,
            }),
        )
        .await;
    let Message::Error(e) = none else {
        panic!("expected Error, got {none:?}");
    };
    assert_eq!(e.local_name, "RES0001");
    let broken = c
        .request(
            6,
            Message::Validate(v1::Validate {
                database: "archive".into(),
                path: "letters/new.xml".into(),
                data: b"<letter>".to_vec(),
                ..v1::Validate::default()
            }),
        )
        .await;
    let Message::Error(e) = broken else {
        panic!("expected Error, got {broken:?}");
    };
    assert_eq!(e.local_name, "DOC0001");
}

/// `DescribeSchema` answers the schema a text names as an outline, split
/// over frames under the client's limit (decision `describe-schema`).
#[tokio::test]
async fn describe_schema_outlines_the_schema_a_text_names() {
    let server = start().await;
    // The smallest frame limit, so a long outline arrives in several frames.
    let mut c = Client::ready(&server, 64 << 10).await;
    let mut schema = String::from(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="root"><xs:complexType><xs:choice maxOccurs="unbounded">"#,
    );
    for i in 0..3000 {
        schema.push_str(&format!(
            r#"<xs:element name="an-item-with-a-long-name-{i:04}" type="xs:string"/>"#
        ));
    }
    schema.push_str("</xs:choice></xs:complexType></xs:element></xs:schema>");
    for (rid, m) in [
        (
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "archive".into(),
            }),
        ),
        (
            2,
            Message::CreateCollection(v1::CreateCollection {
                database: "archive".into(),
                path: "letters".into(),
            }),
        ),
    ] {
        let done = c.request(rid, m).await;
        assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    }
    // The schema is bigger than a frame, so it goes in pieces.
    let bytes = schema.into_bytes();
    let (first, rest) = bytes.split_at(30_000);
    c.send(
        3,
        Message::StoreDocument(v1::StoreDocument {
            database: "archive".into(),
            path: "letters/items.xsd".into(),
            data: first.to_vec(),
            continued: true,
            ..v1::StoreDocument::default()
        }),
    )
    .await;
    for (i, piece) in rest.chunks(30_000).enumerate() {
        c.send(
            3,
            Message::DocumentData(v1::DocumentData {
                data: piece.to_vec(),
                continued: (i + 1) * 30_000 < rest.len(),
            }),
        )
        .await;
    }
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));

    let text = br#"<root xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
        xsi:noNamespaceSchemaLocation="items.xsd"/>"#;
    c.send(
        4,
        Message::DescribeSchema(v1::DescribeSchema {
            database: "archive".into(),
            path: "letters/new.xml".into(),
            data: text.to_vec(),
            ..v1::DescribeSchema::default()
        }),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let f = c.recv().await.unwrap();
        assert_eq!(f.request_id, 4);
        match f.message {
            Message::SchemaOutline(o) => frames.push(o),
            Message::ResourceDone(_) => break,
            other => panic!("expected SchemaOutline, got {other:?}"),
        }
    }
    assert!(frames.len() > 1, "a long outline is split");
    assert!(frames[0].found);
    assert_eq!(frames[0].schemas, ["/archive/letters/items.xsd"]);
    let elements: Vec<v1::OutlineElement> = frames.into_iter().flat_map(|f| f.elements).collect();
    assert_eq!(elements.len(), 3001);
    let root = elements
        .iter()
        .find(|e| e.name.as_ref().is_some_and(|n| n.local == "root"))
        .unwrap();
    assert!(root.top);
    // More children than fit in a frame: as many as fit, and the rest
    // allowed as any.
    assert!(
        root.children.len() > 100 && root.children.len() < 3000,
        "{}",
        root.children.len()
    );
    assert!(root.any_children);

    // A text that names no schema gets an empty outline that says why.
    let none = c
        .request(
            5,
            Message::DescribeSchema(v1::DescribeSchema {
                database: "archive".into(),
                path: "letters/new.xml".into(),
                data: b"<root/>".to_vec(),
                ..v1::DescribeSchema::default()
            }),
        )
        .await;
    let Message::SchemaOutline(o) = none else {
        panic!("expected SchemaOutline, got {none:?}");
    };
    assert!(!o.found);
    assert!(o.note.contains("names no schema"), "{}", o.note);
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));
}

#[tokio::test]
async fn stores_and_deletes_check_the_expected_version() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    let m = Message::CreateDatabase(v1::CreateDatabase { name: "d".into() });
    assert!(matches!(c.request(1, m).await, Message::ResourceDone(_)));
    let m = Message::CreateCollection(v1::CreateCollection {
        database: "d".into(),
        path: "a".into(),
    });
    assert!(matches!(c.request(2, m).await, Message::ResourceDone(_)));
    let store = |expected: &str, data: &str| {
        Message::StoreDocument(v1::StoreDocument {
            database: "d".into(),
            path: "a/1.xml".into(),
            data: data.as_bytes().to_vec(),
            expected_version: expected.into(),
            ..Default::default()
        })
    };
    let version = |m: Message| match m {
        Message::ResourceDone(d) => d.version,
        other => panic!("expected ResourceDone, got {other:?}"),
    };
    let first = version(c.request(3, store("", "<a/>")).await);
    assert!(!first.is_empty());
    let second = version(c.request(4, store(&first, "<b/>")).await);
    assert_ne!(second, first);
    let stale = c.request(5, store(&first, "<c/>")).await;
    assert_eq!(error_code(&stale), "urdr:RES0004");

    let delete = |expected: &str| {
        Message::DeleteDocument(v1::DeleteDocument {
            database: "d".into(),
            path: "a/1.xml".into(),
            expected_version: expected.into(),
            transaction: 0,
        })
    };
    assert_eq!(
        error_code(&c.request(6, delete(&first)).await),
        "urdr:RES0004"
    );
    let deleted = c.request(7, delete(&second)).await;
    assert!(matches!(deleted, Message::ResourceDone(_)), "{deleted:?}");
    // Other resource requests carry no version.
    let m = Message::DropCollection(v1::DropCollection {
        database: "d".into(),
        path: "a".into(),
    });
    assert_eq!(version(c.request(8, m).await), "");
}

/// Stores `text` at `path` of database `dict`, which must exist.
async fn store(c: &mut Client, rid: u32, path: &str, text: &str) {
    let done = c
        .request(
            rid,
            Message::StoreDocument(v1::StoreDocument {
                database: "dict".into(),
                path: path.into(),
                data: text.as_bytes().to_vec(),
                ..Default::default()
            }),
        )
        .await;
    assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
}

/// Sends a Transform and collects its outputs, joining pieces; returns
/// them with the final frame.
async fn transform(
    c: &mut Client,
    rid: u32,
    m: v1::Transform,
) -> (Vec<v1::TransformOutput>, Message) {
    c.send(rid, Message::Transform(m)).await;
    let mut outputs: Vec<v1::TransformOutput> = Vec::new();
    let mut open = false;
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        match frame.message {
            Message::TransformOutput(o) => {
                if open {
                    let last = outputs.last_mut().unwrap();
                    assert!(o.href.is_empty() && o.method.is_empty(), "{o:?}");
                    last.data.extend(o.data);
                    last.continued = o.continued;
                } else {
                    outputs.push(o);
                }
                open = outputs.last().unwrap().continued;
            }
            other => {
                assert!(!open, "the last output was not finished");
                return (outputs, other);
            }
        }
    }
}

#[tokio::test]
async fn transform_runs_a_stored_stylesheet_and_returns_every_result() {
    let server = start().await;
    let mut c = Client::ready(&server, 0).await;
    let done = c
        .request(
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "dict".into(),
            }),
        )
        .await;
    assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    for (rid, coll) in [(2, "entries"), (3, "xsl")] {
        let done = c
            .request(
                rid,
                Message::CreateCollection(v1::CreateCollection {
                    database: "dict".into(),
                    path: coll.into(),
                }),
            )
            .await;
        assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    }
    store(
        &mut c,
        4,
        "entries/water.xml",
        "<entry><form>water</form></entry>",
    )
    .await;
    store(
        &mut c,
        5,
        "xsl/entry.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:param name="n" select="1"/>
             <xsl:output method="text"/>
             <xsl:template match="/">
               <xsl:value-of select="string-join(for $i in 1 to $n return string(entry/form))"/>
               <xsl:result-document href="page.html" method="html">
                 <p><xsl:value-of select="entry/form"/></p>
               </xsl:result-document>
             </xsl:template>
           </xsl:stylesheet>"#,
    )
    .await;

    // 20,000 repetitions make a 100 KB principal result, sent in pieces
    // of the server's 64 KiB chunk size.
    let (outputs, end) = transform(
        &mut c,
        6,
        v1::Transform {
            stylesheet_database: "dict".into(),
            stylesheet_path: "xsl/entry.xsl".into(),
            source_database: "dict".into(),
            source_path: "entries/water.xml".into(),
            parameters: vec![v1::ExternalVariable {
                local_name: "n".into(),
                value: Some(v1::Value {
                    items: vec![v1::ValueItem {
                        kind: Some(v1::value_item::Kind::Integer(20_000)),
                    }],
                }),
                ..Default::default()
            }],
            ..Default::default()
        },
    )
    .await;
    let Message::ResultEnd(end) = end else {
        panic!("expected ResultEnd, got {end:?}");
    };
    assert_eq!(end.item_count, 2);
    assert_eq!(outputs.len(), 2);
    assert_eq!(outputs[0].href, "");
    assert_eq!(outputs[0].method, "text");
    assert_eq!(outputs[0].media_type, "text/plain");
    assert_eq!(outputs[0].data, "water".repeat(20_000).into_bytes());
    assert_eq!(outputs[1].href, "page.html");
    assert_eq!(outputs[1].method, "html");
    assert_eq!(
        String::from_utf8_lossy(&outputs[1].data).trim(),
        "<p>water</p>"
    );

    // A stylesheet sent with the request, and an XSLT error.
    let (_, end) = transform(
        &mut c,
        7,
        v1::Transform {
            stylesheet_database: "dict".into(),
            stylesheet_path: "xsl/draft.xsl".into(),
            stylesheet_text:
                br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                <xsl:param name="p" required="yes"/></xsl:stylesheet>"#
                    .to_vec(),
            source_text: b"<r/>".to_vec(),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(error_code(&end), "err:XTDE0050");
}

/// Sends a query, in transaction `txn` unless it is 0, and collects its
/// items as text; returns them and the documents changed, or the error
/// code.
async fn query_in(
    c: &mut Client,
    rid: u32,
    query: &str,
    txn: u64,
) -> Result<(Vec<String>, u64), String> {
    let m = Message::Execute(v1::Execute {
        query: query.into(),
        transaction: txn,
        ..Default::default()
    });
    c.send(rid, m).await;
    let mut items = Vec::new();
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        match frame.message {
            Message::ResultChunk(chunk) => items.extend(
                chunk
                    .items
                    .into_iter()
                    .map(|i| String::from_utf8(i.data).unwrap()),
            ),
            Message::ResultEnd(end) => return Ok((items, end.documents_changed)),
            other => return Err(error_code(&other)),
        }
    }
}

/// Begins a transaction on `database`; returns its id.
async fn begin(c: &mut Client, rid: u32, database: &str) -> u64 {
    let m = Message::Begin(v1::Begin {
        database: database.into(),
    });
    match c.request(rid, m).await {
        Message::TransactionBegun(b) => {
            assert_ne!(b.transaction, 0);
            b.transaction
        }
        other => panic!("expected TransactionBegun, got {other:?}"),
    }
}

fn store_in(database: &str, path: &str, text: &str, txn: u64) -> Message {
    Message::StoreDocument(v1::StoreDocument {
        database: database.into(),
        path: path.into(),
        data: text.as_bytes().to_vec(),
        transaction: txn,
        ..Default::default()
    })
}

fn retrieve_in(path: &str, txn: u64) -> Message {
    Message::RetrieveDocument(v1::RetrieveDocument {
        database: "dict".into(),
        path: path.into(),
        transaction: txn,
    })
}

fn delete_in(path: &str, txn: u64) -> Message {
    Message::DeleteDocument(v1::DeleteDocument {
        database: "dict".into(),
        path: path.into(),
        transaction: txn,
        ..Default::default()
    })
}

/// Retrieves `path` of `dict`, in `txn` unless it is 0: its text, or the
/// error code.
async fn fetch(c: &mut Client, rid: u32, path: &str, txn: u64) -> Result<String, String> {
    c.send(rid, retrieve_in(path, txn)).await;
    let mut data = Vec::new();
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        match frame.message {
            Message::DocumentData(d) => data.extend(d.data),
            Message::ResourceDone(_) => return Ok(String::from_utf8(data).unwrap()),
            other => return Err(error_code(&other)),
        }
    }
}

fn done(m: &Message) -> bool {
    matches!(m, Message::ResourceDone(_))
}

/// A connection with database `dict` and its collection `c` holding
/// `c/a.xml`.
async fn dict(server: &TestServer) -> Client {
    let mut c = Client::ready(server, 0).await;
    let m = Message::CreateDatabase(v1::CreateDatabase {
        name: "dict".into(),
    });
    assert!(done(&c.request(1, m).await));
    let m = Message::CreateCollection(v1::CreateCollection {
        database: "dict".into(),
        path: "c".into(),
    });
    assert!(done(&c.request(2, m).await));
    store(&mut c, 3, "c/a.xml", "<a/>").await;
    c
}

#[tokio::test]
async fn welcome_offers_protocol_1_6_and_update_queries() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    c.send(
        0,
        Message::Hello(v1::Hello {
            versions: vec![urdr_protocol::PROTOCOL_VERSION],
            ..Default::default()
        }),
    )
    .await;
    let Message::Welcome(w) = c.recv().await.unwrap().message else {
        panic!("expected Welcome");
    };
    assert_eq!(
        w.version,
        Some(v1::ProtocolVersion {
            major: 1,
            minor: 21
        })
    );
    assert!(
        w.languages.iter().any(|l| l == "XQUF30"),
        "{:?}",
        w.languages
    );
    // XQuery and XPath Full Text 3.0 (FT-06, invariant 12).
    assert!(
        w.languages.iter().any(|l| l == "XQFT30"),
        "{:?}",
        w.languages
    );
}

#[tokio::test]
async fn update_queries_report_the_documents_they_change() {
    let server = start().await;
    let mut c = dict(&server).await;
    let changed = query_in(
        &mut c,
        10,
        "insert node <b/> into doc('dict/c/a.xml')/a, \
         fn:put(<n/>, 'dict/c/new.xml')",
        0,
    )
    .await;
    assert_eq!(changed, Ok((vec![], 2)));
    assert_eq!(
        fetch(&mut c, 11, "c/a.xml", 0).await.unwrap(),
        "<a><b/></a>"
    );
    assert_eq!(
        query_in(&mut c, 12, "1 + 1", 0).await,
        Ok((vec!["2".into()], 0))
    );
}

#[tokio::test]
async fn a_transaction_sees_its_own_steps_and_commits_them_together() {
    let server = start().await;
    let mut c = dict(&server).await;
    let mut other = Client::ready(&server, 0).await;
    let t = begin(&mut c, 10, "dict").await;
    assert!(done(
        &c.request(11, store_in("dict", "c/b.xml", "<b/>", t)).await
    ));
    let edit = "insert node <x/> into doc('dict/c/a.xml')/a";
    assert_eq!(query_in(&mut c, 12, edit, t).await, Ok((vec![], 1)));
    // The transaction sees its own changes...
    assert_eq!(fetch(&mut c, 13, "c/b.xml", t).await.unwrap(), "<b/>");
    let count = "count(collection('dict/c')//x) + count(collection('dict/c')/b)";
    assert_eq!(
        query_in(&mut c, 14, count, t).await,
        Ok((vec!["2".into()], 0))
    );
    // ...and nobody else does until it commits.
    assert_eq!(
        fetch(&mut other, 15, "c/b.xml", 0).await,
        Err("urdr:RES0001".into())
    );
    assert_eq!(fetch(&mut c, 16, "c/a.xml", 0).await.unwrap(), "<a/>");
    let commit = c
        .request(17, Message::Commit(v1::Commit { transaction: t }))
        .await;
    assert!(done(&commit), "{commit:?}");
    assert_eq!(
        fetch(&mut other, 18, "c/a.xml", 0).await.unwrap(),
        "<a><x/></a>"
    );
    assert_eq!(fetch(&mut other, 19, "c/b.xml", 0).await.unwrap(), "<b/>");
    // It is over now.
    assert_eq!(
        fetch(&mut c, 20, "c/b.xml", t).await,
        Err("urdr:TXN0003".into())
    );
    let again = c
        .request(21, Message::Commit(v1::Commit { transaction: t }))
        .await;
    assert_eq!(error_code(&again), "urdr:TXN0003");
}

#[tokio::test]
async fn rollback_leaves_nothing_and_can_be_repeated() {
    let server = start().await;
    let mut c = dict(&server).await;
    let t = begin(&mut c, 10, "dict").await;
    assert!(done(&c.request(11, delete_in("c/a.xml", t)).await));
    assert!(done(
        &c.request(12, store_in("dict", "c/b.xml", "<b/>", t)).await
    ));
    assert_eq!(
        fetch(&mut c, 13, "c/a.xml", t).await,
        Err("urdr:RES0001".into())
    );
    let rollback = |id| Message::Rollback(v1::Rollback { transaction: id });
    assert!(done(&c.request(14, rollback(t)).await));
    assert_eq!(fetch(&mut c, 15, "c/a.xml", 0).await.unwrap(), "<a/>");
    assert_eq!(
        fetch(&mut c, 16, "c/b.xml", 0).await,
        Err("urdr:RES0001".into())
    );
    // Rolling back what is over, or was never begun, still succeeds.
    assert!(done(&c.request(17, rollback(t)).await));
    assert!(done(&c.request(18, rollback(999)).await));
}

#[tokio::test]
async fn the_second_writer_of_a_document_gets_a_write_conflict() {
    let server = start().await;
    let mut c = dict(&server).await;
    let mut d = Client::ready(&server, 0).await;
    let first = begin(&mut c, 10, "dict").await;
    let second = begin(&mut d, 10, "dict").await;
    assert!(done(
        &c.request(11, store_in("dict", "c/a.xml", "<one/>", first))
            .await
    ));
    let conflict = d
        .request(11, store_in("dict", "c/a.xml", "<two/>", second))
        .await;
    assert_eq!(error_code(&conflict), "urdr:TXN0001");
    // The failed write rolled the second transaction back.
    let after = d
        .request(12, store_in("dict", "c/z.xml", "<z/>", second))
        .await;
    assert_eq!(error_code(&after), "urdr:TXN0003");
    let commit = c
        .request(12, Message::Commit(v1::Commit { transaction: first }))
        .await;
    assert!(done(&commit), "{commit:?}");
    assert_eq!(fetch(&mut d, 13, "c/a.xml", 0).await.unwrap(), "<one/>");
}

#[tokio::test]
async fn a_failed_read_step_keeps_the_transaction_open() {
    let server = start().await;
    let mut c = dict(&server).await;
    let t = begin(&mut c, 10, "dict").await;
    assert!(done(
        &c.request(11, store_in("dict", "c/b.xml", "<b/>", t)).await
    ));
    assert_eq!(
        fetch(&mut c, 12, "c/missing.xml", t).await,
        Err("urdr:RES0001".into())
    );
    assert_eq!(
        query_in(&mut c, 13, "1 +", t).await,
        Err("err:XPST0003".into())
    );
    let commit = c
        .request(14, Message::Commit(v1::Commit { transaction: t }))
        .await;
    assert!(done(&commit), "{commit:?}");
    assert_eq!(fetch(&mut c, 15, "c/b.xml", 0).await.unwrap(), "<b/>");
}

#[tokio::test]
async fn a_transaction_stays_on_its_database_and_its_connection() {
    let server = start().await;
    let mut c = dict(&server).await;
    let m = Message::CreateDatabase(v1::CreateDatabase {
        name: "other".into(),
    });
    assert!(done(&c.request(4, m).await));
    let missing = c
        .request(
            5,
            Message::Begin(v1::Begin {
                database: "nope".into(),
            }),
        )
        .await;
    assert_eq!(error_code(&missing), "urdr:RES0001");
    let t = begin(&mut c, 10, "dict").await;
    let elsewhere = c.request(11, store_in("other", "x.xml", "<x/>", t)).await;
    assert_eq!(error_code(&elsewhere), "urdr:TXN0002");
    let m = Message::CreateCollection(v1::CreateCollection {
        database: "other".into(),
        path: "o".into(),
    });
    assert!(done(&c.request(6, m).await));
    let put = "fn:put(<x/>, 'other/o/x.xml')";
    assert_eq!(
        query_in(&mut c, 12, put, t).await,
        Err("urdr:TXN0002".into())
    );
    // Neither ended the transaction.
    assert!(done(
        &c.request(13, store_in("dict", "c/b.xml", "<b/>", t)).await
    ));
    // Another connection cannot use it.
    let mut d = Client::ready(&server, 0).await;
    let stolen = d.request(1, store_in("dict", "c/c.xml", "<c/>", t)).await;
    assert_eq!(error_code(&stolen), "urdr:TXN0003");
    let stolen = d
        .request(2, Message::Commit(v1::Commit { transaction: t }))
        .await;
    assert_eq!(error_code(&stolen), "urdr:TXN0003");
    let commit = c
        .request(14, Message::Commit(v1::Commit { transaction: t }))
        .await;
    assert!(done(&commit), "{commit:?}");
}

#[tokio::test]
async fn steps_sent_without_waiting_run_in_order() {
    let server = start().await;
    let mut c = dict(&server).await;
    let t = begin(&mut c, 10, "dict").await;
    c.send(11, store_in("dict", "c/b.xml", "<b/>", t)).await;
    c.send(
        12,
        Message::Execute(v1::Execute {
            query: "insert node <x/> into doc('dict/c/b.xml')/b".into(),
            transaction: t,
            ..Default::default()
        }),
    )
    .await;
    c.send(13, delete_in("c/a.xml", t)).await;
    c.send(14, Message::Commit(v1::Commit { transaction: t }))
        .await;
    let mut answers = std::collections::BTreeMap::new();
    while answers.len() < 4 {
        let frame = c.recv().await.unwrap();
        answers.insert(frame.request_id, frame.message);
    }
    for (rid, answer) in &answers {
        assert!(
            matches!(answer, Message::ResourceDone(_) | Message::ResultEnd(_)),
            "{rid}: {answer:?}"
        );
    }
    assert_eq!(
        fetch(&mut c, 15, "c/b.xml", 0).await.unwrap(),
        "<b><x/></b>"
    );
    assert_eq!(
        fetch(&mut c, 16, "c/a.xml", 0).await,
        Err("urdr:RES0001".into())
    );
}

#[tokio::test]
async fn closing_the_connection_rolls_its_transactions_back() {
    let server = start().await;
    let mut c = dict(&server).await;
    let t = begin(&mut c, 10, "dict").await;
    assert!(done(
        &c.request(11, store_in("dict", "c/a.xml", "<gone/>", t))
            .await
    ));
    drop(c);
    // Once the rollback has run, the document is free to write again.
    let mut d = Client::ready(&server, 0).await;
    let mut rid = 1;
    loop {
        let answer = d
            .request(rid, store_in("dict", "c/a.xml", "<kept/>", 0))
            .await;
        if done(&answer) {
            break;
        }
        assert_eq!(error_code(&answer), "urdr:TXN0001");
        assert!(rid < 100, "the transaction was not rolled back");
        rid += 1;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(fetch(&mut d, 999, "c/a.xml", 0).await.unwrap(), "<kept/>");
}

#[tokio::test]
async fn administrators_read_the_metrics() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let ada = "ada's long password";
    let created = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");
    admin
        .send(
            2,
            Message::Execute(v1::Execute {
                query: "1 to 3".into(),
                ..v1::Execute::default()
            }),
        )
        .await;
    while !matches!(admin.recv().await.unwrap().message, Message::ResultEnd(_)) {}

    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    let denied = c
        .request(1, Message::ReadMetrics(v1::ReadMetrics::default()))
        .await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");

    admin
        .send(3, Message::ReadMetrics(v1::ReadMetrics::default()))
        .await;
    let Message::Metrics(m) = admin.recv().await.unwrap().message else {
        panic!("expected Metrics");
    };
    assert!(matches!(
        admin.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));
    assert_eq!(m.server_version, env!("CARGO_PKG_VERSION"));
    let execute = m
        .requests
        .iter()
        .find(|r| r.request() == v1::FrameType::Execute)
        .unwrap();
    assert_eq!(execute.ok, 1);
    assert_eq!(execute.buckets.iter().sum::<u64>(), 1);
    let logins = m
        .requests
        .iter()
        .find(|r| r.request() == v1::FrameType::AuthStart)
        .unwrap();
    assert_eq!(logins.ok, 2);
    // ada's refused ReadMetrics is counted; the admin's is still running.
    let read = m
        .requests
        .iter()
        .find(|r| r.request() == v1::FrameType::ReadMetrics)
        .unwrap();
    assert_eq!((read.ok, read.error), (0, 1));
    let ratatoskr = &m.connections[0];
    assert_eq!(ratatoskr.transport, "ratatoskr");
    assert_eq!(ratatoskr.open, 2);
}

#[tokio::test]
async fn administrators_edit_the_schema_sites() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let ada = "ada's long password";
    let created = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");
    let manage = |action: v1::SchemaAction, site: &str| {
        Message::ManageSchemas(v1::ManageSchemas {
            action: action as i32,
            site: site.into(),
            urls: Vec::new(),
        })
    };
    admin
        .send(2, manage(v1::SchemaAction::AddSite, "tei-c.org"))
        .await;
    let Message::SchemaState(state) = admin.recv().await.unwrap().message else {
        panic!("expected SchemaState");
    };
    assert!(matches!(
        admin.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));
    assert_eq!(state.added_sites, ["tei-c.org"]);
    assert!(state.copies.is_empty());
    let bad = admin
        .request(3, manage(v1::SchemaAction::AddSite, "a*b"))
        .await;
    assert_eq!(error_code(&bad), "urdr:RES0003");
    let none = admin
        .request(4, manage(v1::SchemaAction::Unspecified, ""))
        .await;
    assert_eq!(error_code(&none), "urdr:RES0003");

    // Anyone may list; only administrators change.
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    c.send(1, manage(v1::SchemaAction::List, "")).await;
    let Message::SchemaState(seen) = c.recv().await.unwrap().message else {
        panic!("expected SchemaState");
    };
    assert_eq!(seen.added_sites, ["tei-c.org"]);
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::ResourceDone(_)
    ));
    let denied = c
        .request(2, manage(v1::SchemaAction::RemoveSite, "tei-c.org"))
        .await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");
    let denied = c.request(3, manage(v1::SchemaAction::Refresh, "")).await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");

    admin
        .send(5, manage(v1::SchemaAction::RemoveSite, "tei-c.org"))
        .await;
    let Message::SchemaState(state) = admin.recv().await.unwrap().message else {
        panic!("expected SchemaState");
    };
    assert!(state.added_sites.is_empty());
}

#[tokio::test]
async fn administrators_open_folders_and_hosts_to_queries() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let ada = "ada's long password";
    let created = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");
    let manage = |action: v1::SandboxAction, folder: &str, writable: bool, host: &str| {
        Message::ManageSandbox(v1::ManageSandbox {
            action: action as i32,
            folder: folder.into(),
            writable,
            host: host.into(),
        })
    };
    async fn state(c: &mut Client, rid: u32, m: Message) -> v1::SandboxState {
        c.send(rid, m).await;
        let frame = c.recv().await.unwrap();
        let Message::SandboxState(state) = frame.message else {
            panic!("expected SandboxState, got {:?}", frame.message);
        };
        assert!(matches!(
            c.recv().await.unwrap().message,
            Message::ResourceDone(_)
        ));
        state
    }
    let letters = server
        ._dir
        .path()
        .join("editions/letters")
        .canonicalize()
        .unwrap();
    let letters = letters.to_str().unwrap();
    let opened = state(
        &mut admin,
        2,
        manage(v1::SandboxAction::AddFolder, letters, true, ""),
    )
    .await;
    assert_eq!(opened.folder_roots.len(), 1);
    assert_eq!(
        opened.added_folders,
        [v1::OpenFolder {
            path: letters.into(),
            writable: true,
        }]
    );
    let opened = state(
        &mut admin,
        3,
        manage(v1::SandboxAction::AddHost, "", false, "*.TEI-C.org"),
    )
    .await;
    assert_eq!(opened.added_hosts, ["*.tei-c.org"]);

    // Outside every root, and the server's own folders, stay closed.
    let db = server._dir.path().join("db");
    let outside = admin
        .request(
            4,
            manage(
                v1::SandboxAction::AddFolder,
                db.to_str().unwrap(),
                false,
                "",
            ),
        )
        .await;
    assert_eq!(error_code(&outside), "urdr:RES0003");
    let none = admin
        .request(5, manage(v1::SandboxAction::Unspecified, "", false, ""))
        .await;
    assert_eq!(error_code(&none), "urdr:RES0003");

    // A user without the files and network grants sees neither; only
    // administrators change anything.
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    let seen = state(&mut c, 1, manage(v1::SandboxAction::List, "", false, "")).await;
    assert_eq!(seen, v1::SandboxState::default());
    let denied = c
        .request(
            2,
            manage(v1::SandboxAction::RemoveHost, "", false, "*.tei-c.org"),
        )
        .await;
    assert_eq!(error_code(&denied), "urdr:PERM0001");

    let closed = state(
        &mut admin,
        6,
        manage(v1::SandboxAction::RemoveFolder, letters, false, ""),
    )
    .await;
    assert!(closed.added_folders.is_empty());
    assert_eq!(closed.added_hosts, ["*.tei-c.org"]);
}

/// The most threads one query may use is read and set by administrators
/// (protocol 1.17, decision `kept-limits`).
#[tokio::test]
async fn administrators_set_the_threads_one_query_may_use() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let ada = "ada's long password";
    let created = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");
    let manage = |action: v1::LimitsAction, query_cores: u32| {
        Message::ManageLimits(v1::ManageLimits {
            action: action as i32,
            query_cores,
        })
    };
    async fn state(c: &mut Client, rid: u32, m: Message) -> v1::LimitsState {
        c.send(rid, m).await;
        let frame = c.recv().await.unwrap();
        let Message::LimitsState(state) = frame.message else {
            panic!("expected LimitsState, got {:?}", frame.message);
        };
        assert!(matches!(
            c.recv().await.unwrap().message,
            Message::ResourceDone(_)
        ));
        state
    }
    let default = u32::try_from(urdr_engine::QueryLimits::default().threads().unwrap().get());
    let default = default.unwrap();
    let first = state(&mut admin, 2, manage(v1::LimitsAction::List, 0)).await;
    assert_eq!(
        first,
        v1::LimitsState {
            query_cores: default,
            configured_query_cores: 0,
            kept_query_cores: 0,
            default_query_cores: default,
            most_query_cores: 64,
        }
    );
    let set = state(&mut admin, 3, manage(v1::LimitsAction::SetQueryCores, 2)).await;
    assert_eq!(
        set,
        v1::LimitsState {
            query_cores: 2,
            kept_query_cores: 2,
            ..first
        }
    );
    // A query started afterwards runs under it, with the same answer.
    admin
        .send(
            4,
            Message::Execute(v1::Execute {
                query: "sum(for $x in 1 to 2000 return count(<a>{$x}</a>/text()))".into(),
                ..Default::default()
            }),
        )
        .await;
    let Message::ResultChunk(chunk) = admin.recv().await.unwrap().message else {
        panic!("expected a result");
    };
    assert_eq!(chunk.items[0].data, b"2000");
    assert!(matches!(
        admin.recv().await.unwrap().message,
        Message::ResultEnd(_)
    ));

    // No number, no action, and more than the most are refused.
    for (rid, m) in [
        (5, manage(v1::LimitsAction::SetQueryCores, 0)),
        (6, manage(v1::LimitsAction::SetQueryCores, 65)),
        (7, manage(v1::LimitsAction::Unspecified, 3)),
        (
            8,
            Message::ManageLimits(v1::ManageLimits {
                action: 99,
                query_cores: 3,
            }),
        ),
    ] {
        let refused = admin.request(rid, m).await;
        assert_eq!(error_code(&refused), "urdr:RES0003", "request {rid}");
    }

    // Anyone else neither reads nor sets it.
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    for (rid, action) in [
        (1, v1::LimitsAction::List),
        (2, v1::LimitsAction::SetQueryCores),
        (3, v1::LimitsAction::ForgetQueryCores),
    ] {
        let denied = c.request(rid, manage(action, 1)).await;
        assert_eq!(error_code(&denied), "urdr:PERM0001", "{action:?}");
    }
    let still = state(&mut admin, 9, manage(v1::LimitsAction::List, 0)).await;
    assert_eq!(still, set);

    let forgotten = state(
        &mut admin,
        10,
        manage(v1::LimitsAction::ForgetQueryCores, 0),
    )
    .await;
    assert_eq!(forgotten, first);
}

/// Sends a RetrieveDocument and joins its pieces; returns them with the
/// final frame.
async fn retrieve_all(c: &mut Client, rid: u32, m: Message) -> (Vec<u8>, Message) {
    c.send(rid, m).await;
    let mut data = Vec::new();
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        match frame.message {
            Message::DocumentData(d) => data.extend_from_slice(&d.data),
            other => return (data, other),
        }
    }
}

fn store_binary(path: &str, data: &[u8], expected: &str, txn: u64) -> Message {
    Message::StoreDocument(v1::StoreDocument {
        database: "dict".into(),
        path: path.into(),
        data: data.to_vec(),
        expected_version: expected.into(),
        transaction: txn,
        kind: v1::ResourceKind::Binary as i32,
        ..Default::default()
    })
}

fn resource_done(m: Message) -> v1::ResourceDone {
    match m {
        Message::ResourceDone(d) => d,
        other => panic!("expected ResourceDone, got {other:?}"),
    }
}

#[tokio::test]
async fn binary_resources_are_stored_and_retrieved_byte_for_byte() {
    let server = start().await;
    // A 64 KiB client limit makes the server send the resource in pieces.
    let mut c = Client::ready_at(&server, 64 << 10, 6).await;
    let m = Message::CreateDatabase(v1::CreateDatabase {
        name: "dict".into(),
    });
    resource_done(c.request(1, m).await);
    let m = Message::CreateCollection(v1::CreateCollection {
        database: "dict".into(),
        path: "q".into(),
    });
    resource_done(c.request(2, m).await);

    // Bytes no XML parser would take, sent in pieces.
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let pieces: Vec<&[u8]> = data.chunks(data.len() / 3 + 1).collect();
    let mut first = store_binary("q/blob.bin", pieces[0], "", 0);
    if let Message::StoreDocument(s) = &mut first {
        s.continued = true;
    }
    c.send(3, first).await;
    for (i, piece) in pieces[1..].iter().enumerate() {
        let m = Message::DocumentData(v1::DocumentData {
            data: piece.to_vec(),
            continued: i + 2 < pieces.len(),
        });
        c.send(3, m).await;
    }
    let frame = c.recv().await.unwrap();
    assert_eq!(frame.request_id, 3);
    let stored = resource_done(frame.message).version;
    assert!(!stored.is_empty());

    let get = Message::RetrieveDocument(v1::RetrieveDocument {
        database: "dict".into(),
        path: "q/blob.bin".into(),
        transaction: 0,
    });
    let (got, end) = retrieve_all(&mut c, 4, get.clone()).await;
    assert!(got == data, "the bytes came back changed");
    let end = resource_done(end);
    assert_eq!(end.kind, v1::ResourceKind::Binary as i32);
    assert_eq!(end.version, stored);

    // The version check applies as for XML.
    let stale = c
        .request(5, store_binary("q/blob.bin", b"x", "nope", 0))
        .await;
    assert_eq!(error_code(&stale), "urdr:RES0004");
    let text = b"for $l in //lemma return string($l)";
    let second = resource_done(
        c.request(6, store_binary("q/blob.bin", text, &stored, 0))
            .await,
    )
    .version;
    assert_ne!(second, stored);

    // An XML document may replace it, and is retrieved as XML.
    let xml = Message::StoreDocument(v1::StoreDocument {
        database: "dict".into(),
        path: "q/blob.bin".into(),
        data: b"<a/>".to_vec(),
        expected_version: second,
        ..Default::default()
    });
    resource_done(c.request(7, xml).await);
    let (got, end) = retrieve_all(&mut c, 8, get.clone()).await;
    assert_eq!(got, b"<a/>");
    assert_eq!(resource_done(end).kind, v1::ResourceKind::Xml as i32);

    // In a transaction, the store is seen by the transaction at once and
    // by others after Commit.
    let txn = begin(&mut c, 9, "dict").await;
    resource_done(c.request(10, store_binary("q/t.xq", text, "", txn)).await);
    let m = Message::RetrieveDocument(v1::RetrieveDocument {
        database: "dict".into(),
        path: "q/t.xq".into(),
        transaction: txn,
    });
    let (got, end) = retrieve_all(&mut c, 11, m).await;
    assert_eq!(got, text);
    assert_eq!(resource_done(end).kind, v1::ResourceKind::Binary as i32);
    let outside = Message::RetrieveDocument(v1::RetrieveDocument {
        database: "dict".into(),
        path: "q/t.xq".into(),
        transaction: 0,
    });
    let (_, end) = retrieve_all(&mut c, 12, outside.clone()).await;
    assert_eq!(error_code(&end), "urdr:RES0001");
    let m = Message::Commit(v1::Commit { transaction: txn });
    resource_done(c.request(13, m).await);
    let (got, _) = retrieve_all(&mut c, 14, outside).await;
    assert_eq!(got, text);
}

#[tokio::test]
async fn before_1_6_binary_resources_are_neither_stored_nor_sent() {
    let server = start().await;
    let mut new = Client::ready_at(&server, 0, 6).await;
    let m = Message::CreateDatabase(v1::CreateDatabase {
        name: "dict".into(),
    });
    resource_done(new.request(1, m).await);
    let m = Message::CreateCollection(v1::CreateCollection {
        database: "dict".into(),
        path: "q".into(),
    });
    resource_done(new.request(2, m).await);
    resource_done(
        new.request(3, store_binary("q/a.xq", b"1 + 1", "", 0))
            .await,
    );

    let mut old = Client::ready_at(&server, 0, 5).await;
    let get = |path: &str| {
        Message::RetrieveDocument(v1::RetrieveDocument {
            database: "dict".into(),
            path: path.into(),
            transaction: 0,
        })
    };
    let (_, end) = retrieve_all(&mut old, 1, get("q/a.xq")).await;
    assert_eq!(error_code(&end), "urdr:RES0001");
    // A 1.5 connection's `kind` is ignored, so the bytes are parsed as XML.
    let refused = old
        .request(2, store_binary("q/b.xq", b"1 + 1", "", 0))
        .await;
    assert_eq!(error_code(&refused), "urdr:DOC0001");
    resource_done(
        old.request(3, store_binary("q/c.xml", b"<c/>", "", 0))
            .await,
    );
    let (got, end) = retrieve_all(&mut old, 4, get("q/c.xml")).await;
    assert_eq!(got, b"<c/>");
    assert_eq!(
        resource_done(end).kind,
        v1::ResourceKind::Unspecified as i32
    );
}

impl Client {
    /// Logs in with a login token (protocol 1.9); returns the answer.
    async fn login_token(&mut self, token: &str) -> Message {
        self.send(
            0,
            Message::AuthStart(v1::AuthStart {
                mechanism: "TOKEN".into(),
                initial_response: token.as_bytes().to_vec(),
            }),
        )
        .await;
        self.recv().await.unwrap().message
    }

    /// Asks for a login token; panics unless one comes.
    async fn create_token(&mut self, rid: u32) -> v1::Token {
        match self
            .request(rid, Message::CreateToken(v1::CreateToken {}))
            .await
        {
            Message::Token(t) => t,
            other => panic!("expected Token, got {other:?}"),
        }
    }
}

/// Expects a fatal `urdr:AUTH000n` and the Goodbye after it.
async fn refused_login(c: &mut Client, answer: Message, code: &str) {
    assert_eq!(error_code(&answer), code);
    let Message::Error(e) = answer else {
        unreachable!()
    };
    assert!(e.fatal);
    assert!(matches!(
        c.recv().await.unwrap().message,
        Message::Goodbye(_)
    ));
}

#[tokio::test]
async fn login_tokens_log_in_again_and_end_when_revoked() {
    let server = start().await;
    let mut admin = Client::ready_at(&server, 0, 9).await;
    let token = admin.create_token(1).await;
    assert_eq!(token.expires_in_seconds, 3600);
    assert_eq!(token.token.len(), 43, "256 random bits, base64url");

    // From 1.9 the server offers TOKEN, after the SCRAM mechanisms.
    let mut c = Client::connect(&server).await;
    let welcome = c.hello_at(0, 9).await;
    assert_eq!(
        welcome.auth_mechanisms,
        ["SCRAM-SHA-256-PLUS", "SCRAM-SHA-256", "TOKEN"]
    );
    let Message::Ready(ready) = c.login_token(&token.token).await else {
        panic!("token login failed");
    };
    assert_eq!(ready.user, "admin");
    assert!(ready.final_data.is_empty());
    assert_eq!(ready.session_id.len(), 16);
    // A connection that logged in with a token renews it.
    let fresh = c.create_token(1).await;
    assert_ne!(fresh.token, token.token);
    let created = c
        .request(
            2,
            Message::CreateDatabase(v1::CreateDatabase { name: "d".into() }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");

    // Revoked, it logs in no more; revoking again still succeeds.
    for rid in [3, 4] {
        let done = c
            .request(
                rid,
                Message::RevokeToken(v1::RevokeToken {
                    token: token.token.clone(),
                }),
            )
            .await;
        assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    }
    let mut again = Client::connect(&server).await;
    again.hello_at(0, 9).await;
    let answer = again.login_token(&token.token).await;
    refused_login(&mut again, answer, "urdr:AUTH0001").await;
    // The fresh one still works, and a made-up one does not.
    let mut renewed = Client::connect(&server).await;
    renewed.hello_at(0, 9).await;
    assert!(matches!(
        renewed.login_token(&fresh.token).await,
        Message::Ready(_)
    ));
    let mut guess = Client::connect(&server).await;
    guess.hello_at(0, 9).await;
    let answer = guess.login_token("not-a-token").await;
    refused_login(&mut guess, answer, "urdr:AUTH0001").await;

    // The log names the token login but never holds a token.
    let (entries, _) = read_log(&mut admin, 2, 0, 0).await;
    let text = format!("{entries:?}");
    assert!(!text.contains(&token.token) && !text.contains(&fresh.token));
    assert!(
        entries
            .iter()
            .any(|e| e.detail == "TOKEN" && e.user == "admin")
    );
}

#[tokio::test]
async fn token_login_needs_protocol_1_9() {
    let server = start().await;
    let mut admin = Client::ready_at(&server, 0, 9).await;
    let token = admin.create_token(1).await;
    let mut c = Client::connect(&server).await;
    let welcome = c.hello_at(0, 8).await;
    assert!(!welcome.auth_mechanisms.contains(&"TOKEN".to_owned()));
    let answer = c.login_token(&token.token).await;
    refused_login(&mut c, answer, "urdr:AUTH0002").await;
}

#[tokio::test]
async fn a_new_password_ends_tokens_for_good() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    let ada = "ada's long password";
    let created = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(created, Message::ResourceDone(_)), "{created:?}");
    let mut c = Client::connect(&server).await;
    c.hello_at(0, 9).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    let token = c.create_token(1).await;
    let changed = c
        .request(
            2,
            Message::SetCredential(v1::SetCredential {
                name: "ada".into(),
                credential: Some(wire_credential("a new long password")),
            }),
        )
        .await;
    assert!(matches!(changed, Message::ResourceDone(_)), "{changed:?}");

    // The open connection may not renew: that would outlive the change.
    let refused = c.request(3, Message::CreateToken(v1::CreateToken {})).await;
    assert_eq!(error_code(&refused), "urdr:AUTH0003");
    let Message::Error(e) = refused else {
        unreachable!()
    };
    assert!(!e.fatal);
    // The old token logs in no more.
    let mut old = Client::connect(&server).await;
    old.hello_at(0, 9).await;
    let answer = old.login_token(&token.token).await;
    refused_login(&mut old, answer, "urdr:AUTH0001").await;
}

// ---------------------------------------------------------------------------
// Key exchange (decision `tls-library`)

/// The key exchange a client that offers `groups` (the library's own list
/// when `None`) agrees on with the server.
async fn key_exchange(
    server: &TestServer,
    groups: Option<Vec<&'static dyn rustls::crypto::SupportedKxGroup>>,
) -> rustls::NamedGroup {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(server.cert.clone()).unwrap();
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if let Some(groups) = groups {
        provider.kx_groups = groups;
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![tls::ALPN.to_vec()];
    let tcp = TcpStream::connect(server.addr).await.unwrap();
    let stream = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let group = stream.get_ref().1.negotiated_key_exchange_group();
    group.unwrap().name()
}

#[tokio::test]
async fn connections_use_a_post_quantum_key_exchange() {
    use rustls::NamedGroup;
    use rustls::crypto::aws_lc_rs::kx_group::{SECP256R1, X25519, X25519MLKEM768};
    let server = start().await;
    let offered = key_exchange(&server, None).await;
    assert_eq!(offered, NamedGroup::X25519MLKEM768);
    // The server prefers it even when the client names it last.
    let last = key_exchange(&server, Some(vec![X25519, X25519MLKEM768])).await;
    assert_eq!(last, NamedGroup::X25519MLKEM768);
    // Clients without it still connect.
    let old = key_exchange(&server, Some(vec![X25519])).await;
    assert_eq!(old, NamedGroup::X25519);
    let older = key_exchange(&server, Some(vec![SECP256R1])).await;
    assert_eq!(older, NamedGroup::secp256r1);
}

#[tokio::test]
async fn the_rust_client_offers_a_post_quantum_key_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let (cert_pem, key_pem) = tls::generate_self_signed(&["localhost".into()]).unwrap();
    let (cert, key) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
    std::fs::write(&cert, &cert_pem).unwrap();
    std::fs::write(&key, &key_pem).unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(tls::server_config(&cert, &key).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let accepted = async {
        let (tcp, _) = listener.accept().await.unwrap();
        let stream = acceptor.accept(tcp).await.unwrap();
        let group = stream.get_ref().1.negotiated_key_exchange_group();
        group.unwrap().name()
    };
    let options = urdr_client::ConnectOptions {
        server_name: "localhost".into(),
        ca_pem: Some(cert_pem.into_bytes()),
        ..urdr_client::ConnectOptions::new(&address, "admin", PASSWORD)
    };
    // The listener hangs up after the handshake, so the login fails.
    let (group, login) = tokio::join!(accepted, urdr_client::Client::connect(&options));
    assert_eq!(group, rustls::NamedGroup::X25519MLKEM768);
    assert!(login.is_err());
}

// ---------------------------------------------------------------------------
// Limits (security report M1, M2, M3, L1)

#[tokio::test]
async fn connections_over_the_cap_are_closed() {
    let server = start_with(Limits {
        max_connections_per_address: 2,
        ..Limits::default()
    })
    .await;
    let a = Client::ready(&server, 0).await;
    let _b = Client::ready(&server, 0).await;
    // The third is closed before its TLS handshake.
    let tcp = TcpStream::connect(server.addr).await.unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(server.cert.clone()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let refused = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await;
    assert!(refused.is_err());
    // Once one closes, there is room again.
    drop(a);
    let mut ok = None;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let tcp = TcpStream::connect(server.addr).await.unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(server.cert.clone()).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![tls::ALPN.to_vec()];
        if let Ok(s) = TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
        {
            ok = Some(s);
            break;
        }
    }
    assert!(ok.is_some(), "a place frees up when a connection ends");
}

#[tokio::test]
async fn requests_over_the_in_flight_cap_fail() {
    let server = start_with(Limits {
        max_requests: 2,
        ..Limits::default()
    })
    .await;
    let mut c = Client::ready(&server, 0).await;
    for rid in [1, 2, 3] {
        c.send(
            rid,
            Message::Execute(v1::Execute {
                query: "items 500 0".into(),
                ..Default::default()
            }),
        )
        .await;
    }
    let refused = loop {
        let frame = c.recv().await.unwrap();
        if let Message::Error(e) = frame.message {
            break (frame.request_id, e.local_name, e.fatal);
        }
    };
    assert_eq!(refused, (3, "LIMT0003".to_owned(), false));
    // Once the others are done, requests are accepted again.
    for rid in [1, 2] {
        c.send(rid, Message::Cancel(v1::Cancel {})).await;
    }
    let mut ended = 0;
    while ended < 2 {
        if let Message::Error(e) = c.recv().await.unwrap().message {
            assert_eq!(e.local_name, "CANC0001");
            ended += 1;
        }
    }
    let answer = c
        .request(
            4,
            Message::CreateDatabase(v1::CreateDatabase { name: "x".into() }),
        )
        .await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
}

/// The first piece of a document stored in pieces.
fn first_piece(path: &str, data: &[u8]) -> Message {
    Message::StoreDocument(v1::StoreDocument {
        database: "d".into(),
        path: path.into(),
        data: data.to_vec(),
        continued: true,
        ..Default::default()
    })
}

fn piece(data: &[u8], continued: bool) -> Message {
    Message::DocumentData(v1::DocumentData {
        data: data.to_vec(),
        continued,
    })
}

async fn with_collection(c: &mut Client) {
    for (rid, m) in [
        (
            100,
            Message::CreateDatabase(v1::CreateDatabase { name: "d".into() }),
        ),
        (
            101,
            Message::CreateCollection(v1::CreateCollection {
                database: "d".into(),
                path: "c".into(),
            }),
        ),
    ] {
        let answer = c.request(rid, m).await;
        assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    }
}

#[tokio::test]
async fn unfinished_uploads_share_a_buffer_cap() {
    let server = start_with(Limits {
        max_upload_buffer: 100,
        ..Limits::default()
    })
    .await;
    let mut c = Client::ready(&server, 0).await;
    with_collection(&mut c).await;
    c.send(1, first_piece("c/a.xml", &[b' '; 60])).await;
    // A second upload would take the connection over 100 bytes.
    let answer = c.request(2, first_piece("c/b.xml", &[b' '; 60])).await;
    assert_eq!(error_code(&answer), "urdr:LIMT0004");
    // Its remaining pieces, already on their way, are dropped quietly.
    c.send(2, piece(b"<b/>", true)).await;
    c.send(2, piece(b"", false)).await;
    // The first upload still finishes, and so does one sent whole.
    let answer = c.request(1, piece(b"<a/>", false)).await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    let answer = c
        .request(
            3,
            Message::StoreDocument(v1::StoreDocument {
                database: "d".into(),
                path: "c/b.xml".into(),
                data: [&[b' '; 200][..], b"<b/>"].concat(),
                ..Default::default()
            }),
        )
        .await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    // A piece taking one upload over the cap ends it the same way.
    c.send(4, first_piece("c/c.xml", &[b' '; 60])).await;
    let answer = c.request(4, piece(&[b' '; 60], true)).await;
    assert_eq!(error_code(&answer), "urdr:LIMT0004");
    c.send(4, piece(b"<c/>", false)).await;
    let answer = c
        .request(
            5,
            Message::DropDatabase(v1::DropDatabase { name: "d".into() }),
        )
        .await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
}

#[tokio::test]
async fn stalled_uploads_are_dropped() {
    let server = start_with(Limits {
        upload_timeout: Duration::from_millis(200),
        ..Limits::default()
    })
    .await;
    let mut c = Client::ready(&server, 0).await;
    with_collection(&mut c).await;
    let started = std::time::Instant::now();
    let answer = c.request(1, first_piece("c/a.xml", b"<a>")).await;
    assert_eq!(error_code(&answer), "urdr:TIME0002");
    assert!(started.elapsed() >= Duration::from_millis(200));
    // A late last piece is dropped quietly; the connection goes on.
    c.send(1, piece(b"</a>", false)).await;
    let answer = c
        .request(
            2,
            Message::DropDatabase(v1::DropDatabase { name: "d".into() }),
        )
        .await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
}

#[tokio::test]
async fn an_upload_without_write_access_is_refused_up_front() {
    let server = start().await;
    let mut admin = Client::ready(&server, 0).await;
    with_collection(&mut admin).await;
    let ada = "ada's long password";
    let answer = admin
        .request(
            1,
            Message::CreateUser(v1::CreateUser {
                name: "ada".into(),
                credential: Some(wire_credential(ada)),
            }),
        )
        .await;
    assert!(matches!(answer, Message::ResourceDone(_)), "{answer:?}");
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    assert!(matches!(c.login("ada", ada, true).await, Message::Ready(_)));
    // Refused at the first piece, before anything is buffered.
    let answer = c.request(1, first_piece("c/a.xml", b"<a>")).await;
    assert_eq!(error_code(&answer), "urdr:PERM0001");
    c.send(1, piece(b"</a>", false)).await;
    let answer = c
        .request(
            2,
            Message::Execute(v1::Execute {
                query: "1".into(),
                ..Default::default()
            }),
        )
        .await;
    assert!(matches!(answer, Message::ResultChunk(_)), "{answer:?}");
}

/// Logs in with `password` on a new connection; the server's answer.
async fn try_login(server: &TestServer, password: &str) -> Message {
    let mut c = Client::connect(server).await;
    c.hello(0).await;
    let binding = ChannelBinding::TlsExporter(c.binding.clone());
    let (scram, first) = ScramClient::start("admin", password, binding).unwrap();
    c.send(
        0,
        Message::AuthStart(v1::AuthStart {
            mechanism: scram.mechanism().into(),
            initial_response: first,
        }),
    )
    .await;
    let Message::AuthChallenge(challenge) = c.recv().await.unwrap().message else {
        // Refused before the challenge.
        return Message::AuthStart(v1::AuthStart::default());
    };
    let (_, last) = scram.respond(&challenge.data).unwrap();
    c.send(0, Message::AuthResponse(v1::AuthResponse { data: last }))
        .await;
    c.recv().await.unwrap().message
}

#[tokio::test]
async fn failed_logins_make_the_address_wait() {
    let server = start().await;
    for _ in 0..urdr_http_api::FREE_FAILURES {
        let answer = try_login(&server, "wrong").await;
        assert_eq!(error_code(&answer), "urdr:AUTH0001");
    }
    // Now even the right password waits, refused at AuthStart.
    let mut c = Client::connect(&server).await;
    c.hello(0).await;
    let (scram, first) = ScramClient::start(
        "admin",
        PASSWORD,
        ChannelBinding::TlsExporter(c.binding.clone()),
    )
    .unwrap();
    c.send(
        0,
        Message::AuthStart(v1::AuthStart {
            mechanism: scram.mechanism().into(),
            initial_response: first,
        }),
    )
    .await;
    let frame = c.recv().await.unwrap();
    let Message::Error(e) = frame.message else {
        panic!("expected Error, got {:?}", frame.message);
    };
    assert_eq!(e.local_name, "AUTH0004");
    assert!(
        e.fatal && e.message.contains("try again in"),
        "{}",
        e.message
    );
    // After the wait, the right password works and clears the count.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let answer = try_login(&server, PASSWORD).await;
    assert!(matches!(answer, Message::Ready(_)), "{answer:?}");
    let answer = try_login(&server, "wrong").await;
    assert_eq!(error_code(&answer), "urdr:AUTH0001");
    let answer = try_login(&server, PASSWORD).await;
    assert!(matches!(answer, Message::Ready(_)), "{answer:?}");
}

#[tokio::test]
async fn frames_before_login_keep_to_the_handshake_limit() {
    let server = start().await;
    let mut c = Client::connect(&server).await;
    // The client accepts 16 MiB, the server announces 16 MiB...
    let welcome = c.hello(0).await;
    assert_eq!(welcome.max_frame_size, DEFAULT_MAX_FRAME_SIZE);
    // ...but until Ready it takes no more than 64 KiB.
    c.send(
        0,
        Message::AuthStart(v1::AuthStart {
            mechanism: "SCRAM-SHA-256-PLUS".into(),
            initial_response: vec![b'n'; 100 << 10],
        }),
    )
    .await;
    let answer = c.recv().await.unwrap().message;
    assert_eq!(error_code(&answer), "urdr:PROT0004");
}

/// Sends a Transform and returns its TransformMessage texts and the
/// frames that follow them.
async fn transform_messages(
    c: &mut Client,
    rid: u32,
    m: v1::Transform,
) -> (Vec<String>, Vec<Message>) {
    c.send(rid, Message::Transform(m)).await;
    let (mut messages, mut rest) = (Vec::new(), Vec::new());
    loop {
        let frame = c.recv().await.unwrap();
        assert_eq!(frame.request_id, rid);
        match frame.message {
            Message::TransformMessage(t) => {
                assert!(rest.is_empty(), "a message after the results");
                messages.push(t.text);
            }
            m @ (Message::ResultEnd(_) | Message::Error(_)) => {
                rest.push(m);
                return (messages, rest);
            }
            m => rest.push(m),
        }
    }
}

#[tokio::test]
async fn transform_sends_messages_before_results_and_errors() {
    let server = start().await;
    let mut c = Client::ready_at(&server, 0, 12).await;
    let done = c
        .request(
            1,
            Message::CreateDatabase(v1::CreateDatabase {
                name: "dict".into(),
            }),
        )
        .await;
    assert!(matches!(done, Message::ResourceDone(_)), "{done:?}");
    let sheet = |stop: &str| v1::Transform {
        stylesheet_database: "dict".into(),
        stylesheet_path: "m.xsl".into(),
        stylesheet_text: format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:template name="xsl:initial-template">
                   <xsl:message>one</xsl:message>
                   <xsl:assert test="false()">checked</xsl:assert>
                   <xsl:message terminate="{stop}">two</xsl:message>
                   <r/>
                 </xsl:template>
               </xsl:stylesheet>"#
        )
        .into_bytes(),
        ..Default::default()
    };
    let (messages, rest) = transform_messages(&mut c, 2, sheet("no")).await;
    assert_eq!(messages, ["one", "two"]);
    assert!(matches!(rest[0], Message::TransformOutput(_)), "{rest:?}");
    assert!(matches!(rest[1], Message::ResultEnd(_)), "{rest:?}");

    // A terminating message arrives before the error.
    let (messages, rest) = transform_messages(&mut c, 3, sheet("yes")).await;
    assert_eq!(messages, ["one", "two"]);
    assert_eq!(error_code(&rest[0]), "err:XTMM9000");

    // Assertions are checked when the request asks.
    let mut checked = sheet("no");
    checked.assertions = true;
    let (messages, rest) = transform_messages(&mut c, 4, checked).await;
    assert_eq!(messages, ["one", "checked"]);
    assert_eq!(error_code(&rest[0]), "err:XTMM9001");

    // A client of protocol 1.11 gets no messages.
    let mut old = Client::ready_at(&server, 0, 11).await;
    let (messages, rest) = transform_messages(&mut old, 5, sheet("no")).await;
    assert!(messages.is_empty());
    assert!(
        matches!(rest.last(), Some(Message::ResultEnd(_))),
        "{rest:?}"
    );
}

/// From 1.18 a listing can be a step of a transaction: it sees the
/// transaction's snapshot and its own stores (decision `xml-export`).
#[tokio::test]
async fn listings_are_steps_of_a_transaction_from_1_18() {
    let server = start().await;
    dict(&server).await;
    let minor = urdr_protocol::PROTOCOL_VERSION.minor;
    let mut c = Client::ready_at(&server, 0, minor).await;
    let mut other = Client::ready_at(&server, 0, minor).await;
    let txn = begin(&mut c, 1, "dict").await;
    assert!(done(
        &other
            .request(1, store_in("dict", "c/later.xml", "<l/>", 0))
            .await
    ));
    assert!(done(
        &c.request(2, store_in("dict", "c/mine.xml", "<m/>", txn))
            .await
    ));
    let names =
        |l: v1::ResourceList| -> Vec<String> { l.resources.into_iter().map(|r| r.name).collect() };
    let inside = listing(&mut c, 3, list_collection_in("dict", "c", txn))
        .await
        .unwrap();
    assert_eq!(names(inside), ["a.xml", "mine.xml"]);
    let top = listing(&mut c, 4, list_collection_in("dict", "", txn))
        .await
        .unwrap();
    assert_eq!(top.collections, ["c"]);
    let outside = listing(&mut c, 5, list_collection("dict", "c"))
        .await
        .unwrap();
    assert_eq!(names(outside), ["a.xml", "later.xml"]);
    // Another database, or a transaction that is not open.
    let m = Message::CreateDatabase(v1::CreateDatabase { name: "e".into() });
    assert!(done(&c.request(6, m).await));
    let elsewhere = listing(&mut c, 7, list_collection_in("e", "", txn))
        .await
        .unwrap_err();
    assert_eq!(error_code(&elsewhere), "urdr:TXN0002");
    let unknown = listing(&mut c, 8, list_collection_in("dict", "c", 999))
        .await
        .unwrap_err();
    assert_eq!(error_code(&unknown), "urdr:TXN0003");
    // At 1.17 the field is ignored: the listing shows what is committed.
    let mut old = Client::ready_at(&server, 0, 17).await;
    let txn = begin(&mut old, 1, "dict").await;
    assert!(done(
        &other
            .request(2, store_in("dict", "c/newer.xml", "<n/>", 0))
            .await
    ));
    let ignored = listing(&mut old, 2, list_collection_in("dict", "c", txn))
        .await
        .unwrap();
    assert!(names(ignored).contains(&"newer.xml".to_owned()));
}
