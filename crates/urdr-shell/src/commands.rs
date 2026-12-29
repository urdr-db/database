//! Backslash commands.

use std::io::Write;

use urdr_client::{ClientError, Grant, Holder, Listing, Privilege, v1};

use crate::{Next, Shell, output_method, output_method_name};

/// Every command, with its arguments and what it does, for `\help` and
/// completion.
pub(crate) const COMMANDS: &[(&str, &str, &str)] = &[
    ("help", "", "list the commands"),
    ("quit", "", "leave the shell (also \\q)"),
    (
        "context",
        "[DB PATH | off]",
        "run queries against a stored document, or show it",
    ),
    (
        "format",
        "[auto | xml | json | adaptive | text | html | xhtml]",
        "set or show the output method",
    ),
    (
        "language",
        "[xquery | xpath] [VERSION]",
        "run queries as XQuery or XPath, optionally of a version such as 3.1, or show it",
    ),
    (
        "serialize",
        "[NAME [VALUE | off]]",
        "set a serialization parameter such as indent no for every query, show or drop it, or list them",
    ),
    (
        "raw",
        "[on | off]",
        "print results exactly as sent, without indenting",
    ),
    (
        "explain",
        "QUERY",
        "show the plan QUERY would run with, without running it",
    ),
    ("timing", "[on | off]", "show how long each query took"),
    (
        "assertions",
        "[on | off]",
        "check xsl:assert instructions when stylesheets run (off by default)",
    ),
    (
        "http-schemas",
        "[on | off]",
        "let the server download schemas on plain http: (read the warning first)",
    ),
    (
        "bind",
        "[NAME [as TYPE] VALUE]",
        "give a query's external variable a value (the rest of the line), or list them",
    ),
    (
        "unbind",
        "[NAME]",
        "forget a variable's value, or all of them",
    ),
    (
        "timeout",
        "[MS]",
        "stop queries after MS milliseconds; 0 means no limit",
    ),
    (
        "cores",
        "[N]",
        "run queries and stylesheets on at most N threads; 0 means the server's number",
    ),
    (
        "ls",
        "[DB [PATH]]",
        "list databases, or what is in a database or collection",
    ),
    ("create-database", "NAME", "create a database"),
    (
        "drop-database",
        "NAME",
        "drop a database with everything in it",
    ),
    ("create-collection", "DB PATH", "create a collection"),
    (
        "drop-collection",
        "DB PATH",
        "drop a collection with everything in it",
    ),
    (
        "store",
        "DB PATH FILE [VERSION] [--create|--replace]",
        "store a file as a document, replacing one that exists; with VERSION (see ls), only if it is still at that version; --create only if none exists, --replace only if one does",
    ),
    (
        "store-binary",
        "DB PATH FILE [VERSION] [--create|--replace]",
        "store a file byte for byte as a binary resource, replacing what is there; with VERSION, only if it is still at that version; --create or --replace as for \\store",
    ),
    (
        "get",
        "DB PATH [FILE]",
        "print a stored document or binary resource, or save it to FILE",
    ),
    (
        "delete",
        "DB PATH [VERSION]",
        "delete a document; with VERSION, only if it is still at that version",
    ),
    (
        "begin",
        "DB",
        "begin a transaction: queries, store, get and delete then run in it",
    ),
    ("commit", "", "save everything the transaction did, at once"),
    ("rollback", "", "throw away everything the transaction did"),
    (
        "transform",
        "DB STYLESHEET [SOURCE] [NAME=VALUE ...] [--OPTION ...]",
        "run an XSLT stylesheet and print the result; options: --source DB PATH, --source-file FILE, --stylesheet-file FILE, --template NAME, --mode NAME, --bound",
    ),
    (
        "transform-save",
        "FOLDER DB STYLESHEET [SOURCE] [NAME=VALUE ...] [--OPTION ...]",
        "like transform, and save the stylesheet's result documents in FOLDER",
    ),
    (
        "validate",
        "DB PATH [SCHEMA]",
        "check a stored document against the XML Schema it names, or SCHEMA",
    ),
    (
        "validate-file",
        "FILE DB PATH [SCHEMA]",
        "check a local file as if stored at PATH, without storing it",
    ),
    (
        "describe-schema",
        "DB PATH [SCHEMA]",
        "list what a stored document's schema allows: elements, attributes, values",
    ),
    (
        "describe-schema-file",
        "FILE DB PATH [SCHEMA]",
        "the same for a local file, read as if stored at PATH",
    ),
    (
        "import",
        "SOURCE DB COLLECTION [--all] [--no-indexes]",
        "store a file, or a folder's XML and query files with sub-folders as sub-collections; --all keeps every file, others as binary; an export's folder as it was exported, with its indexes unless --no-indexes; COLLECTION / is the database's top level",
    ),
    (
        "export",
        "DB FOLDER [COLLECTION]",
        "write a database, or one collection, into a new or empty folder as plain XML and binary files, read at one moment, with its index settings",
    ),
    (
        "compact",
        "DB",
        "copy a database, packed, into fresh files so it takes less disk space",
    ),
    (
        "check",
        "DB",
        "compare every index of a database with its documents and list what does not match; changes nothing",
    ),
    (
        "indexes",
        "DB [COLLECTION]",
        "list the value, full-text and range indexes of a collection, or of all",
    ),
    (
        "create-range-index",
        "DB COLLECTION NAME TARGET TYPE:EXPR ...",
        "declare a range index: nodes of TARGET keyed by each EXPR as TYPE (string, string[COLLATION], integer, decimal, double, date, datetime, boolean)",
    ),
    (
        "drop-range-index",
        "DB COLLECTION NAME",
        "drop a range index",
    ),
    (
        "create-fulltext-index",
        "DB COLLECTION NAME UNIT ... [skip=E,..] [inline=E,..] [inline-only=E,..] [language=cs|la|en] [no-latin-rules] [lemmas]",
        "declare a full-text index whose search results are the UNIT paths",
    ),
    (
        "drop-fulltext-index",
        "DB COLLECTION NAME",
        "drop a full-text index",
    ),
    (
        "value-index",
        "DB COLLECTION on|off",
        "turn a collection's value index on or off",
    ),
    (
        "reindex",
        "DB COLLECTION",
        "build the value indexes an import cut short left off",
    ),
    (
        "backup",
        "DB",
        "back up a database into the server's backups folder",
    ),
    (
        "backups",
        "[DB]",
        "list the backups you may see, of DB or of every database",
    ),
    (
        "restore",
        "DB ID NAME",
        "create database NAME from backup ID of DB (NAME must not exist)",
    ),
    ("delete-backup", "DB ID", "delete backup ID of DB"),
    (
        "download-backup",
        "DB ID FOLDER",
        "copy backup ID of DB from the server into a new or empty local FOLDER (administrators)",
    ),
    (
        "upload-backup",
        "FOLDER DB",
        "copy a downloaded backup from local FOLDER to the server as a backup of DB, to restore (administrators)",
    ),
    (
        "log",
        "[N | all | after ID]",
        "show the newest N entries of the server log (20), all it keeps, or those after ID",
    ),
    (
        "metrics",
        "",
        "show what the server has counted: connections, requests, sizes",
    ),
    (
        "max-query-cores",
        "[N|default]",
        "show or set the most threads one query may use on this server (administrators)",
    ),
    (
        "sandbox",
        "",
        "list the folders and hosts queries may reach, and the folder roots",
    ),
    (
        "open-folder",
        "DIR [write]",
        "let queries read DIR, a folder under a folder root (and write in it with write)",
    ),
    (
        "close-folder",
        "DIR",
        "close a folder opened with open-folder",
    ),
    (
        "open-host",
        "PATTERN",
        "let queries fetch from PATTERN (example.org, *.example.org[:PORT], http://name)",
    ),
    (
        "close-host",
        "PATTERN",
        "close a host opened with open-host",
    ),
    (
        "schemas",
        "",
        "list the sites schemas are downloaded from and the copies kept",
    ),
    (
        "add-schema-site",
        "SITE",
        "let schemas be downloaded from SITE (tei-c.org, *.example.org[:PORT])",
    ),
    (
        "remove-schema-site",
        "SITE",
        "remove a site added with add-schema-site",
    ),
    (
        "refresh-schemas",
        "[URL ...]",
        "download the copies at URL again, or every copy",
    ),
    (
        "forget-schemas",
        "URL ...",
        "remove the copies at URL; the next use downloads them again",
    ),
    ("whoami", "", "show your user, roles and grants"),
    (
        "token",
        "",
        "make a login token: set URDR_TOKEN to it to log in without the password",
    ),
    ("revoke-token", "TOKEN", "end a login token"),
    ("users", "", "list users with their roles and own grants"),
    ("roles", "", "list roles with their grants"),
    (
        "create-user",
        "NAME",
        "create a user; asks for the password",
    ),
    (
        "password",
        "[NAME]",
        "change a password (your own without NAME)",
    ),
    ("drop-user", "NAME", "drop a user"),
    ("create-role", "NAME", "create a role"),
    ("drop-role", "NAME", "drop a role"),
    ("add-role", "USER ROLE", "give a user a role"),
    ("remove-role", "USER ROLE", "take a role from a user"),
    (
        "grant",
        "PRIVILEGE [DB[/COLLECTION]] to role|user NAME",
        "grant read, write, manage, create-database, manage-users, files, network or processes",
    ),
    (
        "revoke",
        "PRIVILEGE [DB[/COLLECTION]] from role|user NAME",
        "take a grant away",
    ),
];

