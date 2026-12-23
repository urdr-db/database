//! How the shell prints backups, the server's metrics, the schema sites
//! and copies, and the server log.

use std::io::Write;

use urdr_client::v1;

/// Entries `\log` shows without a count.
pub(crate) const LOG_DEFAULT: u32 = 20;

/// `bytes` in decimal megabytes to one decimal, as file managers show
/// them, or in bytes below a kilobyte.
fn size(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // Shown to one decimal.
    let b = bytes as f64;
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} kB", b / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.1} GB", b / 1e9),
    }
}

/// Milliseconds since the Unix epoch as `2026-11-23 17:45:44Z`, in UTC.
pub(crate) fn time(unix_millis: i64) -> String {
    let secs = unix_millis.div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Microseconds as milliseconds or seconds, whichever reads better.
fn duration(micros: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // Shown to one decimal.
    let ms = micros as f64 / 1e3;
    if ms < 1_000.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{:.1} s", ms / 1e3)
    }
}

/// A request's name as its message is called in the protocol, such as
/// `CreateDatabase`; `login` for a login.
fn request_name(request: v1::FrameType) -> String {
    match request {
        v1::FrameType::AuthStart => "login".into(),
        r => format!("{r:?}"),
    }
}

pub(crate) fn print_backed_up(b: &v1::BackupInfo, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        out,
        "backed up {} as {}: {} records, {}",
        b.database,
        b.id,
        b.records,
        size(b.bytes)
    )
}

pub(crate) fn print_downloaded(
    database: &str,
    id: &str,
    d: &urdr_client::DownloadedBackup,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    writeln!(
        out,
        "downloaded backup {id} of {database} to {}: {} files, {}",
        d.folder.display(),
        d.files,
        size(d.bytes)
    )
}

pub(crate) fn print_uploaded(b: &v1::BackupInfo, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        out,
        "uploaded backup {} of {}, taken {}: {} records, {}; restore it to get the database",
        b.id,
        b.database,
        time(b.created_unix_millis),
        b.records,
        size(b.bytes)
    )
}

pub(crate) fn print_backups(list: &[v1::BackupInfo], out: &mut dyn Write) -> std::io::Result<()> {
    if list.is_empty() {
        return writeln!(out, "no backups");
    }
    for b in list {
        writeln!(
            out,
            "{} {}  {}  {} records, {}",
            b.database,
            b.id,
            time(b.created_unix_millis),
            b.records,
            size(b.bytes)
        )?;
    }
    Ok(())
}

pub(crate) fn print_metrics(m: &v1::Metrics, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        out,
        "server {}, up {}",
        m.server_version,
        duration(m.uptime_millis.saturating_mul(1_000))
    )?;
    for c in &m.connections {
        writeln!(
            out,
            "connections ({}): {} open, {} since start",
            c.transport, c.open, c.total
        )?;
    }
    if !m.requests.is_empty() {
        writeln!(
            out,
            "{:<24} {:>8} {:>8} {:>10} {:>13} {:>10}",
            "request", "ok", "error", "cancelled", "disconnected", "average"
        )?;
    }
    for r in &m.requests {
        let count = r.ok + r.error + r.cancelled + r.disconnected;
        writeln!(
            out,
            "{:<24} {:>8} {:>8} {:>10} {:>13} {:>10}",
            request_name(r.request()),
            r.ok,
            r.error,
            r.cancelled,
            r.disconnected,
            duration(r.total_micros.checked_div(count).unwrap_or(0))
        )?;
    }
    if !m.http_statuses.is_empty() {
        let count: u64 = m.http_statuses.iter().map(|s| s.count).sum();
        let statuses: Vec<String> = m
            .http_statuses
            .iter()
            .map(|s| format!("{} x{}", s.status, s.count))
            .collect();
        writeln!(
            out,
            "HTTP API: {}; average {}",
            statuses.join(", "),
            duration(m.http_total_micros.checked_div(count).unwrap_or(0))
        )?;
    }
    for d in &m.databases {
        write!(out, "database {}: {}", d.database, size(d.bytes))?;
        if let Some(log) = d.log_bytes {
            write!(out, ", {} of it log", size(log))?;
        }
        if d.writable == Some(false) {
            write!(out, "; takes no changes, the server's log says why")?;
        }
        writeln!(out)?;
    }
    for d in &m.disks {
        writeln!(
            out,
            "disk of the {}: {} free of {}",
            d.folder,
            size(d.free_bytes),
            size(d.size_bytes)
        )?;
    }
    if let Some(bytes) = m.memory_bytes {
        writeln!(out, "memory: {}", size(bytes))?;
    }
    Ok(())
}

