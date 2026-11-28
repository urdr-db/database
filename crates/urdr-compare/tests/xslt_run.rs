//! `urdr_compare::xslt`: a transformation run again with the compiled
//! stylesheet kept gives what a fresh run gives, and a changed stylesheet
//! is compiled again (X-02, decision `stylesheet-cache`); and a
//! transformation gives the same on several threads as on one (decision
//! `query-cores`).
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
        cores: None,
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

/// A stylesheet whose `xsl:for-each` has turns long enough to be divided
/// between threads: each makes a tree, names a node of it, writes a
/// message and sorts.
const MANY_TURNS: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="xml" indent="no"/>
  <xsl:template match="/">
    <out>
      <xsl:for-each select="1 to 300">
        <xsl:variable name="made" as="element()"><e n="{.}"/></xsl:variable>
        <xsl:message select="."/>
        <turn id="{generate-id($made)}" at="{position()}"
              sum="{sum(sort(for $i in 1 to 400 return ($i * .) mod 97))}"/>
      </xsl:for-each>
    </out>
  </xsl:template>
</xsl:stylesheet>"#;

#[test]
fn several_threads_give_what_one_gives() {
    let dir = tempfile::tempdir().unwrap();
    let xsl = dir.path().join("s.xsl");
    let source = dir.path().join("d.xml");
    std::fs::write(&xsl, MANY_TURNS).unwrap();
    std::fs::write(&source, SOURCE).unwrap();
    let on = |cores: usize| {
        let job = Job {
            stylesheet: xsl.clone(),
            source: Some(source.clone()),
            initial_template: None,
            params: Vec::new(),
            root: dir.path().to_path_buf(),
            cores: std::num::NonZeroUsize::new(cores),
        };
        let (output, _) = run(&job).unwrap();
        (
            String::from_utf8(output.principal).unwrap(),
            output.messages,
        )
    };
    // The text with what each `id` has after the number of its tree
    // (`d7`), or with nothing of it.
    let cut = |text: &str, keep: bool| -> String {
        text.split(" id=\"")
            .map(|part| {
                let Some((id, rest)) = part.split_once('"') else {
                    return part.to_owned();
                };
                let after = id
                    .trim_start_matches('d')
                    .trim_start_matches(|c: char| c.is_ascii_digit());
                format!("{} {rest}", if keep { after } else { "" })
            })
            .collect()
    };
    // A tree made in a turn is named by the number of the loop's first
    // tree, which counts the trees the process made before and so
    // differs from run to run in one process, and then by its turn: the
    // same for every number of threads.
    let (one, messages) = on(1);
    assert_eq!(messages, 300);
    assert_eq!(one.matches("<turn ").count(), 300);
    for cores in [2, 4, 4] {
        let (several, m) = on(cores);
        assert_eq!(m, messages, "{cores} threads");
        assert_eq!(cut(&several, true), cut(&one, true), "{cores} threads");
    }
    // Without the option a tree is named by when it was made, so only
    // what `generate-id` gives differs.
    let (plain, plain_messages) = on(0);
    assert_eq!(plain_messages, messages);
    assert_eq!(cut(&plain, false), cut(&one, false));
}

/// A folder under the root is a collection of its files, as in the
/// server (decision `folder-collections`).
#[test]
fn a_folder_is_a_collection() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("letters/later")).unwrap();
    std::fs::create_dir_all(dir.path().join("outside")).unwrap();
    for (file, text) in [
        ("root/letters/l-2.xml", "<l>two</l>"),
        ("root/letters/l-1.xml", "<l>one</l>"),
        ("root/letters/notes.txt", "no XML"),
        ("root/letters/other.xml", "<o/>"),
        ("root/letters/later/l-3.xml", "<l>three</l>"),
        ("outside/secret.xml", "<s/>"),
    ] {
        std::fs::write(dir.path().join(file), text).unwrap();
    }
    let run_with = |select: &str| {
        let xsl = root.join("s.xsl");
        std::fs::write(
            &xsl,
            format!(
                r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="text"/>
  <xsl:template name="main">
    <xsl:value-of select="{select}" separator=","/>
  </xsl:template>
</xsl:stylesheet>"#
            ),
        )
        .unwrap();
        let job = Job {
            stylesheet: xsl,
            source: None,
            initial_template: Some("main".to_owned()),
            params: Vec::new(),
            root: root.clone(),
            cores: None,
        };
        run(&job).map(|(output, _)| String::from_utf8(output.principal).unwrap())
    };
    // A relative reference resolves against the stylesheet's own URI.
    assert_eq!(
        run_with("collection('letters?select=l-*.xml')/l").unwrap(),
        "one,two"
    );
    assert_eq!(run_with("count(collection('letters'))").unwrap(), "3");
    assert_eq!(
        run_with("collection('letters/?select=l-*.xml;recurse=yes')/l").unwrap(),
        "one,two,three"
    );
    assert_eq!(
        run_with("uri-collection('letters?select=*.txt') ! tokenize(., '/')[last()]").unwrap(),
        "notes.txt"
    );
    assert_eq!(
        run_with(
            "uri-collection('letters?select=l-*') ! (doc(.) is collection('letters?select=l-*')[1])"
        )
        .unwrap(),
        "true,false"
    );
    // Not a folder, a folder outside the root, a parameter not offered.
    for bad in [
        "collection('nowhere')",
        "collection('../outside')",
        "uri-collection('../outside?select=*')",
        "collection('letters?on-error=ignore')",
        "collection('letters?select=*.txt')",
    ] {
        assert!(run_with(bad).is_err(), "{bad}");
    }
}