fn usage(name: &str) -> ClientError {
    let args = COMMANDS
        .iter()
        .find(|(n, ..)| *n == name)
        .map_or("", |(_, a, _)| a);
    ClientError::Config(format!("usage: \\{name} {args}").trim_end().to_owned())
}

fn on_off(name: &str, arg: Option<&str>, current: bool) -> Result<bool, ClientError> {
    match arg {
        None => Ok(current),
        Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(_) => Err(usage(name)),
    }
}

/// Runs `line`, the text after the backslash.
/// `\begin`, `\commit` and `\rollback`, and while a transaction is open,
/// `\store`, `\get` and `\delete` as its steps. `None` for every other
/// command.
fn transaction_command(
    shell: &mut Shell,
    name: &str,
    args: &[&str],
    mode: v1::StoreMode,
    out: &mut dyn Write,
) -> Result<Option<Next>, ClientError> {
    let open = shell.settings.txn.clone();
    let rt = &shell.runtime;
    match (name, args, open) {
        ("begin", [db], None) => {
            let id = rt.block_on(shell.client.begin(db))?.id();
            shell.settings.txn = Some((id, (*db).to_owned()));
            writeln!(out, "transaction begun on {db}")?;
        }
        ("begin", [_], Some((_, db))) => {
            return Err(ClientError::Config(format!(
                "a transaction on {db} is open; \\commit or \\rollback it first"
            )));
        }
        ("commit" | "rollback", [], None) => {
            return Err(ClientError::Config("no transaction is open".into()));
        }
        ("commit", [], Some((id, db))) => {
            shell.settings.txn = None;
            rt.block_on(shell.client.transaction(id, &db).commit())?;
            writeln!(out, "committed")?;
        }
        ("rollback", [], Some((id, db))) => {
            shell.settings.txn = None;
            rt.block_on(shell.client.transaction(id, &db).rollback())?;
            writeln!(out, "rolled back")?;
        }
        ("store", [d, p, file, version @ ..], Some((id, db))) if version.len() <= 1 => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            same_database(d, &db)?;
            let expected = version.first().copied();
            let stored = rt.block_on(
                shell
                    .client
                    .transaction(id, &db)
                    .store_document_if(p, mode, &data, expected),
            );
            shell.step_ended(stored)?;
        }
        ("store-binary", [d, p, file, version @ ..], Some((id, db))) if version.len() <= 1 => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            same_database(d, &db)?;
            let expected = version.first().copied();
            let stored = rt.block_on(
                shell
                    .client
                    .transaction(id, &db)
                    .store_binary_if(p, mode, &data, expected),
            );
            shell.step_ended(stored)?;
        }
        ("get", [d, p, file @ ..], Some((id, db))) if file.len() <= 1 => {
            same_database(d, &db)?;
            let got = rt.block_on(shell.client.transaction(id, &db).retrieve_document(p));
            let data = shell.step_ended(got)?;
            match file.first() {
                Some(file) => std::fs::write(file, data)
                    .map_err(|e| ClientError::Config(format!("{file}: {e}")))?,
                None => {
                    out.write_all(&data)?;
                    if !data.ends_with(b"\n") {
                        writeln!(out)?;
                    }
                }
            }
        }
        ("ls", [d, p @ ..], Some((id, db))) if p.len() <= 1 && *d == db => {
            let p = p.first().map_or("", |p| p.trim_matches('/'));
            let listed = rt.block_on(shell.client.transaction(id, &db).list_collection(p));
            print_listing(&shell.step_ended(listed)?, p, out)?;
        }
        ("delete", [d, p, version @ ..], Some((id, db))) if version.len() <= 1 => {
            same_database(d, &db)?;
            let expected = version.first().copied();
            let deleted = rt.block_on(
                shell
                    .client
                    .transaction(id, &db)
                    .delete_document_if(p, expected),
            );
            shell.step_ended(deleted)?;
        }
        _ => return Ok(None),
    }
    Ok(Some(Next::Continue))
}

/// Refuses a step on another database than the open transaction's.
/// Takes `--create` or `--replace` out of a `\\store` or `\\store-binary`
/// line and says how to store: create only, replace only, or (without
/// either) create or replace.
fn store_mode(words: &mut Vec<&str>) -> Result<v1::StoreMode, ClientError> {
    if !matches!(words.first(), Some(&("store" | "store-binary"))) {
        return Ok(v1::StoreMode::Upsert);
    }
    let create = words.contains(&"--create");
    let replace = words.contains(&"--replace");
    words.retain(|w| *w != "--create" && *w != "--replace");
    match (create, replace) {
        (true, true) => Err(ClientError::Config(
            "--create stores only a new document and --replace only over one; give one of them"
                .into(),
        )),
        (true, false) => Ok(v1::StoreMode::Create),
        (false, true) => Ok(v1::StoreMode::Replace),
        (false, false) => Ok(v1::StoreMode::Upsert),
    }
}

fn same_database(named: &str, open: &str) -> Result<(), ClientError> {
    if named == open {
        Ok(())
    } else {
        Err(ClientError::Config(format!(
            "the open transaction is on {open}, not {named}; \\commit or \\rollback it first"
        )))
    }
}

