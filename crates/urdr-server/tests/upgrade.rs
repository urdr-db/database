//! `urdr upgrade` on a data directory written by the last 0.3 release
//! (decision `format-upgrade`): the check reports what the upgrade would
//! do, the upgrade does it, and afterwards every database is current.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Read as _;
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_urdr");
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/format");

/// Unpacks the gzipped databases folder `name` of `testdata/format` into
/// `<data>/databases`.
fn unpack(name: &str, data: &Path) {
    for db in std::fs::read_dir(Path::new(FIXTURES).join(name)).unwrap() {
        let db = db.unwrap();
        let to = data.join("databases").join(db.file_name());
        std::fs::create_dir_all(&to).unwrap();
        for f in std::fs::read_dir(db.path()).unwrap() {
            let f = f.unwrap();
            let file_name = f.file_name().into_string().unwrap();
            let Some(plain) = file_name.strip_suffix(".gz") else {
                continue;
            };
            let mut bytes = Vec::new();
            flate2::read::GzDecoder::new(std::fs::File::open(f.path()).unwrap())
                .read_to_end(&mut bytes)
                .unwrap();
            std::fs::write(to.join(plain), bytes).unwrap();
        }
    }
}

fn upgrade(data: &Path, check: bool) -> String {
    let mut cmd = Command::new(BIN);
    cmd.args(["upgrade", "--data-dir"]).arg(data);
    if check {
        cmd.arg("--check");
    }
    let out = cmd.output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

#[test]
fn a_0_3_data_directory_upgrades() {
    let dir = tempfile::tempdir().unwrap();
    unpack("v1-0.3.1", dir.path());
    let current = urdr_engine::DATA_FORMAT_VERSION;
    let now_current = format!(
        "dict: data format {current}, current\n\
         0 of 1 databases need an upgrade to data format {current}\n"
    );
    // 0.3.1 wrote data format 1.
    if current == 1 {
        assert_eq!(upgrade(dir.path(), true), now_current);
        // Nothing to do, so nothing is said and no backup is made.
        assert_eq!(upgrade(dir.path(), false), "");
        assert!(!dir.path().join("backups").join("dict").exists());
    } else {
        assert_eq!(
            upgrade(dir.path(), true),
            format!(
                "dict: data format 1, needs an upgrade to {current}\n\
                 1 of 1 databases need an upgrade to data format {current}\n"
            )
        );
        let done = upgrade(dir.path(), false);
        assert!(
            done.starts_with(&format!(
                "dict: upgraded from data format 1 to {current}; backup "
            )),
            "{done}"
        );
    }
    assert_eq!(upgrade(dir.path(), true), now_current);
}
