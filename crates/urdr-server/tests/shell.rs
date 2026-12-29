//! The slice 1 scenario (decision 28) through `urdr shell` in one-shot
//! mode, against a live `urdr serve`: store the Haller fixture, query it,
//! fetch it back, and do both again after the server is killed and
//! restarted. Also users and errors through shell commands.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_urdr");
const PASSWORD: &str = "shell scenario password";
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

struct Live {
    child: Child,
    port: u16,
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(data: &Path) -> Live {
    serve_with(data, &[])
}

/// [`serve`] with more command-line arguments.
fn serve_with(data: &Path, more: &[&std::ffi::OsStr]) -> Live {
    let mut child = Command::new(BIN)
        .args(["serve", "--data-dir"])
        .arg(data)
        .args(["--listen", "127.0.0.1:0"])
        .args(more)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let port = line
        .rsplit(':')
        .next()
        .and_then(|p| p.trim().parse().ok())
        .unwrap_or_else(|| panic!("unexpected server output {line:?}"));
    Live { child, port }
}

fn shell(data: &Path, port: u16, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(BIN)
        .arg("shell")
        .args(["--host", &format!("localhost:{port}")])
        .arg("--ca")
        .arg(data.join("tls").join("server.crt"))
        .args(args)
        .env("URDR_PASSWORD", PASSWORD)
        .env("URDR_NEW_PASSWORD", "ada's long password")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn stdout(o: &Output) -> String {
    assert!(
        o.status.success(),
        "shell failed: {}\n{}",
        String::from_utf8_lossy(&o.stderr),
        String::from_utf8_lossy(&o.stdout)
    );
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn init() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let status = Command::new(BIN)
        .args(["init", "--self-signed", "--data-dir"])
        .arg(&data)
        .env("URDR_ADMIN_PASSWORD", PASSWORD)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    (dir, data)
}

/// Steps 3 and 4: the query answers "1", and the fetched document holds the
/// fixture's text.
fn query_and_fetch(data: &Path, port: u16, out_file: &Path) {
    let o = shell(
        data,
        port,
        &[
            "--format",
            "json",
            "-c",
            "\\context dict haller/haller.xml",
            "-c",
            "//lemma[. = 'všemír']/ancestor::entry/@num",
            "-c",
            &format!("\\get dict haller/haller.xml {}", out_file.display()),
        ],
        None,
    );
    assert_eq!(stdout(&o), "\"1\"\n");
    let fetched = std::fs::read_to_string(out_file).unwrap();
    assert!(fetched.contains("všemír"));
    assert_eq!(
        fetched.matches("<entry").count(),
        std::fs::read_to_string(FIXTURE)
            .unwrap()
            .matches("<entry")
            .count()
    );
}

#[test]
fn slice_1_scenario_in_one_shot_mode() {
    let (dir, data) = init();
    let fetched = dir.path().join("fetched.xml");
    {
        let live = serve(&data);
        // Steps 1 and 2, as a script on standard input.
        let script = format!(
            "\\create-database dict\n\\create-collection dict haller\n\\store dict haller/haller.xml {FIXTURE}\n"
        );
        let o = shell(&data, live.port, &[], Some(&script));
        assert_eq!(stdout(&o), "");
        query_and_fetch(&data, live.port, &fetched);
    }
    // Step 5: the server was killed; start it again.
    let live = serve(&data);
    std::fs::remove_file(&fetched).unwrap();
    query_and_fetch(&data, live.port, &fetched);
}

#[test]
fn scripts_queries_errors_and_users() {
    let (dir, data) = init();
    let live = serve(&data);
    let doc = dir.path().join("a.xml");
    std::fs::write(&doc, "<r><a>1</a><a>2</a></r>").unwrap();
    let script_file = dir.path().join("script.urdr");
    std::fs::write(
        &script_file,
        format!(
            "\\create-database d\n\\create-collection d c\n\\store d c/a.xml {}\n\
             \\context d c/a.xml\n\
             (: a comment; :)\n/r\n;\n\
             \\create-user ada\n\\create-role readers\n\\add-role ada readers\n\
             \\grant read d to role readers\n\\users\n\\roles\n\\whoami\n\\ls\n\\ls d\n\\indexes d\n",
            doc.display()
        ),
    )
    .unwrap();
    let o = shell(
        &data,
        live.port,
        &["-f", script_file.to_str().unwrap()],
        None,
    );
    assert_eq!(
        stdout(&o),
        "<r>\n  <a>1</a>\n  <a>2</a>\n</r>\n\
         admin: roles admin\n\
         ada: roles readers\n\
         readers: read on database d\n\
         admin: roles admin; grants none\n\
         d\n\
         c/\n\
         c: value index on\n"
    );
    let o = shell(&data, live.port, &["-c", "\\ls d /c/"], None);
    let listing = stdout(&o);
    assert!(
        listing.starts_with("c/a.xml  ") && listing.ends_with(" bytes\n"),
        "{listing}"
    );

    // A failing statement stops the script with exit code 1 and a coded
    // message; later statements do not run.
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            "\\drop-database nope",
            "-c",
            "\\create-database later",
        ],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:RES0001"));
    let o = shell(&data, live.port, &["-c", "1 +"], None);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("err:XPST0003") && err.contains("line 1"),
        "{err}"
    );
    // \explain prints the plan instead of the result.
    let o = shell(
        &data,
        live.port,
        &["-c", "\\context d c/a.xml", "-c", "\\explain /r/a;"],
        None,
    );
    let plan = stdout(&o);
    assert!(
        plan.contains("child::a") || plan.contains("IndexScan"),
        "{plan}"
    );
    assert!(!plan.contains("<a>"), "{plan}");
    let o = shell(&data, live.port, &["-c", "\\create-database later"], None);
    assert_eq!(stdout(&o), "");

    // A wrong password cannot start the shell.
    let o = Command::new(BIN)
        .args([
            "shell",
            "--host",
            &format!("localhost:{}", live.port),
            "--ca",
        ])
        .arg(data.join("tls").join("server.crt"))
        .args(["-c", "1"])
        .env("URDR_PASSWORD", "wrong password")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:AUTH0001"));
}