pub(crate) fn run(shell: &mut Shell, line: &str, out: &mut dyn Write) -> Result<Next, ClientError> {
    let mut words: Vec<&str> = line.split_whitespace().collect();
    let mode = store_mode(&mut words)?;
    let Some((&name, args)) = words.split_first() else {
        return Err(ClientError::Config("empty command; try \\help".into()));
    };
    if name == "explain" {
        // The rest of the line is the query, with or without a final ';'.
        let rest = line.trim_start()[name.len()..].trim();
        let query = crate::split::complete_query(rest).unwrap_or(rest);
        if query.is_empty() {
            return Err(usage("explain"));
        }
        let plan = shell
            .runtime
            .block_on(shell.client.explain(&shell.query_for(query)))?;
        writeln!(out, "{}", plan.trim_end())?;
        return Ok(Next::Continue);
    }
    if name == "bind" {
        // The rest of the line is the value, spaces and all.
        let rest = line.trim_start()[name.len()..].trim();
        crate::bind::bind(&mut shell.settings.variables, rest, out)?;
        return Ok(Next::Continue);
    }
    if let Some(next) = transaction_command(shell, name, args, mode, out)? {
        return Ok(next);
    }
    let rt = &shell.runtime;
    let client = &mut shell.client;
    let s = &mut shell.settings;
    match (name, args) {
        ("help" | "?", _) => {
            for (n, a, what) in COMMANDS {
                let call = format!("\\{n} {a}");
                writeln!(out, "  {:<50} {what}", call.trim_end())?;
            }
            writeln!(
                out,
                "Anything else is an XQuery query, ended by ';' at the end of a line."
            )?;
        }
        ("quit" | "q" | "exit", []) => return Ok(Next::Quit),
        ("context", []) => match &s.context {
            Some((db, path)) => writeln!(out, "context: {db} {path}")?,
            None => writeln!(out, "no context document")?,
        },
        ("context", ["off"]) => s.context = None,
        ("context", [db, path]) => s.context = Some(((*db).into(), (*path).into())),
        ("format", []) => writeln!(out, "{}", output_method_name(s.method))?,
        ("format", [f]) => {
            s.method = output_method(f).ok_or_else(|| usage("format"))?;
        }
        ("language", []) => {
            let name = query_language_name(s.language);
            match s.language_version.as_str() {
                "" => writeln!(out, "{name}")?,
                v => writeln!(out, "{name} {v}")?,
            }
        }
        ("language", [l, version @ ..]) if version.len() <= 1 => {
            s.language = match *l {
                "xquery" => v1::QueryLanguage::Xquery,
                "xpath" => v1::QueryLanguage::Xpath,
                _ => return Err(usage("language")),
            };
            s.language_version = version.first().map_or_else(String::new, |v| (*v).into());
        }
        ("serialize", []) => {
            if s.serialization.is_empty() {
                writeln!(out, "no serialization parameters set")?;
            }
            for (name, value) in &s.serialization {
                writeln!(out, "{name} = {value}")?;
            }
        }
        ("serialize", [name]) => match s.serialization.iter().find(|(n, _)| n == name) {
            Some((n, v)) => writeln!(out, "{n} = {v}")?,
            None => writeln!(out, "{name} is not set")?,
        },
        ("serialize", [name, rest @ ..]) => {
            // Only the latest value of a name is kept, and sent.
            s.serialization.retain(|(n, _)| n != name);
            if rest != ["off"] {
                s.serialization.push(((*name).into(), rest.join(" ")));
            }
        }
        ("raw", a) if a.len() <= 1 => {
            s.raw = on_off("raw", a.first().copied(), s.raw)?;
            writeln!(out, "raw output is {}", if s.raw { "on" } else { "off" })?;
        }
        ("timing", a) if a.len() <= 1 => {
            s.timing = on_off("timing", a.first().copied(), s.timing)?;
            writeln!(out, "timing is {}", if s.timing { "on" } else { "off" })?;
        }
        ("assertions", a) if a.len() <= 1 => {
            s.assertions = on_off("assertions", a.first().copied(), s.assertions)?;
            let state = if s.assertions { "on" } else { "off" };
            writeln!(out, "xsl:assert checks are {state}")?;
        }
        ("http-schemas", a) if a.len() <= 1 => {
            let on = on_off(
                "http-schemas",
                a.first().copied(),
                client.allows_http_schemas(),
            )?;
            client.set_allow_http_schemas(on);
            if on {
                writeln!(out, "{HTTP_WARNING}")?;
            }
            writeln!(
                out,
                "plain http schema downloads are {}",
                if on { "on" } else { "off" }
            )?;
        }
        ("unbind", a) => crate::bind::unbind(&mut s.variables, a)?,
        ("timeout", []) => writeln!(out, "{} ms", s.timeout_ms)?,
        ("timeout", [ms]) => s.timeout_ms = ms.parse().map_err(|_| usage("timeout"))?,
        ("cores", []) => match s.cores {
            0 => writeln!(out, "the server's number")?,
            n => writeln!(out, "{n}")?,
        },
        ("cores", [n]) => s.cores = n.parse().map_err(|_| usage("cores"))?,
        ("ls", []) => {
            for d in rt.block_on(client.list_databases())? {
                writeln!(out, "{d}")?;
            }
        }
        ("ls", [d]) => print_listing(&rt.block_on(client.list_collection(d, ""))?, "", out)?,
        ("ls", [d, p]) => {
            let p = p.trim_matches('/');
            print_listing(&rt.block_on(client.list_collection(d, p))?, p, out)?;
        }
        ("create-database", [n]) => rt.block_on(client.create_database(n))?,
        ("drop-database", [n]) => rt.block_on(client.drop_database(n))?,
        ("create-collection", [d, p]) => rt.block_on(client.create_collection(d, p))?,
        ("drop-collection", [d, p]) => rt.block_on(client.drop_collection(d, p))?,
        ("store", [d, p, file, version @ ..]) if version.len() <= 1 => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            let expected = version.first().copied();
            rt.block_on(client.store_document_if(d, p, mode, &data, expected))?;
        }
        ("store-binary", [d, p, file, version @ ..]) if version.len() <= 1 => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            let expected = version.first().copied();
            rt.block_on(client.store_binary_if(d, p, mode, &data, expected))?;
        }
        ("get", [d, p]) => {
            let data = rt.block_on(client.retrieve_document(d, p))?;
            out.write_all(&data)?;
            if !data.ends_with(b"\n") {
                writeln!(out)?;
            }
        }
        ("get", [d, p, file]) => {
            let data = rt.block_on(client.retrieve_document(d, p))?;
            std::fs::write(file, data).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
        }
        ("delete", [d, p]) => rt.block_on(client.delete_document(d, p))?,
        ("delete", [d, p, version]) => {
            rt.block_on(client.delete_document_if(d, p, Some(version)))?;
        }
        ("transform", [d, sheet, rest @ ..]) => {
            let results = run_transform(client, rt, &transform_args(d, sheet, rest, s)?, out)?;
            print_transform(&results, None, out)?;
        }
        ("transform-save", [folder, d, sheet, rest @ ..]) => {
            let results = run_transform(client, rt, &transform_args(d, sheet, rest, s)?, out)?;
            print_transform(&results, Some(std::path::Path::new(folder)), out)?;
        }
        ("validate", [d, p, schema @ ..]) if schema.len() <= 1 => {
            let p = p.trim_matches('/');
            let data = rt.block_on(client.retrieve_document(d, p))?;
            let schema = schema.first().copied().unwrap_or("");
            print_report(&rt.block_on(client.validate(d, p, &data, schema))?, out)?;
        }
        ("validate-file", [file, d, p, schema @ ..]) if schema.len() <= 1 => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            let schema = schema.first().copied().unwrap_or("");
            let p = p.trim_matches('/');
            print_report(&rt.block_on(client.validate(d, p, &data, schema))?, out)?;
        }
        ("describe-schema", [d, p, schema @ ..]) if schema.len() <= 1 => {
            let p = p.trim_matches('/');
            let data = rt.block_on(client.retrieve_document(d, p))?;
            let schema = schema.first().copied().unwrap_or("");
            print_outline(
                &rt.block_on(client.describe_schema(d, p, &data, schema))?,
                out,
            )?;
        }
        ("describe-schema-file", [file, d, p, schema @ ..]) if schema.len() <= 1 => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            let schema = schema.first().copied().unwrap_or("");
            let p = p.trim_matches('/');
            print_outline(
                &rt.block_on(client.describe_schema(d, p, &data, schema))?,
                out,
            )?;
        }
        ("import", [source, d, c, flags @ ..]) => {
            let mut options = urdr_client::ImportOptions::default();
            for flag in flags {
                match *flag {
                    "--all" => options.files = urdr_client::ImportFiles::All,
                    "--no-indexes" => options.skip_indexes = true,
                    _ => return Err(usage("import")),
                }
            }
            let report =
                rt.block_on(client.import_with(std::path::Path::new(source), d, c, options))?;
            crate::print_report(&report, out)?;
            if let Some(r) = &report.compacted {
                crate::print_compacted(d, r, out)?;
            }
            if let Some((path, e)) = report.failed.first() {
                return Err(ClientError::Config(format!(
                    "{} of the files or folders failed, the first {}: {e}",
                    report.failed.len(),
                    path.display()
                )));
            }
        }
        ("export", [d, folder, c @ ..]) if c.len() <= 1 => {
            let c = c.first().copied().unwrap_or("");
            let report = rt.block_on(client.export(d, c, std::path::Path::new(folder)))?;
            crate::print_export(&report, out)?;
        }
        ("compact", [d]) => {
            let report = rt.block_on(client.compact_database(d))?;
            crate::print_compacted(d, &report, out)?;
        }
        ("check", [d]) => {
            let report = rt.block_on(client.check_indexes(d))?;
            crate::print_checked(d, &report, out)?;
        }
        ("indexes", [d]) => print_indexes(&rt.block_on(client.list_indexes(d, ""))?, out)?,
        ("indexes", [d, c]) => print_indexes(&rt.block_on(client.list_indexes(d, c))?, out)?,
        ("reindex", [d, c]) => rt.block_on(client.build_value_indexes(d, c))?,
        ("create-range-index", [d, c, n, target, fields @ ..]) if !fields.is_empty() => {
            let index = v1::CreateRangeIndex {
                database: (*d).into(),
                collection: (*c).into(),
                name: (*n).into(),
                target: (*target).into(),
                fields: fields
                    .iter()
                    .map(|f| range_field(f))
                    .collect::<Result<_, _>>()?,
            };
            rt.block_on(client.create_range_index(index))?;
        }
        ("drop-range-index", [d, c, n]) => rt.block_on(client.drop_range_index(d, c, n))?,
        ("create-fulltext-index", [d, c, n, rest @ ..]) => {
            let index = fulltext_index(d, c, n, rest)?;
            rt.block_on(client.create_fulltext_index(index))?;
        }
        ("drop-fulltext-index", [d, c, n]) => {
            rt.block_on(client.drop_fulltext_index(d, c, n))?;
        }
        ("value-index", [d, c, on @ ("on" | "off")]) => {
            let on = *on == "on";
            rt.block_on(client.set_value_index(d, c, on))?;
            if on {
                let listed = rt.block_on(client.list_indexes(d, c))?;
                if listed.first().is_some_and(|c| c.value_index_deferred) {
                    writeln!(
                        out,
                        "the value index is built when the database has been idle for five \
                         minutes, or now with \\reindex by a user with manage on the database"
                    )?;
                }
            }
        }
        ("backup", [d]) => {
            crate::admin::print_backed_up(&rt.block_on(client.backup_database(d))?, out)?;
        }
        ("backups", a) if a.len() <= 1 => {
            let database = a.first().copied().unwrap_or_default();
            crate::admin::print_backups(&rt.block_on(client.list_backups(database))?, out)?;
        }
        ("restore", [d, id, n]) => rt.block_on(client.restore_database(d, id, n))?,
        ("delete-backup", [d, id]) => rt.block_on(client.delete_backup(d, id))?,
        ("download-backup", [d, id, folder]) => {
            let got = rt.block_on(client.download_backup(d, id, std::path::Path::new(folder)))?;
            crate::admin::print_downloaded(d, id, &got, out)?;
        }
        ("upload-backup", [folder, d]) => {
            let b = rt.block_on(client.upload_backup(std::path::Path::new(folder), d))?;
            crate::admin::print_uploaded(&b, out)?;
        }
        ("log", a) => {
            let (after, limit) = match a {
                [] => (0, crate::admin::LOG_DEFAULT),
                ["all"] => (0, 0),
                [n] => (0, n.parse().map_err(|_| usage("log"))?),
                ["after", id] => (id.parse().map_err(|_| usage("log"))?, 0),
                _ => return Err(usage("log")),
            };
            let (entries, _) = rt.block_on(client.read_server_log(after, limit))?;
            crate::admin::print_log(&entries, out)?;
        }
        ("metrics", []) => crate::admin::print_metrics(&rt.block_on(client.read_metrics())?, out)?,
        ("max-query-cores", []) => {
            crate::admin::print_limits(&rt.block_on(client.limits())?, out)?;
        }
        ("max-query-cores", ["default"]) => {
            crate::admin::print_limits(&rt.block_on(client.forget_query_cores())?, out)?;
        }
        ("max-query-cores", [n]) => {
            let n = n.parse().map_err(|_| usage("max-query-cores"))?;
            crate::admin::print_limits(&rt.block_on(client.set_query_cores(n))?, out)?;
        }
        ("sandbox", []) => crate::admin::print_sandbox(&rt.block_on(client.list_sandbox())?, out)?,
        ("open-folder", [dir]) => {
            crate::admin::print_sandbox(&rt.block_on(client.open_folder(dir, false))?, out)?;
        }
        ("open-folder", [dir, "write"]) => {
            crate::admin::print_sandbox(&rt.block_on(client.open_folder(dir, true))?, out)?;
        }
        ("close-folder", [dir]) => {
            crate::admin::print_sandbox(&rt.block_on(client.close_folder(dir))?, out)?;
        }
        ("open-host", [host]) => {
            crate::admin::print_sandbox(&rt.block_on(client.open_host(host))?, out)?;
        }
        ("close-host", [host]) => {
            crate::admin::print_sandbox(&rt.block_on(client.close_host(host))?, out)?;
        }
        ("schemas", []) => crate::admin::print_schemas(&rt.block_on(client.list_schemas())?, out)?,
        ("add-schema-site", [site]) => {
            crate::admin::print_schemas(&rt.block_on(client.add_schema_site(site))?, out)?;
        }
        ("remove-schema-site", [site]) => {
            crate::admin::print_schemas(&rt.block_on(client.remove_schema_site(site))?, out)?;
        }
        ("refresh-schemas", urls) => {
            let urls: Vec<String> = urls.iter().map(|u| (*u).to_owned()).collect();
            crate::admin::print_schemas(&rt.block_on(client.refresh_schemas(&urls))?, out)?;
        }
        ("forget-schemas", urls) if !urls.is_empty() => {
            let urls: Vec<String> = urls.iter().map(|u| (*u).to_owned()).collect();
            crate::admin::print_schemas(&rt.block_on(client.forget_schemas(&urls))?, out)?;
        }
        ("whoami", []) => {
            let p = rt.block_on(client.privileges())?;
            let grants: Vec<String> = p.grants.iter().map(ToString::to_string).collect();
            writeln!(
                out,
                "{}: roles {}; grants {}",
                p.user,
                list(&p.roles),
                list(&grants)
            )?;
        }
        ("users", []) => {
            for u in rt.block_on(client.list_users())? {
                let grants: Vec<String> = u.grants.iter().map(ToString::to_string).collect();
                let mut line = format!("{}: roles {}", u.name, list(&u.roles));
                if !grants.is_empty() {
                    line.push_str(&format!("; own grants {}", grants.join(", ")));
                }
                writeln!(out, "{line}")?;
            }
        }
        ("roles", []) => {
            for r in rt.block_on(client.list_roles())? {
                let grants: Vec<String> = r.grants.iter().map(ToString::to_string).collect();
                writeln!(out, "{}: {}", r.name, list(&grants))?;
            }
        }
        ("token", []) => {
            let t = rt.block_on(client.create_token())?;
            writeln!(out, "{}", t.token)?;
            writeln!(
                out,
                "valid for {} minutes; keep it secret, end it with \\revoke-token",
                t.expires_in_seconds / 60
            )?;
        }
        ("revoke-token", [t]) => rt.block_on(client.revoke_token(t))?,
        ("create-user", [n]) => {
            let password = new_password(n)?;
            rt.block_on(client.create_user(n, &password))?;
        }
        ("password", a) if a.len() <= 1 => {
            let name = a
                .first()
                .map_or_else(|| client.user().to_owned(), |n| (*n).to_owned());
            let password = new_password(&name)?;
            rt.block_on(client.set_password(&name, &password))?;
        }
        ("drop-user", [n]) => rt.block_on(client.drop_user(n))?,
        ("create-role", [n]) => rt.block_on(client.create_role(n))?,
        ("drop-role", [n]) => rt.block_on(client.drop_role(n))?,
        ("add-role", [u, r]) => rt.block_on(client.add_role(u, r))?,
        ("remove-role", [u, r]) => rt.block_on(client.remove_role(u, r))?,
        ("grant", a) => {
            let (holder, grant) = grant_args("grant", "to", a)?;
            rt.block_on(client.grant(&holder, &grant))?;
        }
        ("revoke", a) => {
            let (holder, grant) = grant_args("revoke", "from", a)?;
            rt.block_on(client.revoke(&holder, &grant))?;
        }
        (n, _) if COMMANDS.iter().any(|(c, ..)| *c == n) => return Err(usage(n)),
        (n, _) => {
            return Err(ClientError::Config(format!(
                "unknown command \\{n}; try \\help"
            )));
        }
    }
    Ok(Next::Continue)
}

