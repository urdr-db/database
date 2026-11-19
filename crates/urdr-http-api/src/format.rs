//! Answers in JSON or XML, as the request's `Accept` header asks.

use axum::http::{HeaderMap, StatusCode, header};

use crate::error::ApiError;

/// The answer format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// `application/json`, the default.
    Json,
    /// `application/xml`.
    Xml,
}

impl Format {
    /// The format `Accept` asks for: the acceptable one with the highest
    /// quality, JSON on a tie or without the header. `406` if it accepts
    /// neither.
    pub fn from_headers(headers: &HeaderMap) -> Result<Self, ApiError> {
        let Some(accept) = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) else {
            return Ok(Format::Json);
        };
        let mut best: Option<(f32, Format)> = None;
        for range in accept.split(',') {
            let mut parts = range.split(';');
            let media = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
            let q = parts
                .filter_map(|p| p.trim().strip_prefix("q="))
                .find_map(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            let format = match media.as_str() {
                "application/json" | "*/*" | "application/*" => Format::Json,
                "application/xml" | "text/xml" | "text/*" => Format::Xml,
                _ => continue,
            };
            if q <= 0.0 {
                continue;
            }
            let better = match best {
                None => true,
                Some((bq, bf)) => {
                    q > bq || (q == bq && bf == Format::Xml && format == Format::Json)
                }
            };
            if better {
                best = Some((q, format));
            }
        }
        best.map(|(_, f)| f).ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_ACCEPTABLE,
                "urdr:HTTP0002",
                "this answer is available as application/json or application/xml",
            )
        })
    }

    /// The `Content-Type` of answers in this format.
    pub fn content_type(self) -> &'static str {
        match self {
            Format::Json => "application/json",
            Format::Xml => "application/xml; charset=utf-8",
        }
    }
}

/// `text` with `&`, `<`, `>` and `"` escaped, for XML content and
/// attribute values.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

/// Microseconds since the Unix epoch as an RFC 3339 UTC timestamp, such
/// as `2026-11-19T23:40:49.123456Z`.
pub fn timestamp(micros: i64) -> String {
    let secs = micros.div_euclid(1_000_000);
    let frac = micros.rem_euclid(1_000_000);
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
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{frac:06}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use axum::http::HeaderValue;

    fn accept(value: &str) -> Result<Format, ApiError> {
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT, HeaderValue::from_str(value).unwrap());
        Format::from_headers(&h)
    }

    #[test]
    fn negotiation() {
        assert_eq!(Format::from_headers(&HeaderMap::new()), Ok(Format::Json));
        assert_eq!(accept("application/json"), Ok(Format::Json));
        assert_eq!(accept("application/xml"), Ok(Format::Xml));
        assert_eq!(accept("text/xml"), Ok(Format::Xml));
        assert_eq!(accept("*/*"), Ok(Format::Json));
        assert_eq!(
            accept("application/xml, application/json"),
            Ok(Format::Json)
        );
        assert_eq!(
            accept("application/json;q=0.5, application/xml"),
            Ok(Format::Xml)
        );
        assert_eq!(accept("text/html, application/xml;q=0.9"), Ok(Format::Xml));
        assert_eq!(accept("application/json;q=0, text/xml"), Ok(Format::Xml));
        assert_eq!(
            accept("text/html").unwrap_err().status,
            StatusCode::NOT_ACCEPTABLE
        );
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00.000000Z");
        assert_eq!(
            timestamp(1_795_131_649_123_456),
            "2026-11-19T23:40:49.123456Z"
        );
        assert_eq!(
            timestamp(951_782_400_000_000),
            "2000-02-29T00:00:00.000000Z"
        );
        assert_eq!(timestamp(-1), "1969-12-31T23:59:59.999999Z");
    }

    #[test]
    fn escaping() {
        assert_eq!(escape(r#"a<b & "c">"#), "a&lt;b &amp; &quot;c&quot;&gt;");
    }
}
