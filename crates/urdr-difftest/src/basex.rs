//! Runs jobs on BaseX, started as `java -cp <basex.jar> org.basex.BaseX`.
//!
//! The documents and a jobs file are written to a work directory, and
//! one BaseX run executes `drivers/basex.xq`, which evaluates every query
//! with `xquery:eval` and prints the results as JSON.

use std::path::PathBuf;
use std::process::Command;

use crate::{Doc, Job, Outcome, Processor, ProcessorError, jobs_xml, parse_driver_json};

const DRIVER: &str = include_str!("../drivers/basex.xq");

/// BaseX from a jar file, with `java` from `PATH`.
#[derive(Debug)]
pub struct BaseX {
    jar: PathBuf,
    work: PathBuf,
}

impl BaseX {
    /// BaseX from `jar` (for example `basex-13.0.jar` from Maven Central),
    /// writing its files under `work`.
    #[must_use]
    pub fn new(jar: PathBuf, work: PathBuf) -> Self {
        Self { jar, work }
    }
}

impl Processor for BaseX {
    fn name(&self) -> String {
        "BaseX".to_owned()
    }

    fn run(&mut self, docs: &[Doc], jobs: &[Job<'_>]) -> Result<Vec<Outcome>, ProcessorError> {
        let docs_dir = self.work.join("docs");
        if self.work.exists() {
            std::fs::remove_dir_all(&self.work)?;
        }
        std::fs::create_dir_all(&docs_dir)?;
        for d in docs {
            std::fs::write(docs_dir.join(&d.name), &d.data)?;
        }
        let abs = std::path::absolute(&docs_dir)?;
        let jobs_file = self.work.join("jobs.xml");
        std::fs::write(
            &jobs_file,
            jobs_xml(docs, jobs, |d| {
                abs.join(&d.name).to_string_lossy().into_owned()
            }),
        )?;
        let driver = self.work.join("driver.xq");
        std::fs::write(&driver, DRIVER)?;
        let out = Command::new("java")
            .arg("-cp")
            .arg(&self.jar)
            .arg("org.basex.BaseX")
            .arg(format!(
                "-bjobs={}",
                std::path::absolute(&jobs_file)?.display()
            ))
            .arg(&driver)
            .output()
            .map_err(|e| ProcessorError(format!("cannot start java: {e}")))?;
        if !out.status.success() {
            return Err(ProcessorError(format!(
                "BaseX failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        parse_driver_json(&String::from_utf8_lossy(&out.stdout), jobs.len())
    }
}
