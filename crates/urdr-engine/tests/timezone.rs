//! The implicit timezone: UTC by default, set per engine and per query
//! (decision `implicit-timezone`).
#![allow(clippy::unwrap_used)]

use urdr_engine::{CancelToken, Engine, OutputMethod, QueryRequest, parse_timezone};

fn engine(dir: &tempfile::TempDir) -> Engine {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    Engine::open(
        dir.path(),
        std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin)),
    )
    .unwrap()
}

fn run(engine: &Engine, timezone: Option<i16>) -> Result<String, String> {
    let request = QueryRequest {
        query: "string(implicit-timezone())".into(),
        output_method: Some(OutputMethod::Json),
        implicit_timezone: timezone,
        ..QueryRequest::default()
    };
    let items = engine
        .session("admin")
        .execute(&request, &CancelToken::new())
        .map_err(|e| e.code.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.code.to_string())?;
    Ok(items
        .iter()
        .map(|i| {
            String::from_utf8_lossy(&i.data)
                .trim_matches('"')
                .to_owned()
        })
        .collect())
}

#[test]
fn utc_unless_the_engine_or_the_query_says_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let utc = engine(&dir);
    assert_eq!(run(&utc, None).unwrap(), "PT0S");
    assert_eq!(run(&utc, Some(-300)).unwrap(), "-PT5H");
    drop(utc);
    let prague = engine(&dir).with_implicit_timezone(60).unwrap();
    assert_eq!(run(&prague, None).unwrap(), "PT1H");
    assert_eq!(run(&prague, Some(0)).unwrap(), "PT0S");
    assert_eq!(run(&prague, Some(15 * 60)).unwrap_err(), "err:FODT0003");
}

#[test]
fn offsets_are_written_like_xml_schema_timezones() {
    assert_eq!(parse_timezone("+01:00"), Ok(60));
    assert_eq!(parse_timezone("-05:30"), Ok(-330));
    assert_eq!(parse_timezone("Z"), Ok(0));
    assert_eq!(parse_timezone("+14:00"), Ok(840));
    assert!(parse_timezone("+14:01").is_err());
    assert!(parse_timezone("Europe/Prague").is_err());
    assert!(parse_timezone("+1:00").is_err());
}
