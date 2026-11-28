//! The backup schedule's runs against a real engine (decision
//! `backup-schedule`): every database, or those named, backed up; the
//! newest scheduled backups kept; failures counted on the metrics page.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use urdr_engine::{AccessControl, Engine, ScramCredential};
use urdr_server::config::BackupSchedule;
use urdr_server::metrics::Metrics;
use urdr_server::schedule::run_once;

#[tokio::test]
async fn each_run_backs_up_and_keeps_the_newest() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let engine = Engine::open(
        dir.path().join("databases"),
        Arc::new(AccessControl::in_memory(admin)),
    )
    .unwrap()
    .with_backups(dir.path().join("nas"))
    .unwrap();
    let s = engine.session("admin");
    s.create_database("dict").unwrap();
    s.create_database("letters").unwrap();
    let manual = s.backup_database("dict").unwrap();
    let metrics = Metrics::default();
    let every = BackupSchedule {
        every: Duration::from_secs(3600),
        at: None,
        keep: 1,
        databases: Vec::new(),
    };
    for _ in 0..3 {
        run_once(&engine, &every, &metrics).await;
    }
    let backups = s.list_backups(None).unwrap();
    let of = |db: &str| backups.iter().filter(|b| b.database == db).count();
    // One scheduled backup of each, and the one made by hand.
    assert_eq!((of("dict"), of("letters")), (2, 1));
    assert!(backups.iter().any(|b| b.id == manual.id));

    let named = BackupSchedule {
        databases: vec!["letters".into(), "gone".into()],
        ..every
    };
    run_once(&engine, &named, &metrics).await;
    let page = metrics.render();
    for line in [
        "urdr_scheduled_backups_total{database=\"dict\",outcome=\"ok\"} 3",
        "urdr_scheduled_backups_total{database=\"letters\",outcome=\"ok\"} 4",
        "urdr_scheduled_backups_total{database=\"gone\",outcome=\"failed\"} 1",
        "urdr_scheduled_backup_last_success_timestamp_seconds{database=\"letters\"} ",
    ] {
        assert!(page.contains(line), "{line} in {page}");
    }
    assert!(!page.contains("last_success_timestamp_seconds{database=\"gone\"}"));
}
