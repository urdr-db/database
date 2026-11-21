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
        "timeout",
        "[MS]",
        "stop queries after MS milliseconds; 0 means no limit",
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
        "DB PATH FILE",
        "store a file as a document, replacing one that exists",
    ),
    (
        "get",
        "DB PATH [FILE]",
        "print a stored document, or save it to FILE",
    ),
    ("delete", "DB PATH", "delete a document"),
    (
        "import",
        "SOURCE DB COLLECTION",
        "store a file, or a folder's .xml files with sub-folders as sub-collections",
    ),
    (
        "compact",
        "DB",
        "copy a database, packed, into fresh files so it takes less disk space",
    ),
    (
        "indexes",
        "DB [COLLECTION]",
        "list the value and full-text indexes of a collection, or of all",
    ),
    (
        "reindex",
        "DB COLLECTION",
        "build the value indexes an import cut short left off",
    ),
    (
        "log",
        "[N | all]",
        "show the server's newest N requests (20 by default); needs manage-users",
    ),
    ("whoami", "", "show your user, roles and grants"),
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
pub(crate) fn run(shell: &mut Shell, line: &str, out: &mut dyn Write) -> Result<Next, ClientError> {
    let words: Vec<&str> = line.split_whitespace().collect();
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
        ("raw", a) if a.len() <= 1 => {
            s.raw = on_off("raw", a.first().copied(), s.raw)?;
            writeln!(out, "raw output is {}", if s.raw { "on" } else { "off" })?;
        }
        ("timing", a) if a.len() <= 1 => {
            s.timing = on_off("timing", a.first().copied(), s.timing)?;
            writeln!(out, "timing is {}", if s.timing { "on" } else { "off" })?;
        }
        ("timeout", []) => writeln!(out, "{} ms", s.timeout_ms)?,
        ("timeout", [ms]) => s.timeout_ms = ms.parse().map_err(|_| usage("timeout"))?,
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
        ("store", [d, p, file]) => {
            let data =
                std::fs::read(file).map_err(|e| ClientError::Config(format!("{file}: {e}")))?;
            rt.block_on(client.store_document(d, p, v1::StoreMode::Upsert, &data))?;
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
        ("import", [source, d, c]) => {
            let report = rt.block_on(client.import(std::path::Path::new(source), d, c))?;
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
        ("compact", [d]) => {
            let report = rt.block_on(client.compact_database(d))?;
            crate::print_compacted(d, &report, out)?;
        }
        ("indexes", [d]) => print_indexes(&rt.block_on(client.list_indexes(d, ""))?, out)?,
        ("indexes", [d, c]) => print_indexes(&rt.block_on(client.list_indexes(d, c))?, out)?,
        ("reindex", [d, c]) => rt.block_on(client.build_value_indexes(d, c))?,
        ("log", a) if a.len() <= 1 => {
            let limit = match a.first() {
                None => crate::serverlog::DEFAULT_COUNT,
                Some(&"all") => 0,
                Some(n) => match n.parse() {
                    Ok(0) | Err(_) => return Err(usage("log")),
                    Ok(n) => n,
                },
            };
            let (entries, _) = rt.block_on(client.read_server_log(0, limit))?;
            for line in crate::serverlog::lines(&entries) {
                writeln!(out, "{line}")?;
            }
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
        writeln!(out, "{full}  {} bytes{kind}", r.size)?;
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
            lines.push(line);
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
                 language la; no Latin rules",
                "  full-text plain: //p; inline only none",
                "haller/import: value index deferred until \\reindex",
                "raw: value index off",
            ]
        );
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