/// The most threads one query may use, and where the number comes from.
pub(crate) fn print_limits(s: &v1::LimitsState, out: &mut dyn Write) -> std::io::Result<()> {
    let n = s.query_cores;
    let default = s.default_query_cores;
    let most = s.most_query_cores;
    if s.configured_query_cores > 0 {
        writeln!(
            out,
            "a query may use {n} threads  set in the server's configuration, \
             and only changed there"
        )?;
        if s.kept_query_cores > 0 {
            writeln!(
                out,
                "an administrator's {} is kept, and holds once the configuration names none",
                s.kept_query_cores
            )?;
        }
    } else if s.kept_query_cores > 0 {
        writeln!(
            out,
            "a query may use {n} threads  set by an administrator \
             (default {default}, at most {most})"
        )?;
    } else {
        writeln!(
            out,
            "a query may use {n} threads  the default: the machine's cores, up to 4 \
             (at most {most} can be set)"
        )?;
    }
    Ok(())
}

/// What queries may reach: one line per folder, host and folder root.
pub(crate) fn print_sandbox(s: &v1::SandboxState, out: &mut dyn Write) -> std::io::Result<()> {
    let mut any = false;
    for (folders, from) in [
        (&s.fixed_folders, "configuration"),
        (&s.added_folders, "added"),
    ] {
        for f in folders {
            let mode = if f.writable {
                "read and write"
            } else {
                "read only"
            };
            writeln!(out, "folder {}  {mode}, {from}", f.path)?;
            any = true;
        }
    }
    for (hosts, from) in [(&s.fixed_hosts, "configuration"), (&s.added_hosts, "added")] {
        for h in hosts {
            writeln!(out, "host {h}  {from}")?;
            any = true;
        }
    }
    for r in &s.folder_roots {
        writeln!(
            out,
            "folder root {r}  administrators may open folders under it"
        )?;
        any = true;
    }
    if !any {
        writeln!(out, "nothing is open to your queries")?;
    }
    Ok(())
}