/// What turning on plain `http:` schema downloads means.
const HTTP_WARNING: &str = "warning: a schema downloaded over plain http: can be read and changed \
by anyone between the server and the site (a public network, a proxy). A changed schema can let \
bad documents pass or good ones fail, and its Schematron rules run on your documents. The server \
keeps the first copy it downloads and uses it for everyone until an administrator refreshes it.";

/// The schemas a report could not check because they are on plain
/// `http:`, and how to allow them.
fn print_http_schemas(urls: &[String], out: &mut dyn Write) -> Result<(), ClientError> {
    for u in urls {
        writeln!(out, "not downloaded (plain http): {u}")?;
    }
    if !urls.is_empty() {
        writeln!(
            out,
            "\\http-schemas on (or --allow-http-schemas) downloads them; read its warning first"
        )?;
    }
    Ok(())
}

/// A validation report: `valid` or `invalid` with one line per issue, or
/// `not checked` with the reason; then the languages checked (protocol
/// 1.7), what was left out, and the schemas read. Issues that are only
/// advice (Schematron warnings and information) are marked so and do not
/// count as problems.
fn print_report(r: &v1::ValidationReport, out: &mut dyn Write) -> Result<(), ClientError> {
    let advice = |i: &v1::ValidationIssue| {
        matches!(
            i.severity(),
            v1::ValidationSeverity::Warning | v1::ValidationSeverity::Info
        )
    };
    let status = r.status();
    match status {
        v1::ValidationStatus::Valid | v1::ValidationStatus::Invalid => {
            let problems = r.issues.iter().filter(|i| !advice(i)).count();
            let notes = r.issues.len() - problems;
            let mut line = if status == v1::ValidationStatus::Valid {
                "valid".to_owned()
            } else {
                format!(
                    "invalid: {problems} problem{}",
                    if problems == 1 { "" } else { "s" }
                )
            };
            if notes > 0 {
                line.push_str(&format!(
                    "{} {notes} warning{}",
                    if status == v1::ValidationStatus::Valid {
                        ","
                    } else {
                        " and"
                    },
                    if notes == 1 { "" } else { "s" }
                ));
            }
            writeln!(out, "{line}")?;
            for i in &r.issues {
                let constraint = if i.constraint.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", i.constraint)
                };
                let mark = match i.severity() {
                    v1::ValidationSeverity::Warning => "warning: ",
                    v1::ValidationSeverity::Info => "info: ",
                    _ => "",
                };
                let path = if i.path.is_empty() {
                    "(declarations)"
                } else {
                    &i.path
                };
                writeln!(out, "  {mark}{path}: {}{constraint}", i.message)?;
            }
        }
        _ => writeln!(out, "not checked: {}", r.note)?,
    }
    if !r.languages.is_empty() {
        let names: Vec<&str> = r.languages().map(language_name).collect();
        writeln!(out, "checked: {}", names.join(", "))?;
    }
    if status != v1::ValidationStatus::NoSchema && !r.note.is_empty() {
        writeln!(out, "note: {}", r.note)?;
    }
    if !r.schemas.is_empty() {
        writeln!(out, "schemas: {}", r.schemas.join(", "))?;
    }
    print_http_schemas(&r.http_schemas, out)
}