#[test]
fn urdr_import_loads_a_folder() {
    let (dir, data) = init();
    let live = serve(&data);
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("haller")).unwrap();
    std::fs::copy(FIXTURE, src.join("haller/haller1.xml")).unwrap();
    std::fs::write(src.join("broken.xml"), "<r>").unwrap();
    stdout(&shell(
        &data,
        live.port,
        &["-c", r"\create-database dict"],
        None,
    ));

    let import = |source: &Path| {
        Command::new(BIN)
            .arg("import")
            .args(["--host", &format!("localhost:{}", live.port)])
            .arg("--ca")
            .arg(data.join("tls").join("server.crt"))
            .arg(source)
            .args(["dict", "lex"])
            .env("URDR_PASSWORD", PASSWORD)
            .output()
            .unwrap()
    };
    // One file fails: exit code 1, the failure on stderr.
    let o = import(&src);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "stored 1 document, created 2 collections, skipped 0 files, 1 failed"
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("broken.xml") && err.contains("urdr:DOC0001"),
        "{err}"
    );

    // The imported document answers queries.
    let out = stdout(&shell(
        &data,
        live.port,
        &[
            "--format",
            "json",
            "-c",
            r"\context dict lex/haller/haller1.xml",
            "-c",
            "//lemma[. = 'všemír']/ancestor::entry/@num",
        ],
        None,
    ));
    assert_eq!(out, "\"1\"\n");

    // A clean folder: exit code 0; the same through the shell command.
    std::fs::remove_file(src.join("broken.xml")).unwrap();
    assert_eq!(import(&src).status.code(), Some(0));
    let out = stdout(&shell(
        &data,
        live.port,
        &["-c", &format!(r"\import {} dict lex", src.display())],
        None,
    ));
    assert_eq!(
        out.trim(),
        "stored 1 document, created 0 collections, skipped 0 files, 0 failed"
    );

    // Compacting: after an import when asked, on its own, and in the
    // shell; the document still answers queries.
    let compact = |args: &[&str]| {
        Command::new(BIN)
            .args(args)
            .args(["--host", &format!("localhost:{}", live.port)])
            .arg("--ca")
            .arg(data.join("tls").join("server.crt"))
            .env("URDR_PASSWORD", PASSWORD)
            .output()
            .unwrap()
    };
    let src_arg = src.display().to_string();
    let o = compact(&["import", "--compact", &src_arg, "dict", "lex"]);
    assert_eq!(o.status.code(), Some(0));
    let lines = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        lines
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("compacted dict: "),
        "{lines}"
    );
    // `--no-bulk` keeps the value index on whatever the size.
    let o = compact(&[
        "import",
        "--no-bulk",
        "--no-compact",
        &src_arg,
        "dict",
        "lex",
    ]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "stored 1 document, created 0 collections, skipped 0 files, 0 failed"
    );
    let o = compact(&["compact", "dict"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("compacted dict: "));
    // Checking its indexes, from the command line and in the shell.
    let o = compact(&["check", "dict"]);
    assert_eq!(o.status.code(), Some(0));
    let checked = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        checked.starts_with("checked dict: 1 document, "),
        "{checked}"
    );
    assert!(checked.ends_with(": no problems\n"), "{checked}");
    let out = stdout(&shell(&data, live.port, &["-c", r"\check dict"], None));
    assert!(out.ends_with(": no problems\n"), "{out}");
    let o = compact(&["check", "missing"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:RES0001"));
    let o = compact(&["compact", "missing"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:RES0001"));
    let out = stdout(&shell(
        &data,
        live.port,
        &[
            "--format",
            "json",
            "-c",
            r"\compact dict",
            "-c",
            r"\reindex dict lex",
            "-c",
            r"\context dict lex/haller/haller1.xml",
            "-c",
            "//lemma[. = 'všemír']/ancestor::entry/@num",
        ],
        None,
    ));
    assert!(
        out.starts_with("compacted dict: ") && out.ends_with("\"1\"\n"),
        "{out}"
    );

    // Other files: skipped with a note on standard error, stored byte for
    // byte with `--all`; hidden files never (decision `import-all-files`).
    std::fs::write(src.join("facsimile.png"), [0x89, b'P', b'N', b'G']).unwrap();
    std::fs::write(src.join(".DS_Store"), "x").unwrap();
    let o = compact(&["import", "--no-compact", &src_arg, "dict", "lex"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("skipped 2 files"),
        "{o:?}"
    );
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--all"),
        "{o:?}"
    );
    let o = compact(&["import", "--all", "--no-compact", &src_arg, "dict", "lex"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "stored 2 documents, created 0 collections, skipped 1 file, 0 failed"
    );
    assert!(String::from_utf8_lossy(&o.stderr).is_empty(), "{o:?}");
    let out = stdout(&shell(
        &data,
        live.port,
        &["-c", &format!(r"\import {} dict lex --all", src.display())],
        None,
    ));
    assert_eq!(
        out.trim(),
        "stored 2 documents, created 0 collections, skipped 1 file, 0 failed"
    );
}

#[test]
fn urdr_toml_sets_the_limits() {
    let (_dir, data) = init();
    // `--listen` on the command line wins over the file's address.
    std::fs::write(
        data.join("urdr.toml"),
        "listen = \"127.0.0.1:1\"\n\n[limits]\nresult_size = \"1KiB\"\n",
    )
    .unwrap();
    let live = serve(&data);
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            r"\create-database dict",
            "-c",
            r"\create-collection dict haller",
            "-c",
            &format!(r"\store dict haller/haller.xml {FIXTURE}"),
            "-c",
            r"\context dict haller/haller.xml",
            "-c",
            "//entry",
        ],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("urdr:LIMT0002"), "{err}");
}

/// `urdr.toml` sets the memory all queries share; a query over it fails
/// with `urdr:LIMT0005`, which the shell shows (decision
/// `query-memory-budget`).
#[test]
fn urdr_toml_sets_the_memory_all_queries_share() {
    let (_dir, data) = init();
    std::fs::write(
        data.join("urdr.toml"),
        "[limits]\nquery_memory_total = \"256KiB\"\n",
    )
    .unwrap();
    let live = serve(&data);
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            "count(reverse(for $i in 1 to 200000 return string($i)))",
        ],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("urdr:LIMT0005"), "{err}");
    // A query that fits runs.
    let out = stdout(&shell(&data, live.port, &["-c", "count(1 to 10)"], None));
    assert_eq!(out.trim(), "10");
}