pub(crate) fn print_schemas(s: &v1::SchemaState, out: &mut dyn Write) -> std::io::Result<()> {
    let sites = |list: &[String]| {
        if list.is_empty() {
            "none".to_owned()
        } else {
            list.join(", ")
        }
    };
    writeln!(
        out,
        "sites from the configuration: {}",
        sites(&s.fixed_sites)
    )?;
    writeln!(out, "sites added: {}", sites(&s.added_sites))?;
    if s.copies.is_empty() {
        return writeln!(out, "no copies");
    }
    for c in &s.copies {
        let mut line = format!(
            "{}  {}, fetched {}",
            c.url,
            size(c.bytes),
            time(c.fetched_millis)
        );
        if c.source != c.url && !c.source.is_empty() {
            line.push_str(&format!(" from {}", c.source));
        }
        if c.plain_http {
            line.push_str(" (plain http)");
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// One line per entry, then the query text, indented, if there is one.
pub(crate) fn print_log(
    entries: &[v1::ServerLogEntry],
    out: &mut dyn Write,
) -> std::io::Result<()> {
    for e in entries {
        let mut line = format!(
            "{} {} {}",
            e.id,
            time(e.started_unix_millis),
            if e.user.is_empty() { "-" } else { &e.user }
        );
        if !e.address.is_empty() {
            line.push_str(&format!("@{}", e.address));
        }
        line.push(' ');
        line.push_str(&request_name(e.request()));
        for part in [&e.database, &e.path, &e.detail] {
            if !part.is_empty() {
                line.push(' ');
                line.push_str(part);
            }
        }
        if e.explain {
            line.push_str(" (explain)");
        }
        // An HTTP API request (protocol 1.13): what was asked and answered.
        if e.transport == "http" {
            line.push_str(&format!(
                " (http {} {} {})",
                e.http_method, e.http_path, e.http_status
            ));
        }
        let outcome = match e.outcome() {
            v1::ServerLogOutcome::Ok => "ok",
            v1::ServerLogOutcome::Error => "error",
            v1::ServerLogOutcome::Cancelled => "cancelled",
            v1::ServerLogOutcome::Disconnected => "disconnected",
            v1::ServerLogOutcome::Unspecified => "?",
        };
        line.push_str(&format!(": {outcome} in {}", duration(e.elapsed_micros)));
        if e.request() == v1::FrameType::Execute && e.outcome() == v1::ServerLogOutcome::Ok {
            line.push_str(&format!(", {} items", e.items));
        }
        if let Some(err) = &e.error {
            line.push_str(&format!(
                ", {}:{}: {}",
                err.prefix, err.local_name, err.message
            ));
        }
        writeln!(out, "{line}")?;
        for q in e.query.lines() {
            writeln!(out, "    {q}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn printed(f: impl FnOnce(&mut Vec<u8>) -> std::io::Result<()>) -> String {
        let mut out = Vec::new();
        f(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn times_and_sizes() {
        assert_eq!(time(0), "1970-01-01 00:00:00Z");
        assert_eq!(time(1_795_131_649_123), "2026-11-19 23:40:49Z");
        assert_eq!(time(951_782_400_000), "2000-02-29 00:00:00Z");
        assert_eq!(time(-1), "1969-12-31 23:59:59Z");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(4_096), "4.1 kB");
        assert_eq!(size(12_345_678), "12.3 MB");
        assert_eq!(size(2_000_000_000), "2.0 GB");
        assert_eq!(duration(1_500), "1.5 ms");
        assert_eq!(duration(2_500_000), "2.5 s");
    }

    #[test]
    fn backups() {
        let b = v1::BackupInfo {
            database: "dict".into(),
            id: "20261123-174544-1".into(),
            created_unix_millis: 1_795_131_649_123,
            records: 12,
            bytes: 8_192,
        };
        assert_eq!(
            printed(|o| print_backed_up(&b, o)),
            "backed up dict as 20261123-174544-1: 12 records, 8.2 kB\n"
        );
        assert_eq!(
            printed(|o| print_backups(&[b], o)),
            "dict 20261123-174544-1  2026-11-19 23:40:49Z  12 records, 8.2 kB\n"
        );
        assert_eq!(printed(|o| print_backups(&[], o)), "no backups\n");
    }

    #[test]
    fn metrics() {
        let m = v1::Metrics {
            server_version: "0.3.1".into(),
            uptime_millis: 90_000,
            connections: vec![v1::ConnectionMetrics {
                transport: "ratatoskr".into(),
                open: 1,
                total: 3,
            }],
            bucket_bounds_seconds: vec![0.01],
            requests: vec![v1::RequestMetrics {
                request: v1::FrameType::Execute as i32,
                ok: 3,
                error: 1,
                total_micros: 8_000,
                buckets: vec![4, 0],
                ..v1::RequestMetrics::default()
            }],
            http_statuses: vec![
                v1::HttpStatusCount {
                    status: 200,
                    count: 3,
                },
                v1::HttpStatusCount {
                    status: 401,
                    count: 1,
                },
            ],
            http_total_micros: 4_000,
            http_buckets: vec![4, 0],
            databases: vec![
                v1::DatabaseSize {
                    database: "dict".into(),
                    bytes: 2_500_000,
                    log_bytes: Some(500_000),
                    writable: Some(true),
                },
                v1::DatabaseSize {
                    database: "full".into(),
                    bytes: 2_500_000,
                    log_bytes: Some(500_000),
                    writable: Some(false),
                },
                // As a server before protocol 1.20 answers.
                v1::DatabaseSize {
                    database: "old".into(),
                    bytes: 2_500_000,
                    ..v1::DatabaseSize::default()
                },
            ],
            disks: vec![v1::DiskSpace {
                folder: "databases".into(),
                free_bytes: 3_000_000,
                size_bytes: 9_000_000,
            }],
            memory_bytes: Some(4_000_000),
        };
        let text = printed(|o| print_metrics(&m, o));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "server 0.3.1, up 90.0 s");
        assert_eq!(lines[1], "connections (ratatoskr): 1 open, 3 since start");
        assert!(lines[2].starts_with("request "), "{text}");
        assert!(lines[3].starts_with("Execute "), "{text}");
        assert!(lines[3].ends_with("2.0 ms"), "{text}");
        assert_eq!(lines[4], "HTTP API: 200 x3, 401 x1; average 1.0 ms");
        assert_eq!(lines[5], "database dict: 2.5 MB, 500.0 kB of it log");
        assert_eq!(
            lines[6],
            "database full: 2.5 MB, 500.0 kB of it log; takes no changes, \
             the server's log says why"
        );
        assert_eq!(lines[7], "database old: 2.5 MB");
        assert_eq!(lines[8], "disk of the databases: 3.0 MB free of 9.0 MB");
        assert_eq!(lines[9], "memory: 4.0 MB");
    }

    #[test]
    fn limits() {
        let state = |configured, kept, in_force| v1::LimitsState {
            query_cores: in_force,
            configured_query_cores: configured,
            kept_query_cores: kept,
            default_query_cores: 4,
            most_query_cores: 64,
        };
        assert_eq!(
            printed(|o| print_limits(&state(0, 0, 4), o)),
            "a query may use 4 threads  the default: the machine's cores, up to 4 \
             (at most 64 can be set)\n"
        );
        assert_eq!(
            printed(|o| print_limits(&state(0, 2, 2), o)),
            "a query may use 2 threads  set by an administrator (default 4, at most 64)\n"
        );
        assert_eq!(
            printed(|o| print_limits(&state(8, 2, 8), o)),
            "a query may use 8 threads  set in the server's configuration, \
             and only changed there\n\
             an administrator's 2 is kept, and holds once the configuration names none\n"
        );
    }

    #[test]
    fn sandbox() {
        let s = v1::SandboxState {
            folder_roots: vec!["/srv/editions".into()],
            fixed_folders: vec![v1::OpenFolder {
                path: "/srv/import".into(),
                writable: false,
            }],
            added_folders: vec![v1::OpenFolder {
                path: "/srv/editions/out".into(),
                writable: true,
            }],
            fixed_hosts: vec!["*.example.org".into()],
            added_hosts: vec!["http://intranet:8080".into()],
        };
        assert_eq!(
            printed(|o| print_sandbox(&s, o)),
            "folder /srv/import  read only, configuration\n\
             folder /srv/editions/out  read and write, added\n\
             host *.example.org  configuration\n\
             host http://intranet:8080  added\n\
             folder root /srv/editions  administrators may open folders under it\n"
        );
        assert_eq!(
            printed(|o| print_sandbox(&v1::SandboxState::default(), o)),
            "nothing is open to your queries\n"
        );
    }

    #[test]
    fn schemas() {
        let s = v1::SchemaState {
            fixed_sites: vec!["tei-c.org".into()],
            added_sites: Vec::new(),
            copies: vec![v1::SchemaCopy {
                url: "http://example.org/s.xsd".into(),
                source: "http://example.org/s.xsd".into(),
                bytes: 512,
                fetched_millis: 0,
                plain_http: true,
            }],
        };
        assert_eq!(
            printed(|o| print_schemas(&s, o)),
            "sites from the configuration: tei-c.org\nsites added: none\n\
             http://example.org/s.xsd  512 B, fetched 1970-01-01 00:00:00Z (plain http)\n"
        );
        assert_eq!(
            printed(|o| print_schemas(&v1::SchemaState::default(), o)),
            "sites from the configuration: none\nsites added: none\nno copies\n"
        );
    }

    #[test]
    fn log_entries() {
        let entries = [
            v1::ServerLogEntry {
                id: 1,
                user: "admin".into(),
                address: "127.0.0.1".into(),
                request: v1::FrameType::AuthStart as i32,
                detail: "SCRAM-SHA-256-PLUS".into(),
                outcome: v1::ServerLogOutcome::Ok as i32,
                elapsed_micros: 2_000,
                ..v1::ServerLogEntry::default()
            },
            v1::ServerLogEntry {
                id: 2,
                user: "admin".into(),
                request: v1::FrameType::Execute as i32,
                database: "dict".into(),
                path: "a.xml".into(),
                query: "for $e in //e\nreturn $e".into(),
                outcome: v1::ServerLogOutcome::Ok as i32,
                elapsed_micros: 500,
                items: 2,
                ..v1::ServerLogEntry::default()
            },
            v1::ServerLogEntry {
                id: 3,
                user: "admin".into(),
                request: v1::FrameType::DropDatabase as i32,
                database: "none".into(),
                outcome: v1::ServerLogOutcome::Error as i32,
                error: Some(v1::Error {
                    prefix: "urdr".into(),
                    local_name: "RES0001".into(),
                    message: "no database none".into(),
                    ..v1::Error::default()
                }),
                ..v1::ServerLogEntry::default()
            },
        ];
        let http = v1::ServerLogEntry {
            id: 4,
            user: "ada".into(),
            request: v1::FrameType::RetrieveDocument as i32,
            database: "dict".into(),
            path: "c/a.xml".into(),
            outcome: v1::ServerLogOutcome::Ok as i32,
            elapsed_micros: 1_000,
            transport: "http".into(),
            http_method: "GET".into(),
            http_path: "/v1/databases/dict/documents/c/a.xml".into(),
            http_status: 200,
            ..v1::ServerLogEntry::default()
        };
        assert_eq!(
            printed(|o| print_log(std::slice::from_ref(&http), o)),
            "4 1970-01-01 00:00:00Z ada RetrieveDocument dict c/a.xml \
             (http GET /v1/databases/dict/documents/c/a.xml 200): ok in 1.0 ms\n"
        );
        assert_eq!(
            printed(|o| print_log(&entries, o)),
            "1 1970-01-01 00:00:00Z admin@127.0.0.1 login SCRAM-SHA-256-PLUS: ok in 2.0 ms\n\
             2 1970-01-01 00:00:00Z admin Execute dict a.xml: ok in 0.5 ms, 2 items\n    \
             for $e in //e\n    return $e\n\
             3 1970-01-01 00:00:00Z admin DropDatabase none: error in 0.0 ms, \
             urdr:RES0001: no database none\n"
        );
    }
}
