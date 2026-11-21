//! `\log`: the server's request log (spec/protocol §4d, decision
//! `server-log`), one line per entry, oldest first.

use urdr_client::v1::{self, FrameType, ServerLogEntry, ServerLogOutcome};

/// Entries `\log` shows without a count.
pub(crate) const DEFAULT_COUNT: u32 = 20;

/// Characters of a query `\log` shows; the rest is cut with `…`.
const QUERY_CHARS: usize = 60;

/// The lines `\log` prints for `entries`.
pub(crate) fn lines(entries: &[ServerLogEntry]) -> Vec<String> {
    entries.iter().map(line).collect()
}

/// One entry, such as
/// `2026-11-21 19:20:01  admin@127.0.0.1  Execute library books.xml
/// "count(//book)"  ok, 3 items  1.2 ms`.
fn line(e: &ServerLogEntry) -> String {
    let mut who = e.user.clone();
    if who.is_empty() {
        who.push('-');
    }
    if !e.address.is_empty() {
        who.push('@');
        who.push_str(&e.address);
    }
    let mut what = vec![request_name(e)];
    if !e.http_route.is_empty() {
        what.push(format!("via {}", e.http_route));
    }
    for part in [&e.database, &e.path, &e.detail] {
        if !part.is_empty() {
            what.push(part.clone());
        }
    }
    if !e.query.is_empty() {
        what.push(format!("{:?}", short_query(&e.query)));
    }
    format!(
        "{}  {who}  {}  {}  {}",
        time(e.started_unix_millis),
        what.join(" "),
        outcome(e),
        millis(e.elapsed_micros)
    )
}

/// `FRAME_TYPE_LIST_DATABASES` as `ListDatabases`; a login as `Login`.
fn request_name(e: &ServerLogEntry) -> String {
    let request = FrameType::try_from(e.request).unwrap_or(FrameType::Unspecified);
    match request {
        FrameType::AuthStart => return "Login".into(),
        FrameType::Execute if e.explain => return "Explain".into(),
        FrameType::Unspecified if !e.http_route.is_empty() => return "HTTP".into(),
        _ => {}
    }
    request
        .as_str_name()
        .trim_start_matches("FRAME_TYPE_")
        .split('_')
        .map(|w| {
            let mut w = w.to_ascii_lowercase();
            if let Some(first) = w.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            w
        })
        .collect()
}

/// The query's first line, at most [`QUERY_CHARS`] characters.
fn short_query(query: &str) -> String {
    let first = query.trim().lines().next().unwrap_or_default();
    let mut short: String = first.chars().take(QUERY_CHARS).collect();
    if short.len() < first.len() || first.len() < query.trim().len() {
        short.push('…');
    }
    short
}

fn outcome(e: &ServerLogEntry) -> String {
    let outcome = ServerLogOutcome::try_from(e.outcome).unwrap_or(ServerLogOutcome::Unspecified);
    let mut text = match outcome {
        ServerLogOutcome::Ok => "ok".to_owned(),
        ServerLogOutcome::Cancelled => "cancelled".to_owned(),
        ServerLogOutcome::Disconnected => "disconnected".to_owned(),
        ServerLogOutcome::Error | ServerLogOutcome::Unspecified => "error".to_owned(),
    };
    if e.http_status != 0 && outcome != ServerLogOutcome::Ok {
        text.push_str(&format!(" {}", e.http_status));
    }
    if let Some(v1::Error {
        prefix,
        local_name,
        message,
        ..
    }) = &e.error
    {
        text.push_str(&format!(" {prefix}:{local_name} {message}"));
    }
    if outcome == ServerLogOutcome::Ok && e.request == FrameType::Execute as i32 && !e.explain {
        let s = if e.items == 1 { "" } else { "s" };
        text.push_str(&format!(", {} item{s}", e.items));
    }
    text
}

fn millis(micros: u64) -> String {
    // Display only: a rounding error far below a microsecond is fine.
    #[allow(clippy::cast_precision_loss)]
    let ms = micros as f64 / 1000.0;
    format!("{ms:.1} ms")
}

/// Milliseconds since the Unix epoch as `2026-11-21 19:20:01`, UTC.
fn time(millis: i64) -> String {
    let secs = millis.div_euclid(1000);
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
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_as_lines() {
        let query = ServerLogEntry {
            started_unix_millis: 1_795_288_801_000,
            user: "admin".into(),
            address: "127.0.0.1".into(),
            request: FrameType::Execute as i32,
            database: "library".into(),
            path: "books.xml".into(),
            query: "count(//book)\n+ 1".into(),
            outcome: ServerLogOutcome::Ok as i32,
            elapsed_micros: 1250,
            items: 3,
            ..ServerLogEntry::default()
        };
        let http = ServerLogEntry {
            started_unix_millis: 0,
            user: "ada".into(),
            request: FrameType::ListDatabases as i32,
            outcome: ServerLogOutcome::Error as i32,
            http_route: "GET /v1/databases".into(),
            http_status: 401,
            error: Some(v1::Error {
                prefix: "urdr".into(),
                local_name: "AUTH0001".into(),
                message: "wrong user name or password".into(),
                ..v1::Error::default()
            }),
            ..ServerLogEntry::default()
        };
        let login = ServerLogEntry {
            started_unix_millis: 0,
            request: FrameType::AuthStart as i32,
            detail: "SCRAM-SHA-256-PLUS".into(),
            outcome: ServerLogOutcome::Disconnected as i32,
            ..ServerLogEntry::default()
        };
        assert_eq!(
            lines(&[query, http, login]),
            [
                "2026-11-21 19:20:01  admin@127.0.0.1  Execute library books.xml \
                 \"count(//book)…\"  ok, 3 items  1.2 ms",
                "1970-01-01 00:00:00  ada  ListDatabases via GET /v1/databases  \
                 error 401 urdr:AUTH0001 wrong user name or password  0.0 ms",
                "1970-01-01 00:00:00  -  Login SCRAM-SHA-256-PLUS  disconnected  0.0 ms",
            ]
        );
    }

    #[test]
    fn long_queries_are_cut() {
        let q = "x".repeat(100);
        assert_eq!(short_query(&q).chars().count(), QUERY_CHARS + 1);
        assert_eq!(short_query("1 to 3"), "1 to 3");
    }
}