fn query_language_name(l: v1::QueryLanguage) -> &'static str {
    match l {
        v1::QueryLanguage::Xpath => "xpath",
        _ => "xquery",
    }
}

fn language_name(l: v1::SchemaLanguage) -> &'static str {
    match l {
        v1::SchemaLanguage::Xsd | v1::SchemaLanguage::Unspecified => "xsd",
        v1::SchemaLanguage::RelaxNg => "relax-ng",
        v1::SchemaLanguage::Schematron => "schematron",
        v1::SchemaLanguage::Dtd => "dtd",
    }
}

/// A schema outline, one block per element: its name (`Q{ns}local` in a
/// namespace), then its children, attributes and text. Children and
/// attributes in the element's own namespace, or in none, go by their
/// local name.
fn print_outline(o: &v1::SchemaOutline, out: &mut dyn Write) -> Result<(), ClientError> {
    if !o.found {
        writeln!(out, "no outline: {}", o.note)?;
        return print_http_schemas(&o.http_schemas, out);
    }
    writeln!(out, "schemas: {}", o.schemas.join(", "))?;
    let full = |n: Option<&v1::OutlineName>| {
        n.map(|n| {
            if n.namespace.is_empty() {
                n.local.clone()
            } else {
                format!("Q{{{}}}{}", n.namespace, n.local)
            }
        })
        .unwrap_or_default()
    };
    for e in &o.elements {
        let ns = e.name.as_ref().map_or("", |n| n.namespace.as_str());
        let short = |n: &v1::OutlineName| {
            if n.namespace.is_empty() || n.namespace == ns {
                n.local.clone()
            } else {
                full(Some(n))
            }
        };
        let top = if e.top { " (root)" } else { "" };
        writeln!(out, "{}{top}", full(e.name.as_ref()))?;
        let mut children: Vec<String> = e.children.iter().map(short).collect();
        if e.any_children {
            children.push("*".into());
        }
        if !children.is_empty() {
            writeln!(out, "  children: {}", children.join(", "))?;
        }
        let mut attributes: Vec<String> = e
            .attributes
            .iter()
            .map(|a| {
                let mut s = a.name.as_ref().map(short).unwrap_or_default();
                if a.required {
                    s.push_str(" (required)");
                }
                if !a.values.is_empty() {
                    s.push_str(" = ");
                    s.push_str(&a.values.join(" | "));
                }
                s
            })
            .collect();
        if e.any_attributes {
            attributes.push("*".into());
        }
        if !attributes.is_empty() {
            writeln!(out, "  attributes: {}", attributes.join(", "))?;
        }
        if !e.text_values.is_empty() {
            writeln!(out, "  text: {}", e.text_values.join(" | "))?;
        } else if e.text {
            writeln!(out, "  text")?;
        }
    }
    Ok(())
}

/// The request for `\transform DB STYLESHEET [SOURCE] [NAME=VALUE ...]
/// [OPTION ...]`: words with `=` are string parameters, the one without is
/// the source document in the same database, and options start with `--`:
///
/// - `--source DB PATH`: the source is stored in another database;
/// - `--source-file FILE`: the source is the local FILE, sent;
/// - `--stylesheet-file FILE`: the stylesheet is the local FILE, sent and
///   read as if stored at STYLESHEET, so its imports resolve there;
/// - `--template NAME`, `--mode NAME`: the initial template or mode;
/// - `--bound`: the values of `\bind` are parameters too, typed as bound;
///   a `NAME=VALUE` word wins over a bound value of the same name.
fn transform_args(
    database: &str,
    stylesheet: &str,
    rest: &[&str],
    settings: &crate::Settings,
) -> Result<urdr_client::Transform, ClientError> {
    let read = |file: &str| {
        std::fs::read(file).map_err(|e| ClientError::Config(format!("cannot read {file}: {e}")))
    };
    let usage = || usage("transform");
    let stylesheet = stylesheet.trim_matches('/');
    let mut t = urdr_client::Transform::stored(database, stylesheet)
        .timeout_ms(settings.timeout_ms)
        .cores(settings.cores)
        .assertions(settings.assertions);
    let mut named = Vec::new();
    let mut bound = false;
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let mut value = || words.next().copied().ok_or_else(usage);
        t = match *word {
            "--source" => {
                let db = value()?;
                t.source(db, value()?.trim_matches('/'))
            }
            "--source-file" => t.source_text(&read(value()?)?),
            "--stylesheet-file" => {
                let text = read(value()?)?;
                let mut t = t;
                t.message.stylesheet_text = text;
                t
            }
            "--template" => t.initial_template(value()?),
            "--mode" => t.initial_mode(value()?),
            "--bound" => {
                bound = true;
                t
            }
            w if w.starts_with("--") => return Err(usage()),
            w => match w.split_once('=') {
                Some((name, value)) => {
                    named.push(name.to_owned());
                    t.param(name, vec![v1::value_item::Kind::String(value.into())])
                }
                None => t.source(database, w.trim_matches('/')),
            },
        };
    }
    if bound {
        let extra: Vec<_> = crate::bind::parameters(&settings.variables)
            .filter(|p| !(p.namespace_uri.is_empty() && named.contains(&p.local_name)))
            .collect();
        t.message.parameters.extend(extra);
    }
    Ok(t)
}