/// `urdr.toml` sets the largest document, the idle time of a transaction
/// and how many requests the server log keeps.
#[test]
fn urdr_toml_sets_the_server_settings() {
    let (_dir, data) = init();
    std::fs::write(
        data.join("urdr.toml"),
        "[limits]\ndocument_size = \"1KiB\"\ntransaction_idle_time = 1\n\n\
         [indexes]\nbuild_threads = 1\n\n[log]\nkeep = 2\n",
    )
    .unwrap();
    let live = serve(&data);
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            r"\create-database d",
            "-c",
            r"\create-collection d c",
            "-c",
            &format!(r"\store d c/haller.xml {FIXTURE}"),
        ],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("urdr:DOC0001") && err.contains("1024 bytes"),
        "{err}"
    );

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut client = rt
        .block_on(urdr_client::Client::connect(&urdr_client::ConnectOptions {
            ca_pem: Some(std::fs::read(data.join("tls").join("server.crt")).unwrap()),
            ..urdr_client::ConnectOptions::new(
                &format!("localhost:{}", live.port),
                "admin",
                PASSWORD,
            )
        }))
        .unwrap();
    // A small document still fits.
    rt.block_on(client.store_document("d", "c/a.xml", urdr_client::v1::StoreMode::Upsert, b"<a/>"))
        .unwrap();
    // A transaction left unused for over a second is rolled back.
    let mut tx = rt.block_on(client.begin("d")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2500));
    let e = rt
        .block_on(tx.store_document("c/b.xml", urdr_client::v1::StoreMode::Upsert, b"<b/>"))
        .unwrap_err();
    assert!(e.to_string().contains("idle"), "{e}");
    drop(tx);
    // The log keeps the newest two requests.
    let (entries, last_id) = rt.block_on(client.read_server_log(0, 0)).unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(last_id > 2, "{last_id}");
}

/// `\bind` gives external variables values, sent with every query until
/// `\unbind`; the value never becomes query text.
#[test]
fn bound_variables_reach_the_query() {
    let (_dir, data) = init();
    let live = serve(&data);
    let o = shell(
        &data,
        live.port,
        &[
            "--format",
            "text",
            "-c",
            r"\bind word x') || 'injected",
            "-c",
            r"\bind $n as xs:integer 41",
            "-c",
            r"\bind Q{urn:d}day as xs:date 2026-11-23",
            "-c",
            r"\bind doc as xml <a><b>1</b></a>",
            "-c",
            r"\bind",
            "-c",
            "declare variable $word external; string-length($word)",
            "-c",
            "declare variable $n as xs:integer external; $n + 1",
            "-c",
            "declare namespace d = 'urn:d'; declare variable $d:day as xs:date external; \
             month-from-date($d:day)",
            "-c",
            "declare variable $doc external; count($doc//b)",
            // A query that declares none of them still runs.
            "-c",
            "1 + 1",
            "-c",
            r"\unbind n",
            "-c",
            "declare variable $n external := 'unset'; $n",
            "-c",
            r"\unbind",
            "-c",
            r"\bind",
        ],
        None,
    );
    assert_eq!(
        stdout(&o),
        "$word as xs:string = x') || 'injected\n\
         $n as xs:integer = 41\n\
         $Q{urn:d}day as xs:date = 2026-11-23\n\
         $doc as xml = <a><b>1</b></a>\n\
         16\n42\n11\n1\n2\nunset\nno variables bound\n"
    );
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            r"\bind n as xs:integer many",
            "-c",
            "declare variable $n external; $n",
        ],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("FORG0001"), "{err}");
}

