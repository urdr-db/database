//! `urdr_compare::xslt`: a transformation run again with the compiled
//! stylesheet kept gives what a fresh run gives, and a changed stylesheet
//! is compiled again (X-02, decision `stylesheet-cache`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use urdr_compare::xslt::{Job, run, run_kept};
use urdr_xslt::StylesheetCache;

const SOURCE: &str = "<list><item>b</item><item>a</item></list>";

fn stylesheet(separator: &str) -> String {
    format!(
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="text"/>
  <xsl:template match="/">
    <xsl:value-of select="sort(//item)" separator="{separator}"/>
  </xsl:template>
</xsl:stylesheet>"#
    )
}

fn text(job: &Job, kept: Option<&StylesheetCache>) -> String {
    let (output, _) = match kept {
        Some(kept) => run_kept(job, kept),
        None => run(job),
    }
    .unwrap();
    String::from_utf8(output.principal).unwrap()
}

#[test]
fn a_kept_stylesheet_runs_as_a_fresh_one() {
    let dir = tempfile::tempdir().unwrap();
    let xsl = dir.path().join("s.xsl");
    let source = dir.path().join("d.xml");
    std::fs::write(&xsl, stylesheet(",")).unwrap();
    std::fs::write(&source, SOURCE).unwrap();
    let job = Job {
        stylesheet: xsl.clone(),
        source: Some(source),
        initial_template: None,
        params: Vec::new(),
        root: dir.path().to_path_buf(),
    };
    assert_eq!(text(&job, None), "a,b");

    let kept = StylesheetCache::default();
    assert_eq!(text(&job, Some(&kept)), "a,b");
    assert_eq!(kept.len(), 1);
    // The second run finds the stylesheet and its plan.
    assert_eq!(text(&job, Some(&kept)), "a,b");
    assert_eq!(kept.len(), 1);

    // A stylesheet whose text changed is compiled again.
    std::fs::write(&xsl, stylesheet(" ")).unwrap();
    assert_eq!(text(&job, Some(&kept)), "a b");
    assert_eq!(text(&job, None), "a b");
}