/// Runs a stylesheet, printing its messages first, one `message:` line
/// each (more lines for a message that has them), also when it fails.
fn run_transform(
    client: &mut urdr_client::Client,
    rt: &tokio::runtime::Runtime,
    transform: &urdr_client::Transform,
    out: &mut dyn Write,
) -> Result<Vec<urdr_client::TransformResult>, ClientError> {
    let mut messages = Vec::new();
    let results = rt.block_on(client.transform_with_messages(transform, &mut messages));
    print_messages(&messages, out)?;
    results
}

/// Prints the messages of a transformation.
fn print_messages(messages: &[String], out: &mut dyn Write) -> Result<(), ClientError> {
    for m in messages {
        writeln!(out, "message: {}", m.trim_end())?;
    }
    Ok(())
}

/// Prints the principal result, and lists the result documents; with
/// `folder`, saves them there under their `href`.
fn print_transform(
    results: &[urdr_client::TransformResult],
    folder: Option<&std::path::Path>,
    out: &mut dyn Write,
) -> Result<(), ClientError> {
    let Some((principal, others)) = results.split_first() else {
        return Ok(());
    };
    out.write_all(&principal.data)?;
    if !principal.data.is_empty() && !principal.data.ends_with(b"\n") {
        writeln!(out)?;
    }
    for r in others {
        let size = r.data.len();
        match folder {
            Some(folder) => {
                let file = folder.join(save_path(&r.href)?);
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| ClientError::Config(format!("{}: {e}", parent.display())))?;
                }
                std::fs::write(&file, &r.data)
                    .map_err(|e| ClientError::Config(format!("{}: {e}", file.display())))?;
                writeln!(out, "saved {} ({size} bytes, {})", file.display(), r.method)?;
            }
            None => writeln!(
                out,
                "result document {} ({size} bytes, {}); \\transform-save keeps it",
                r.href, r.method
            )?,
        }
    }
    Ok(())
}

/// Where in the folder a result document goes: its `href` as a relative
/// path. A `file:` URI's path is taken as relative to the folder; an
/// absolute path, `..` or another scheme would leave it and is refused.
fn save_path(href: &str) -> Result<std::path::PathBuf, ClientError> {
    let path = href.strip_prefix("file://").unwrap_or(href);
    let refused = || {
        ClientError::Config(format!(
            "will not save the result document {href:?} outside the folder"
        ))
    };
    let mut out = std::path::PathBuf::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => return Err(refused()),
            s if s.contains(':') || s.contains('\\') => return Err(refused()),
            s => out.push(s),
        }
    }
    if out.as_os_str().is_empty() || href.starts_with('/') {
        return Err(refused());
    }
    Ok(out)
}

/// Collections first, as `PATH/`, then documents and binary resources with
/// their full paths and sizes, so each line can be passed to `\get`.
fn print_listing(l: &Listing, path: &str, out: &mut dyn Write) -> Result<(), ClientError> {
    for c in &l.collections {
        writeln!(out, "{c}/")?;
    }
    for r in &l.resources {
        let full = if path.is_empty() {
            r.name.clone()
        } else {
            format!("{path}/{}", r.name)
        };
        let kind = match r.kind() {
            v1::ResourceKind::Binary => " (binary)",
            _ => "",
        };
        // The version comes before the size, so a line still ends with
        // its size and kind, as scripts read it.
        writeln!(out, "{full}  version {}  {} bytes{kind}", r.version, r.size)?;
    }
    Ok(())
}