#[test]
fn query_language_and_serialization_in_the_shell() {
    let (_dir, data) = init();
    let live = serve(&data);
    let o = shell(
        &data,
        live.port,
        &[
            "--raw",
            "-c",
            r"\language",
            "-c",
            r"\language xpath 3.1",
            "-c",
            r"\language",
            "-c",
            "1 + 2",
            "-c",
            r"\language xquery",
            "-c",
            r"\serialize",
            "-c",
            r"\serialize indent yes",
            "-c",
            r"\serialize indent",
            "-c",
            "<a><b/></a>",
            "-c",
            r"\serialize indent off",
            "-c",
            r"\serialize",
            "-c",
            "<a><b/></a>",
        ],
        None,
    );
    assert_eq!(
        stdout(&o),
        "xquery\nxpath 3.1\n3\nno serialization parameters set\nindent = yes\n\
         <a>\n  <b/>\n</a>\nno serialization parameters set\n<a><b/></a>\n"
    );
    // XPath has no element constructors.
    let o = shell(
        &data,
        live.port,
        &["-c", r"\language xpath", "-c", "<a/>"],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    let o = shell(&data, live.port, &["-c", r"\language xslt"], None);
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn transform_options_in_the_shell() {
    let (dir, data) = init();
    let live = serve(&data);
    let sheet = dir.path().join("a.xsl");
    std::fs::write(
        &sheet,
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xsl:output method="text"/>
  <xsl:param name="n" as="xs:integer" select="0"/>
  <xsl:param name="word" select="'none'"/>
  <xsl:template match="/">src:<xsl:value-of select="/*/@v"/> n:<xsl:value-of select="$n + 1"/> word:<xsl:value-of select="$word"/></xsl:template>
  <xsl:template match="/" mode="m">mode m:<xsl:value-of select="/*/@v"/></xsl:template>
  <xsl:template name="main">main word:<xsl:value-of select="$word"/></xsl:template>
</xsl:stylesheet>"#,
    )
    .unwrap();
    let source = dir.path().join("s.xml");
    std::fs::write(&source, r#"<s v="file"/>"#).unwrap();
    let local = r#"<s v="stored"/>"#;
    let stored = dir.path().join("t.xml");
    std::fs::write(&stored, local).unwrap();
    let (sheet, source, stored) = (
        sheet.to_str().unwrap(),
        source.to_str().unwrap(),
        stored.to_str().unwrap(),
    );
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            r"\create-database a",
            "-c",
            r"\create-database b",
            "-c",
            r"\create-collection a x",
            "-c",
            r"\create-collection a y",
            "-c",
            r"\create-collection b c",
            "-c",
            &format!(r"\store a x/a.xsl {sheet}"),
            "-c",
            &format!(r"\store b c/t.xml {stored}"),
            // Stored stylesheet, source in another database.
            "-c",
            r"\transform a x/a.xsl --source b c/t.xml",
            // Local stylesheet file and local source file.
            "-c",
            &format!(r"\transform a y/new.xsl --stylesheet-file {sheet} --source-file {source}"),
            "-c",
            &format!(r"\transform a x/a.xsl --source-file {source} --mode m"),
            "-c",
            r"\transform a x/a.xsl --template main word=hi",
            // Bound values are typed parameters; a NAME=VALUE word wins.
            "-c",
            r"\bind n as xs:integer 41",
            "-c",
            r"\bind word bound",
            "-c",
            r"\transform a x/a.xsl --source b c/t.xml --bound",
            "-c",
            r"\transform a x/a.xsl --source b c/t.xml --bound word=named",
        ],
        None,
    );
    assert_eq!(
        stdout(&o),
        "src:stored n:1 word:none\n\
         src:file n:1 word:none\n\
         mode m:file\n\
         main word:hi\n\
         src:stored n:42 word:bound\n\
         src:stored n:42 word:named\n"
    );
    for bad in [
        r"\transform a x/a.xsl --frobnicate",
        r"\transform a x/a.xsl --mode",
    ] {
        let o = shell(&data, live.port, &["-c", bad], None);
        assert_eq!(o.status.code(), Some(1), "{bad}");
    }
}

/// `\cores N` asks for at most N threads for the queries and stylesheets
/// that follow; the result is the same.
#[test]
fn cores_in_the_shell() {
    let (_dir, data) = init();
    let live = serve(&data);
    let rows = "declare function local:r($s) { for $x in $s return \
                <r n='{$x}'>{ sum(for $i in 1 to 40 return $i * $x) }</r> }; \
                let $r := local:r(1 to 3000) return (count($r), string($r[3000]), \
                every $i in 2 to 3000 satisfies $r[$i - 1] << $r[$i])";
    let o = shell(
        &data,
        live.port,
        &[
            "-c",
            r"\cores",
            "-c",
            rows,
            "-c",
            r"\cores 1",
            "-c",
            r"\cores",
            "-c",
            rows,
            "-c",
            r"\cores 0",
            "-c",
            r"\cores",
        ],
        None,
    );
    assert_eq!(
        stdout(&o),
        "the server's number\n\
         3000\n2460000\ntrue\n\
         1\n\
         3000\n2460000\ntrue\n\
         the server's number\n"
    );
    let o = shell(&data, live.port, &["-c", r"\cores many"], None);
    assert_eq!(o.status.code(), Some(1));
}

/// Ctrl+C (SIGINT) while a query runs cancels it on the server, and the
/// shell goes on with the next statement.
#[cfg(unix)]
#[test]
fn ctrl_c_cancels_the_running_query() {
    let (_dir, data) = init();
    let live = serve(&data);
    let child = Command::new(BIN)
        .arg("shell")
        .args(["--host", &format!("localhost:{}", live.port)])
        .arg("--ca")
        .arg(data.join("tls").join("server.crt"))
        .args(["-c", "count((1 to 2000000000)[. mod 7 = 3])", "-c", "1 + 1"])
        .env("URDR_PASSWORD", PASSWORD)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let o = child.wait_with_output().unwrap();
    assert_eq!(stdout(&o), "(cancelled after 0 items)\n2\n");
}

/// SIGTERM, which `docker stop` and `systemctl stop` send, stops the server
/// the way Ctrl-C does: it closes the databases and exits with success, and
/// what was stored is there after the restart.
#[cfg(unix)]
#[test]
fn sigterm_stops_the_server_cleanly() {
    let (_dir, data) = init();
    let mut live = serve(&data);
    stdout(&shell(
        &data,
        live.port,
        &[
            "-c",
            "\\create-database d",
            "-c",
            "\\create-collection d c",
            "-c",
            "fn:put(<a/>, 'd/c/a.xml')",
        ],
        None,
    ));
    let killed = Command::new("kill")
        .args(["-TERM", &live.child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let status = live.child.wait().unwrap();
    assert!(status.success(), "the server ended with {status}");
    let live = serve(&data);
    assert_eq!(
        stdout(&shell(
            &data,
            live.port,
            &["-c", "count(doc('d/c/a.xml')/a)"],
            None
        )),
        "1\n"
    );
}

#[test]
fn transactions_in_the_shell() {
    let (dir, data) = init();
    let live = serve(&data);
    let doc = dir.path().join("b.xml");
    std::fs::write(&doc, "<b/>").unwrap();
    let doc = doc.to_str().unwrap();
    let run = |statements: &[&str]| {
        let args: Vec<&str> = statements.iter().flat_map(|s| ["-c", s]).collect();
        shell(&data, live.port, &args, None)
    };
    stdout(&run(&[
        "\\create-database d",
        "\\create-collection d c",
        "fn:put(<a/>, 'd/c/a.xml')",
    ]));
    // Steps see each other, and the commit saves them together.
    let o = run(&[
        "\\begin d",
        &format!("\\store d c/b.xml {doc}"),
        "insert node <x/> into doc('d/c/a.xml')/a",
        "count(collection('d/c'))",
        "\\get d c/a.xml",
        "\\commit",
    ]);
    assert_eq!(
        stdout(&o),
        "transaction begun on d\n\
         (1 document changed, in the transaction)\n\
         2\n\
         <a><x/></a>\n\
         committed\n"
    );
    assert_eq!(stdout(&run(&["\\get d c/b.xml"])), "<b/>\n");
    // Rollback, and a transaction left open when the shell ends, leave
    // nothing behind.
    let o = run(&["\\begin d", "\\delete d c/b.xml", "\\rollback"]);
    assert_eq!(stdout(&o), "transaction begun on d\nrolled back\n");
    stdout(&run(&["\\begin d", "\\delete d c/b.xml"]));
    assert_eq!(stdout(&run(&["\\get d c/b.xml"])), "<b/>\n");
    // A write conflict with another open transaction ends the shell's.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut client = rt
        .block_on(urdr_client::Client::connect(&urdr_client::ConnectOptions {
            ca_pem: Some(std::fs::read(data.join("tls").join("server.crt")).unwrap()),
            ..urdr_client::ConnectOptions::new(
                &format!("localhost:{}", live.port),
                "admin",
                PASSWORD,
            )
        }))
        .unwrap();
    let mut tx = rt.block_on(client.begin("d")).unwrap();
    rt.block_on(tx.store_document("c/b.xml", urdr_client::v1::StoreMode::Upsert, b"<first/>"))
        .unwrap();
    let o = run(&["\\begin d", &format!("\\store d c/b.xml {doc}")]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("urdr:TXN0001"), "{err}");
    assert!(err.contains("the transaction is over"), "{err}");
    rt.block_on(tx.commit()).unwrap();
    assert_eq!(stdout(&run(&["\\get d c/b.xml"])), "<first/>\n");
    // Steps stay on the transaction's database.
    let o = run(&["\\begin d", "\\get other c/b.xml"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("the open transaction is on d"), "{err}");
}

#[test]
fn export_and_import_back_in_the_shell() {
    let (dir, data) = init();
    let live = serve(&data);
    let doc = dir.path().join("b.xml");
    std::fs::write(&doc, "<b/>").unwrap();
    let doc = doc.to_str().unwrap();
    let run = |statements: &[&str]| {
        let args: Vec<&str> = statements.iter().flat_map(|s| ["-c", s]).collect();
        shell(&data, live.port, &args, None)
    };
    stdout(&run(&[
        "\\create-database d",
        "\\create-collection d c",
        "\\create-collection d c:odd",
        "fn:put(<a>caf&#xE9;</a>, 'd/c/a.xml')",
        "\\create-fulltext-index d c words //a",
    ]));
    // In a transaction, \ls lists what the transaction sees.
    let o = run(&[
        "\\begin d",
        &format!("\\store d c/b.xml {doc}"),
        "\\ls d c",
        "\\rollback",
    ]);
    let out = stdout(&o);
    assert!(out.contains("c/b.xml  version"), "{out}");
    assert!(!stdout(&run(&["\\ls d c"])).contains("b.xml"));

    let export = |args: &[&std::ffi::OsStr]| {
        Command::new(BIN)
            .arg("export")
            .args(["--host", &format!("localhost:{}", live.port)])
            .arg("--ca")
            .arg(data.join("tls").join("server.crt"))
            .args(args)
            .env("URDR_PASSWORD", PASSWORD)
            .output()
            .unwrap()
    };
    let folder = dir.path().join("export");
    let o = export(&["d".as_ref(), folder.as_os_str()]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.starts_with("exported 1 document, 0 binary resources and 2 collections"),
        "{out}"
    );
    assert!(out.contains("c:odd written as c%3Aodd"), "{out}");
    assert!(
        out.contains("with 1 full-text or range index, which an import declares again"),
        "{out}"
    );
    assert_eq!(
        std::fs::read(folder.join("c/a.xml")).unwrap(),
        "<a>café</a>".as_bytes()
    );
    assert!(folder.join("c%3Aodd").is_dir());
    // Into a folder that is not empty: refused, exit code 2.
    let o = export(&["d".as_ref(), folder.as_os_str()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("not empty"));

    // Imported back at the database's top level, in a new database.
    let o = Command::new(BIN)
        .arg("import")
        .args(["--host", &format!("localhost:{}", live.port)])
        .arg("--ca")
        .arg(data.join("tls").join("server.crt"))
        .arg(&folder)
        .args(["copy", "/"])
        .env("URDR_PASSWORD", PASSWORD)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2), "the database does not exist yet");
    stdout(&run(&["\\create-database copy"]));
    let again = run(&[&format!("\\import {} copy /", folder.display())]);
    assert_eq!(
        stdout(&again).trim(),
        "stored 1 document, created 2 collections, skipped 0 files, 0 failed, declared 1 index"
    );
    assert_eq!(stdout(&run(&["\\get copy c/a.xml"])), "<a>café</a>\n");
    assert!(stdout(&run(&["\\indexes copy c"])).contains("words"));
    // Without the index settings.
    stdout(&run(&["\\create-database plain"]));
    let plain = run(&[&format!(
        "\\import {} plain / --no-indexes",
        folder.display()
    )]);
    assert_eq!(
        stdout(&plain).trim(),
        "stored 1 document, created 2 collections, skipped 0 files, 0 failed"
    );
    assert!(!stdout(&run(&["\\indexes plain c"])).contains("words"));
    assert!(stdout(&run(&["\\ls copy"])).contains("c:odd/"));

    // One collection, through the shell command.
    let one = dir.path().join("one");
    let out = stdout(&run(&[&format!("\\export d {} c", one.display())]));
    assert!(out.starts_with("exported 1 document"), "{out}");
    assert!(one.join("a.xml").is_file() && one.join("urdr-export.json").is_file());
}

#[test]
fn store_create_only_or_replace_only() {
    let (dir, data) = init();
    let live = serve(&data);
    let doc = dir.path().join("b.xml");
    std::fs::write(&doc, "<b/>").unwrap();
    let doc = doc.to_str().unwrap();
    let run = |statements: &[&str]| {
        let args: Vec<&str> = statements.iter().flat_map(|s| ["-c", s]).collect();
        shell(&data, live.port, &args, None)
    };
    stdout(&run(&["\\create-database d", "\\create-collection d c"]));
    // --replace needs a document to replace; --create one that is new.
    let o = run(&[&format!("\\store d c/b.xml {doc} --replace")]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:RES0001"));
    stdout(&run(&[&format!("\\store d c/b.xml {doc} --create")]));
    let o = run(&[&format!("\\store d c/b.xml {doc} --create")]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:RES0002"));
    stdout(&run(&[&format!("\\store d c/b.xml --replace {doc}")]));
    // The same inside a transaction, and for binary resources.
    let o = run(&[
        "\\begin d",
        &format!("\\store-binary d c/raw.bin {doc} --replace"),
    ]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("urdr:RES0001"));
    // Not both.
    let o = run(&[&format!("\\store d c/b.xml {doc} --create --replace")]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("give one of them"));
    assert_eq!(stdout(&run(&["\\get d c/b.xml"])), "<b/>\n");
}

#[test]
fn describe_schema_in_the_shell() {
    let (dir, data) = init();
    let live = serve(&data);
    let xsd = dir.path().join("letters.xsd");
    std::fs::write(
        &xsd,
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="letter">
    <xs:complexType>
      <xs:sequence><xs:element name="p" type="xs:string"/></xs:sequence>
      <xs:attribute name="status" use="required">
        <xs:simpleType><xs:restriction base="xs:token">
          <xs:enumeration value="draft"/><xs:enumeration value="sent"/>
        </xs:restriction></xs:simpleType>
      </xs:attribute>
    </xs:complexType>
  </xs:element>
</xs:schema>"#,
    )
    .unwrap();
    let doc = dir.path().join("one.xml");
    std::fs::write(
        &doc,
        r#"<letter xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="letters.xsd" status="sent"/>"#,
    )
    .unwrap();
    let run = |statements: &[String]| {
        let args: Vec<&str> = statements.iter().flat_map(|s| ["-c", s.as_str()]).collect();
        shell(&data, live.port, &args, None)
    };
    stdout(&run(&[
        "\\create-database d".into(),
        "\\create-collection d c".into(),
        format!("\\store d c/letters.xsd {}", xsd.display()),
        format!("\\store d c/one.xml {}", doc.display()),
    ]));
    let expected = "schemas: /d/c/letters.xsd\n\
                    letter (root)\n  \
                    children: p\n  \
                    attributes: status (required) = draft | sent\n\
                    p\n  \
                    text\n";
    assert_eq!(
        stdout(&run(&["\\describe-schema d c/one.xml".into()])),
        expected
    );
    // A local file, read as if stored at the path; nothing is stored.
    assert_eq!(
        stdout(&run(&[format!(
            "\\describe-schema-file {} d c/two.xml",
            doc.display()
        )])),
        expected
    );
    assert_eq!(
        stdout(&run(&[format!(
            "\\describe-schema-file {} d c/two.xml gone.xsd",
            doc.display()
        )])),
        "no outline: the schema /d/c/gone.xsd is not stored\n"
    );
}

#[test]
fn binary_resources_in_the_shell() {
    let (dir, data) = init();
    let live = serve(&data);
    let file = dir.path().join("lemmas.xq");
    std::fs::write(&file, "//lemma ! string()").unwrap();
    let back = dir.path().join("back.xq");
    let run = |statements: &[String]| {
        let args: Vec<&str> = statements.iter().flat_map(|s| ["-c", s.as_str()]).collect();
        shell(&data, live.port, &args, None)
    };
    stdout(&run(&[
        "\\create-database d".into(),
        "\\create-collection d q".into(),
        format!("\\store-binary d q/lemmas.xq {}", file.display()),
        format!("\\get d q/lemmas.xq {}", back.display()),
    ]));
    assert_eq!(std::fs::read(&back).unwrap(), b"//lemma ! string()");
    assert_eq!(
        stdout(&run(&["\\get d q/lemmas.xq".into()])),
        "//lemma ! string()\n"
    );
    // The same in a transaction.
    let other = dir.path().join("other.xq");
    std::fs::write(&other, "1 + 1").unwrap();
    stdout(&run(&[
        "\\begin d".into(),
        format!("\\store-binary d q/other.xq {}", other.display()),
        "\\commit".into(),
    ]));
    assert_eq!(stdout(&run(&["\\get d q/other.xq".into()])), "1 + 1\n");
}

#[test]
fn login_tokens_in_the_shell() {
    let (_dir, data) = init();
    let live = serve(&data);
    let run = |args: &[&str]| shell(&data, live.port, args, None);
    let made = stdout(&run(&["-c", "\\token"]));
    let token = made.lines().next().unwrap().to_owned();
    assert_eq!(token.len(), 43, "{made}");
    assert!(made.contains("valid for 60 minutes"), "{made}");

    // With URDR_TOKEN the shell logs in with the token; the password is
    // not used (here it is wrong).
    let with_token = |command: &str| {
        Command::new(BIN)
            .arg("shell")
            .args(["--host", &format!("localhost:{}", live.port)])
            .arg("--ca")
            .arg(data.join("tls").join("server.crt"))
            .args(["-c", command])
            .env("URDR_PASSWORD", "not the password")
            .env("URDR_TOKEN", &token)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    assert_eq!(stdout(&with_token("1 + 1")), "2\n");
    stdout(&with_token(&format!("\\revoke-token {token}")));
    let refused = with_token("1 + 1");
    assert!(!refused.status.success());
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(err.contains("AUTH0001"), "{err}");
}

/// Index administration from the shell (decision `index-admin`): range
/// and full-text indexes declared, listed and dropped, and the value
/// index switched off and on.
#[test]
fn indexes_in_the_shell() {
    let (_dir, data) = init();
    let live = serve(&data);
    let run = |commands: &[&str]| {
        let args: Vec<&str> = commands.iter().flat_map(|c| ["-c", c]).collect();
        shell(&data, live.port, &args, None)
    };
    stdout(&run(&[
        "\\create-database d",
        "\\create-collection d c",
        "\\create-range-index d c dates //entry date:@date string[http://www.w3.org/2013/collation/UCA?lang=cs]:form/orth",
        "\\create-fulltext-index d c entries //entry skip=note language=en",
        "\\value-index d c off",
    ]));
    assert_eq!(
        stdout(&run(&["\\indexes d c"])),
        "c: value index off\n  full-text entries: //entry; skip note; language en\n  \
         range dates: //entry by date:@date \
         string[http://www.w3.org/2013/collation/UCA?lang=cs]:form/orth\n"
    );
    let taken = run(&["\\create-range-index d c dates //entry integer:@n"]);
    assert!(!taken.status.success());
    assert!(String::from_utf8_lossy(&taken.stderr).contains("RES0002"));
    let bad = run(&["\\create-range-index d c n //entry number:@n"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("TYPE:EXPR"));

    stdout(&run(&[
        "\\value-index d c on",
        "\\drop-range-index d c dates",
        "\\drop-fulltext-index d c entries",
    ]));
    assert_eq!(stdout(&run(&["\\indexes d c"])), "c: value index on\n");
}

#[test]
fn backups_go_off_the_machine_and_come_back() {
    let (dir, data) = init();
    let live = serve(&data);
    let run = |args: &[&str]| shell(&data, live.port, args, None);
    stdout(&run(&[
        "-c",
        "\\create-database d",
        "-c",
        "\\create-collection d c",
        "-c",
        &format!("\\store d c/a.xml {FIXTURE}"),
    ]));
    let made = stdout(&run(&["-c", "\\backup d"]));
    let id = made["backed up d as ".len()..]
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    let folder = dir.path().join("in-shell");
    let folder_arg = folder.to_str().unwrap();
    let got = stdout(&run(&[
        "-c",
        &format!("\\download-backup d {id} {folder_arg}"),
    ]));
    assert!(
        got.starts_with(&format!("downloaded backup {id} of d to {folder_arg}: ")),
        "{got}"
    );
    assert!(folder.join("backup.json").is_file() && folder.join("database").is_dir());
    let up = stdout(&run(&["-c", &format!("\\upload-backup {folder_arg} e")]));
    assert!(
        up.starts_with(&format!("uploaded backup {id} of e, taken ")),
        "{up}"
    );
    stdout(&run(&["-c", &format!("\\restore e {id} e")]));
    assert_eq!(stdout(&run(&["-c", "\\ls e"])), "c/\n");

    let urdr = |args: &[&std::ffi::OsStr]| {
        Command::new(BIN)
            .arg(args[0])
            .args(["--host", &format!("localhost:{}", live.port)])
            .arg("--ca")
            .arg(data.join("tls").join("server.crt"))
            .args(&args[1..])
            .env("URDR_PASSWORD", PASSWORD)
            .output()
            .unwrap()
    };
    // `urdr backup` backs up now and downloads; --id takes one there is.
    let now = dir.path().join("now");
    let o = urdr(&["backup".as_ref(), "d".as_ref(), now.as_os_str()]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let out = stdout(&o);
    let mut lines = out.lines();
    assert!(
        lines.next().unwrap().starts_with("backed up d as "),
        "{out}"
    );
    assert!(
        lines.next().unwrap().starts_with("downloaded backup "),
        "{out}"
    );
    let older = dir.path().join("older");
    let o = urdr(&[
        "backup".as_ref(),
        "--id".as_ref(),
        id.as_ref(),
        "d".as_ref(),
        older.as_os_str(),
    ]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(stdout(&o).starts_with(&format!("downloaded backup {id} of d")));
    let o = urdr(&["backup".as_ref(), "d".as_ref(), older.as_os_str()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("not empty"));

    let o = urdr(&["upload-backup".as_ref(), older.as_os_str(), "f".as_ref()]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(stdout(&o).starts_with(&format!("uploaded backup {id} of f")));
    std::fs::write(older.join("stray.txt"), "x").unwrap();
    let o = urdr(&["upload-backup".as_ref(), older.as_os_str(), "f".as_ref()]);
    assert_eq!(o.status.code(), Some(2));
    let listed = stdout(&run(&["-c", "\\backups f"]));
    assert_eq!(listed.lines().count(), 1, "{listed}");
}

#[test]
fn backups_in_the_shell() {
    let (_dir, data) = init();
    let live = serve(&data);
    let run = |args: &[&str]| shell(&data, live.port, args, None);
    stdout(&run(&[
        "-c",
        "\\create-database d",
        "-c",
        "\\create-collection d c",
        "-c",
        &format!("\\store d c/a.xml {FIXTURE}"),
    ]));
    let made = stdout(&run(&["-c", "\\backup d"]));
    assert!(made.starts_with("backed up d as "), "{made}");
    let id = made["backed up d as ".len()..]
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    let listed = stdout(&run(&["-c", "\\backups"]));
    assert!(listed.starts_with(&format!("d {id}  ")), "{listed}");
    assert_eq!(stdout(&run(&["-c", "\\backups other"])), "no backups\n");

    stdout(&run(&["-c", &format!("\\restore d {id} copy")]));
    assert_eq!(stdout(&run(&["-c", "\\ls"])), "copy\nd\n");
    stdout(&run(&["-c", &format!("\\delete-backup d {id}")]));
    assert_eq!(stdout(&run(&["-c", "\\backups"])), "no backups\n");
    let refused = run(&["-c", &format!("\\delete-backup d {id}")]);
    assert!(!refused.status.success());
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(err.contains("RES0001"), "{err}");
}

#[test]
fn log_metrics_and_schema_sites_in_the_shell() {
    let (_dir, data) = init();
    let live = serve(&data);
    let run = |args: &[&str]| shell(&data, live.port, args, None);
    stdout(&run(&["-c", "\\create-database d", "-c", "1 + 1"]));

    // The newest entries, oldest first: this connection's login is last.
    let log = stdout(&run(&["-c", "\\log 3"]));
    let lines: Vec<&str> = log.lines().collect();
    assert!(
        lines[0].contains(" admin@127.0.0.1 CreateDatabase d: ok"),
        "{log}"
    );
    assert!(lines[1].contains(" Execute: ok in "), "{log}");
    assert!(lines[1].ends_with(", 1 items"), "{log}");
    assert_eq!(lines[2], "    1 + 1", "{log}");
    assert!(lines[3].contains(" login "), "{log}");
    let first: u64 = lines[0].split(' ').next().unwrap().parse().unwrap();
    let after = stdout(&run(&["-c", &format!("\\log after {first}")]));
    assert!(
        after.lines().next().unwrap().contains(" Execute: ok"),
        "{after}"
    );
    let usage = run(&["-c", "\\log some"]);
    assert!(!usage.status.success());

    let metrics = stdout(&run(&["-c", "\\metrics"]));
    assert!(metrics.starts_with("server "), "{metrics}");
    assert!(metrics.contains("\nCreateDatabase "), "{metrics}");
    assert!(metrics.contains("\ndatabase d: "), "{metrics}");
    assert!(metrics.contains(" of it log\n"), "{metrics}");
    assert!(!metrics.contains("takes no changes"), "{metrics}");
    assert!(metrics.contains("\ndisk of the databases: "), "{metrics}");
    assert!(metrics.contains("\ndisk of the backups: "), "{metrics}");
    #[cfg(target_os = "linux")]
    assert!(metrics.contains("\nmemory: "), "{metrics}");

    assert_eq!(
        stdout(&run(&["-c", "\\schemas"])),
        "sites from the configuration: none\nsites added: none\nno copies\n"
    );
    assert_eq!(
        stdout(&run(&["-c", "\\add-schema-site tei-c.org"])),
        "sites from the configuration: none\nsites added: tei-c.org\nno copies\n"
    );
    assert_eq!(
        stdout(&run(&["-c", "\\refresh-schemas"])),
        "sites from the configuration: none\nsites added: tei-c.org\nno copies\n"
    );
    let refused = run(&["-c", "\\forget-schemas https://tei-c.org/none.rng"]);
    assert!(!refused.status.success());
    assert_eq!(
        stdout(&run(&["-c", "\\remove-schema-site tei-c.org"])),
        "sites from the configuration: none\nsites added: none\nno copies\n"
    );
}

/// `\\max-query-cores` shows and sets the most threads one query may use
/// (decision `kept-limits`): the server keeps the number over a restart,
/// and a number of the configuration holds over it.
#[test]
fn administrators_set_the_threads_of_a_query_in_the_shell() {
    let (_dir, data) = init();
    let default = urdr_engine::QueryLimits::default()
        .threads()
        .map_or(1, std::num::NonZeroUsize::get);
    let kept = "a query may use 2 threads  set by an administrator";
    {
        let live = serve(&data);
        let run = |args: &[&str]| shell(&data, live.port, args, None);
        assert_eq!(
            stdout(&run(&["-c", "\\max-query-cores"])),
            format!(
                "a query may use {default} threads  the default: the machine's cores, \
                 up to 4 (at most 64 can be set)\n"
            )
        );
        assert_eq!(
            stdout(&run(&["-c", "\\max-query-cores 2"])),
            format!("{kept} (default {default}, at most 64)\n")
        );
        for (wrong, why) in [("65", "RES0003"), ("0", "RES0003"), ("many", "usage")] {
            let refused = run(&["-c", &format!("\\max-query-cores {wrong}")]);
            assert!(!refused.status.success(), "{wrong}");
            let err = String::from_utf8_lossy(&refused.stderr);
            assert!(err.contains(why), "{wrong}: {err}");
        }
    }
    {
        // After a restart the number still holds.
        let live = serve(&data);
        let run = |args: &[&str]| shell(&data, live.port, args, None);
        assert_eq!(
            stdout(&run(&["-c", "\\max-query-cores"])),
            format!("{kept} (default {default}, at most 64)\n")
        );
    }
    {
        // The configuration names a number: it holds and cannot be
        // changed from here, and the kept one waits.
        let live = serve_with(&data, &["--max-query-cores".as_ref(), "3".as_ref()]);
        let run = |args: &[&str]| shell(&data, live.port, args, None);
        let configured = "a query may use 3 threads  set in the server's configuration, and only changed there\n";
        assert_eq!(
            stdout(&run(&["-c", "\\max-query-cores"])),
            format!(
                "{configured}an administrator's 2 is kept, and holds once the configuration \
                 names none\n"
            )
        );
        let refused = run(&["-c", "\\max-query-cores 5"]);
        assert!(!refused.status.success());
        let err = String::from_utf8_lossy(&refused.stderr);
        assert!(err.contains("PERM0001"), "{err}");
        assert_eq!(
            stdout(&run(&["-c", "\\max-query-cores default"])),
            configured
        );
    }
}

#[test]
fn administrators_open_folders_and_hosts_in_the_shell() {
    let (dir, data) = init();
    let editions = dir.path().canonicalize().unwrap().join("editions");
    std::fs::create_dir_all(editions.join("letters")).unwrap();
    let live = serve_with(
        &data,
        &["--allow-folder-root".as_ref(), editions.as_os_str()],
    );
    let run = |args: &[&str]| shell(&data, live.port, args, None);
    let root = editions.display();
    assert_eq!(
        stdout(&run(&["-c", "\\sandbox"])),
        format!("folder root {root}  administrators may open folders under it\n")
    );
    let letters = editions.join("letters");
    let letters = letters.display();
    assert_eq!(
        stdout(&run(&["-c", &format!("\\open-folder {letters} write")])),
        format!(
            "folder {letters}  read and write, added\n\
             folder root {root}  administrators may open folders under it\n"
        )
    );
    assert_eq!(
        stdout(&run(&["-c", "\\open-host *.example.org"])),
        format!(
            "folder {letters}  read and write, added\n\
             host *.example.org  added\n\
             folder root {root}  administrators may open folders under it\n"
        )
    );
    let refused = run(&["-c", &format!("\\open-folder {}", dir.path().display())]);
    assert!(!refused.status.success());
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(err.contains("RES0003"), "{err}");
    stdout(&run(&["-c", &format!("\\close-folder {letters}")]));
    assert_eq!(
        stdout(&run(&["-c", "\\close-host *.example.org"])),
        format!("folder root {root}  administrators may open folders under it\n")
    );
}