/// One line per collection with its value index state, then one indented
/// line per full-text index with what differs from the defaults.
fn print_indexes(list: &[v1::CollectionIndexes], out: &mut dyn Write) -> Result<(), ClientError> {
    for line in index_lines(list) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// The key types `\create-range-index` takes, by name.
const KEY_TYPES: &[(&str, v1::RangeKeyType)] = &[
    ("string", v1::RangeKeyType::String),
    ("integer", v1::RangeKeyType::Integer),
    ("decimal", v1::RangeKeyType::Decimal),
    ("double", v1::RangeKeyType::Double),
    ("date", v1::RangeKeyType::Date),
    ("datetime", v1::RangeKeyType::DateTime),
    ("boolean", v1::RangeKeyType::Boolean),
];

/// A key field written `TYPE:EXPR`, or `string[COLLATION]:EXPR`.
fn range_field(text: &str) -> Result<v1::RangeKeyField, ClientError> {
    let bad = || {
        ClientError::Config(format!(
            "key field {text:?} is not TYPE:EXPR or string[COLLATION]:EXPR, with TYPE one of {}",
            KEY_TYPES
                .iter()
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    };
    let (ty, collation, expr) = if let Some(rest) = text.strip_prefix("string[") {
        let (collation, expr) = rest.split_once("]:").ok_or_else(bad)?;
        (v1::RangeKeyType::String, collation, expr)
    } else {
        let (name, expr) = text.split_once(':').ok_or_else(bad)?;
        let ty = KEY_TYPES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .ok_or_else(bad)?
            .1;
        (ty, "", expr)
    };
    if expr.is_empty() {
        return Err(bad());
    }
    Ok(v1::RangeKeyField {
        expr: expr.into(),
        r#type: ty.into(),
        collation: collation.into(),
    })
}

fn key_type_name(f: &v1::RangeKeyField) -> String {
    let name = KEY_TYPES
        .iter()
        .find(|(_, t)| *t as i32 == f.r#type)
        .map_or("?", |(n, _)| n);
    if f.collation.is_empty() {
        name.to_owned()
    } else {
        format!("{name}[{}]", f.collation)
    }
}

/// Comma-separated element names.
fn names(v: &str) -> impl Iterator<Item = String> + '_ {
    v.split(',').filter(|e| !e.is_empty()).map(Into::into)
}

/// `\create-fulltext-index`'s arguments after the name: unit paths, then
/// `skip=`, `inline=`, `inline-only=`, `language=`, `no-latin-rules` and
/// `lemmas`.
fn fulltext_index(
    database: &str,
    collection: &str,
    name: &str,
    args: &[&str],
) -> Result<v1::CreateFullTextIndex, ClientError> {
    let mut index = v1::CreateFullTextIndex {
        database: database.into(),
        collection: collection.into(),
        name: name.into(),
        ..Default::default()
    };
    for a in args {
        match a.split_once('=') {
            Some(("skip", v)) => index.skip.extend(names(v)),
            Some(("inline", v)) => index.inline.extend(names(v)),
            Some(("inline-only", v)) => {
                index.inline.extend(names(v));
                index.replace_inline = true;
            }
            Some(("language", v)) => index.language = v.into(),
            None if *a == "no-latin-rules" => index.no_latin_rules = true,
            None if *a == "lemmas" => index.lemmas = true,
            None if a.starts_with('/') => index.units.push((*a).into()),
            _ => {
                return Err(ClientError::Config(format!(
                    "{a:?} is not a unit path (such as //entry) or one of skip=, inline=, \
                     inline-only=, language=, no-latin-rules, lemmas"
                )));
            }
        }
    }
    if index.units.is_empty() {
        return Err(usage("create-fulltext-index"));
    }
    Ok(index)
}

fn index_lines(collections: &[v1::CollectionIndexes]) -> Vec<String> {
    let mut lines = Vec::new();
    for c in collections {
        let value = match (c.value_index, c.value_index_deferred) {
            (false, _) => "off",
            (true, false) => "on",
            (true, true) => "deferred until \\reindex",
        };
        lines.push(format!("{}: value index {value}", c.collection));
        for f in &c.full_text {
            let mut line = format!("  full-text {}: {}", f.name, f.units.join(", "));
            if !f.inline.is_empty() || f.replace_inline {
                let how = if f.replace_inline { "only" } else { "also" };
                line.push_str(&format!("; inline {how} {}", list(&f.inline)));
            }
            if !f.skip.is_empty() {
                line.push_str(&format!("; skip {}", f.skip.join(", ")));
            }
            if !f.language.is_empty() {
                line.push_str(&format!("; language {}", f.language));
            }
            if f.no_latin_rules {
                line.push_str("; no Latin rules");
            }
            if f.lemmas {
                line.push_str("; lemmas");
            }
            lines.push(line);
        }
        for r in &c.range {
            let fields: Vec<String> = r
                .fields
                .iter()
                .map(|f| format!("{}:{}", key_type_name(f), f.expr))
                .collect();
            lines.push(format!(
                "  range {}: {} by {}",
                r.name,
                r.target,
                fields.join(" ")
            ));
        }
    }
    lines
}

fn list(items: &[String]) -> String {
    if items.is_empty() {
        "none".into()
    } else {
        items.join(", ")
    }
}

/// `PRIVILEGE [DB[/COLLECTION]] to|from role|user NAME`.
fn grant_args(command: &str, word: &str, args: &[&str]) -> Result<(Holder, Grant), ClientError> {
    let (privilege, scope, rest) = match args {
        [p, w, rest @ ..] if *w == word => (p, None, rest),
        [p, scope, w, rest @ ..] if *w == word => (p, Some(*scope), rest),
        _ => return Err(usage(command)),
    };
    let privilege = Privilege::parse(privilege).ok_or_else(|| usage(command))?;
    let holder = match rest {
        ["role", n] => Holder::Role((*n).into()),
        ["user", n] => Holder::User((*n).into()),
        _ => return Err(usage(command)),
    };
    let grant = match scope.map(|s| s.split_once('/')) {
        None => Grant::server(privilege),
        Some(None) => Grant::database(privilege, scope.unwrap_or_default()),
        Some(Some((db, coll))) => Grant::collection(privilege, db, coll),
    };
    Ok((holder, grant))
}

/// Asks twice for a new password, or reads it from `URDR_NEW_PASSWORD`
/// (for scripts).
fn new_password(user: &str) -> Result<String, ClientError> {
    if let Ok(p) = std::env::var("URDR_NEW_PASSWORD") {
        return Ok(p);
    }
    let first = rpassword::prompt_password(format!("New password for {user}: "))?;
    let again = rpassword::prompt_password("Again: ")?;
    if first != again {
        return Err(ClientError::Config("the passwords differ".into()));
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn transform_words_are_parameters_or_the_source() {
        let settings = crate::Settings {
            method: v1::OutputMethod::Unspecified,
            context: None,
            timing: false,
            assertions: true,
            timeout_ms: 500,
            cores: 2,
            raw: false,
            txn: None,
            variables: Vec::new(),
            language: v1::QueryLanguage::Xquery,
            language_version: String::new(),
            serialization: Vec::new(),
        };
        let t = transform_args(
            "dict",
            "/xsl/a.xsl",
            &["e/1.xml", "title=Big Words"],
            &settings,
        )
        .unwrap();
        let m = &t.message;
        assert_eq!(
            (m.stylesheet_database.as_str(), m.stylesheet_path.as_str()),
            ("dict", "xsl/a.xsl")
        );
        assert_eq!(
            (m.source_database.as_str(), m.source_path.as_str()),
            ("dict", "e/1.xml")
        );
        assert_eq!(m.timeout_ms, 500);
        assert_eq!(m.cores, 2);
        assert!(m.assertions);
        assert_eq!(m.parameters[0].local_name, "title");
        assert_eq!(
            m.parameters[0].value.as_ref().unwrap().items[0].kind,
            Some(v1::value_item::Kind::String("Big Words".into()))
        );
    }

    #[test]
    fn outlines_print_one_block_per_element() {
        let name = |ns: &str, local: &str| v1::OutlineName {
            namespace: ns.into(),
            local: local.into(),
        };
        let o = v1::SchemaOutline {
            http_schemas: Vec::new(),
            found: true,
            schemas: vec!["/d/s/letters.xsd".into()],
            elements: vec![
                v1::OutlineElement {
                    name: Some(name("urn:l", "letter")),
                    top: true,
                    children: vec![name("urn:l", "p"), name("urn:x", "note")],
                    any_children: true,
                    attributes: vec![
                        v1::OutlineAttribute {
                            name: Some(name("", "status")),
                            required: true,
                            values: vec!["draft".into(), "sent".into()],
                        },
                        v1::OutlineAttribute {
                            name: Some(name("http://www.w3.org/XML/1998/namespace", "lang")),
                            required: false,
                            values: vec![],
                        },
                    ],
                    ..Default::default()
                },
                v1::OutlineElement {
                    name: Some(name("urn:l", "p")),
                    text: true,
                    ..Default::default()
                },
            ],
            note: String::new(),
        };
        let mut out = Vec::new();
        print_outline(&o, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "schemas: /d/s/letters.xsd\n\
             Q{urn:l}letter (root)\n  \
             children: p, Q{urn:x}note, *\n  \
             attributes: status (required) = draft | sent, Q{http://www.w3.org/XML/1998/namespace}lang\n\
             Q{urn:l}p\n  \
             text\n"
        );
        let mut out = Vec::new();
        let none = v1::SchemaOutline {
            note: "the document names no schema".into(),
            ..Default::default()
        };
        print_outline(&none, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "no outline: the document names no schema\n"
        );
    }

    #[test]
    fn result_documents_stay_inside_the_folder() {
        assert_eq!(
            save_path("a/b.html").unwrap(),
            std::path::Path::new("a").join("b.html")
        );
        assert_eq!(
            save_path("./b.html").unwrap(),
            std::path::Path::new("b.html")
        );
        assert_eq!(
            save_path("file:///out/b.html").unwrap(),
            std::path::Path::new("out").join("b.html")
        );
        for bad in [
            "/etc/passwd",
            "../b.html",
            "a/../../b",
            "http://x/y",
            "C:/x",
            "a\\..\\b",
            "",
        ] {
            assert!(save_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_check_names_every_problem_it_was_sent() {
        let problem = |kind: v1::CheckedIndex, index: &str, document: &str| v1::IndexProblem {
            kind: kind as i32,
            index: index.into(),
            collection: "dict".into(),
            document: document.into(),
            expected: 12,
            stored: 11,
            detail: String::new(),
        };
        let report = v1::IndexesChecked {
            documents: 3,
            entries: 640,
            problems: vec![
                problem(v1::CheckedIndex::FullText, "entries", "1.xml"),
                v1::IndexProblem {
                    stored: 12,
                    ..problem(v1::CheckedIndex::Paths, "", "2.xml")
                },
                v1::IndexProblem {
                    detail: "chunk 3 is damaged".into(),
                    ..problem(v1::CheckedIndex::Document, "", "3.xml")
                },
                v1::IndexProblem {
                    expected: 0,
                    detail: "no such document".into(),
                    ..problem(v1::CheckedIndex::Range, "by-date", "")
                },
            ],
            problem_count: 6,
            waiting: vec!["new".into()],
            waiting_count: 1,
            elapsed_micros: 1_500_000,
        };
        let mut out = Vec::new();
        crate::print_checked("d", &report, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "full-text index entries, dict/1.xml: 11 entries stored, 12 expected\n\
             path index, dict/2.xml: its 12 entries are not all right\n\
             document, dict/3.xml: chunk 3 is damaged\n\
             range index by-date, dict: 11 entries stored, 0 expected: no such document\n\
             and 2 more\n\
             not checked, waits to be built: indexes of new\n\
             checked d: 3 documents, 640 index entries in 1.5 s: 6 problems\n"
        );
    }

    #[test]
    fn transform_messages_print_one_line_each() {
        let mut out = Vec::new();
        print_messages(&["starting\n".into(), "<w>water</w>".into()], &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "message: starting\nmessage: <w>water</w>\n"
        );
    }

    #[test]
    fn transform_results_print_and_save() {
        let results = [
            urdr_client::TransformResult {
                data: b"<p>main</p>".to_vec(),
                method: "html".into(),
                ..Default::default()
            },
            urdr_client::TransformResult {
                href: "pages/e1.html".into(),
                method: "html".into(),
                media_type: "text/html".into(),
                encoding: "UTF-8".into(),
                data: b"<p>e1</p>".to_vec(),
            },
        ];
        let mut out = Vec::new();
        print_transform(&results, None, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("<p>main</p>\n"), "{text}");
        assert!(
            text.contains("result document pages/e1.html (9 bytes, html)"),
            "{text}"
        );

        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        print_transform(&results, Some(dir.path()), &mut out).unwrap();
        let saved = std::fs::read(dir.path().join("pages").join("e1.html")).unwrap();
        assert_eq!(saved, b"<p>e1</p>");
    }

    #[test]
    fn validation_reports() {
        let print = |r: v1::ValidationReport| {
            let mut out = Vec::new();
            print_report(&r, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let valid = v1::ValidationReport {
            status: v1::ValidationStatus::Valid.into(),
            schemas: vec!["/a/s.xsd".into()],
            ..Default::default()
        };
        assert_eq!(print(valid), "valid\nschemas: /a/s.xsd\n");
        let invalid = v1::ValidationReport {
            status: v1::ValidationStatus::Invalid.into(),
            issues: vec![v1::ValidationIssue {
                constraint: "cvc-datatype-valid.1.2.1".into(),
                path: "/list[1]/n[2]".into(),
                message: "'x' is not an xs:integer".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            print(invalid),
            "invalid: 1 problem\n  /list[1]/n[2]: 'x' is not an xs:integer [cvc-datatype-valid.1.2.1]\n"
        );
        let none = v1::ValidationReport {
            status: v1::ValidationStatus::NoSchema.into(),
            note: "the document names no schema".into(),
            ..Default::default()
        };
        assert_eq!(print(none), "not checked: the document names no schema\n");
        let http = v1::ValidationReport {
            status: v1::ValidationStatus::NoSchema.into(),
            note: "the schema http://tei-c.org/t.rng is on plain http:".into(),
            http_schemas: vec!["http://tei-c.org/t.rng".into()],
            ..Default::default()
        };
        assert_eq!(
            print(http),
            "not checked: the schema http://tei-c.org/t.rng is on plain http:\n\
             not downloaded (plain http): http://tei-c.org/t.rng\n\
             \\http-schemas on (or --allow-http-schemas) downloads them; read its warning first\n"
        );
        let tei = v1::ValidationReport {
            status: v1::ValidationStatus::Valid.into(),
            languages: vec![
                v1::SchemaLanguage::RelaxNg.into(),
                v1::SchemaLanguage::Schematron.into(),
            ],
            issues: vec![v1::ValidationIssue {
                constraint: "tei-date".into(),
                path: "/TEI[1]/@when".into(),
                message: "a date is expected".into(),
                language: v1::SchemaLanguage::Schematron.into(),
                severity: v1::ValidationSeverity::Warning.into(),
            }],
            note: "the DTD /d/x.dtd is not stored".into(),
            ..Default::default()
        };
        assert_eq!(
            print(tei),
            "valid, 1 warning\n  warning: /TEI[1]/@when: a date is expected [tei-date]\n\
             checked: relax-ng, schematron\nnote: the DTD /d/x.dtd is not stored\n"
        );
    }

    #[test]
    fn formats() {
        assert_eq!(output_method("auto"), Some(v1::OutputMethod::Unspecified));
        assert_eq!(output_method("xhtml"), Some(v1::OutputMethod::Xhtml));
        assert_eq!(output_method("yaml"), None);
        assert_eq!(output_method_name(v1::OutputMethod::Json), "json");
    }

    #[test]
    fn index_listing() {
        let list = [
            v1::CollectionIndexes {
                collection: "haller".into(),
                value_index: true,
                full_text: vec![
                    v1::FullTextIndexInfo {
                        name: "entries".into(),
                        units: vec!["//entry".into(), "//sense/example".into()],
                        inline: vec!["seg".into()],
                        skip: vec!["note".into()],
                        language: "la".into(),
                        no_latin_rules: true,
                        lemmas: true,
                        ..Default::default()
                    },
                    v1::FullTextIndexInfo {
                        name: "plain".into(),
                        units: vec!["//p".into()],
                        replace_inline: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            v1::CollectionIndexes {
                collection: "haller/import".into(),
                value_index: true,
                value_index_deferred: true,
                range: vec![v1::RangeIndexInfo {
                    name: "dates".into(),
                    target: "//entry".into(),
                    fields: vec![
                        range_field("date:@date").unwrap(),
                        range_field(
                            "string[http://www.w3.org/2013/collation/UCA?lang=cs]:form/orth",
                        )
                        .unwrap(),
                    ],
                }],
                ..Default::default()
            },
            v1::CollectionIndexes {
                collection: "raw".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            index_lines(&list),
            [
                "haller: value index on",
                "  full-text entries: //entry, //sense/example; inline also seg; skip note; \
                 language la; no Latin rules; lemmas",
                "  full-text plain: //p; inline only none",
                "haller/import: value index deferred until \\reindex",
                "  range dates: //entry by date:@date \
                 string[http://www.w3.org/2013/collation/UCA?lang=cs]:form/orth",
                "raw: value index off",
            ]
        );
    }

    #[test]
    fn range_key_fields() {
        let f = range_field("integer:@n").unwrap();
        assert_eq!(
            (f.expr.as_str(), f.r#type),
            ("@n", v1::RangeKeyType::Integer as i32)
        );
        let f = range_field("DateTime:tei:date/@when").unwrap();
        assert_eq!(f.expr, "tei:date/@when");
        assert_eq!(f.r#type, v1::RangeKeyType::DateTime as i32);
        let f = range_field("string[http://x/c?a=b]:form/orth").unwrap();
        assert_eq!(f.collation, "http://x/c?a=b");
        assert_eq!(key_type_name(&f), "string[http://x/c?a=b]");
        for bad in ["@n", "number:@n", "date:", "string[http://x:@n"] {
            assert!(range_field(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn fulltext_index_arguments() {
        let i = fulltext_index(
            "d",
            "c",
            "n",
            &[
                "//entry",
                "//sense/example",
                "skip=note,bibl",
                "inline-only=seg",
                "language=la",
                "no-latin-rules",
                "lemmas",
            ],
        )
        .unwrap();
        assert_eq!(i.units, ["//entry", "//sense/example"]);
        assert_eq!(i.skip, ["note", "bibl"]);
        assert_eq!(i.inline, ["seg"]);
        assert!(i.replace_inline && i.no_latin_rules && i.lemmas);
        assert_eq!(i.language, "la");
        assert!(fulltext_index("d", "c", "n", &["skip=note"]).is_err());
        assert!(fulltext_index("d", "c", "n", &["//p", "lang=cs"]).is_err());
    }

    #[test]
    fn grant_arguments() {
        let (h, g) = grant_args("grant", "to", &["read", "dict", "to", "role", "r"]).unwrap();
        assert_eq!(h, Holder::Role("r".into()));
        assert_eq!(g, Grant::database(Privilege::Read, "dict"));
        let (h, g) =
            grant_args("grant", "to", &["write", "dict/a/b", "to", "user", "ada"]).unwrap();
        assert_eq!(h, Holder::User("ada".into()));
        assert_eq!(g, Grant::collection(Privilege::Write, "dict", "a/b"));
        let (_, g) = grant_args(
            "revoke",
            "from",
            &["create-database", "from", "user", "ada"],
        )
        .unwrap();
        assert_eq!(g, Grant::server(Privilege::CreateDatabase));
        assert!(grant_args("grant", "to", &["read", "dict", "role", "r"]).is_err());
        assert!(grant_args("grant", "to", &["fly", "to", "role", "r"]).is_err());
    }
}
