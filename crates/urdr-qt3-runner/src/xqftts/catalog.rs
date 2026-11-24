//! Reading the XQFTTS catalog (`XQFTTSCatalog.xml`).
//!
//! The catalog has the layout of the old XQTS catalogs: nested test
//! groups, each test case with one query, its input documents, the
//! expected results and errors (alternatives: any one passes), and the
//! *auxiliary resources* it needs (`<aux-URI>`): stop-word lists,
//! thesauri and a stemming dictionary, each declared once in
//! `<sources>` with the URI queries name it by.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::catalog::CatalogError;
use crate::xml::{self, Element};

pub use crate::xquts::Compare;

/// The whole suite.
#[derive(Debug, Clone)]
pub struct XqfttsCatalog {
    /// The suite directory (`TestSuiteStagingArea` of the repository).
    pub root: PathBuf,
    /// Source documents by ID.
    pub sources: HashMap<String, PathBuf>,
    /// Stop-word lists, thesauri and stemming dictionaries by ID.
    pub resources: HashMap<String, AuxResource>,
    /// Groups that hold test cases, in catalog order.
    pub groups: Vec<XqfttsGroup>,
}

/// What an auxiliary resource is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuxKind {
    /// A stop-word list: one word per line.
    StopWords,
    /// A thesaurus in the suite's `thesaurus.xsd` format.
    Thesaurus,
    /// A stemming dictionary: each line lists a stem, then words that
    /// stem to it.
    StemmingDictionary,
}

/// A stop-word list, thesaurus or stemming dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuxResource {
    /// What it is.
    pub kind: AuxKind,
    /// The URI queries name it by; `##default` makes it the default list
    /// or thesaurus. Stemming dictionaries have none.
    pub uri: Option<String>,
    /// The file. It may be missing on purpose (`intentionally-missing`):
    /// queries naming it must then fail.
    pub file: PathBuf,
}

/// A test group with test cases of its own.
#[derive(Debug, Clone)]
pub struct XqfttsGroup {
    /// The names of the group and its ancestors, joined by ` / `.
    pub name: String,
    /// Its test cases.
    pub cases: Vec<XqfttsCase>,
}

/// One test case.
#[derive(Debug, Clone)]
pub struct XqfttsCase {
    /// Its name, unique in the suite.
    pub name: String,
    /// `standard`, `parse-error` or `runtime-error`.
    pub scenario: String,
    /// The query file.
    pub query: PathBuf,
    /// External variables bound to source documents.
    pub inputs: Vec<XqfttsInput>,
    /// The source the context item is set to, if any.
    pub context_item: Option<String>,
    /// IDs of the auxiliary resources the query needs.
    pub aux: Vec<String>,
    /// Acceptable results; any one of them passes.
    pub outputs: Vec<XqfttsOutput>,
    /// Acceptable error codes, alternatives to the results.
    pub errors: Vec<String>,
}

/// An external variable bound to a source document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XqfttsInput {
    /// The variable's local name.
    pub variable: String,
    /// The source ID.
    pub source: String,
}

/// An expected result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XqfttsOutput {
    /// The file holding it.
    pub file: PathBuf,
    /// How to compare.
    pub compare: Compare,
}

struct Cx<'a> {
    file: &'a Path,
    query_dir: PathBuf,
    result_dir: PathBuf,
    extension: String,
}

impl Cx<'_> {
    fn err(&self, el: &Element, message: &str) -> CatalogError {
        CatalogError {
            file: self.file.to_path_buf(),
            line: el.line,
            message: message.to_owned(),
        }
    }

    fn req<'e>(&self, el: &'e Element, attr: &str) -> Result<&'e str, CatalogError> {
        el.attr(attr)
            .ok_or_else(|| self.err(el, &format!("<{}> lacks @{attr}", el.local_name())))
    }
}

impl XqfttsCatalog {
    /// Reads `XQFTTSCatalog.xml` in `root`.
    ///
    /// # Errors
    /// If the catalog cannot be read or is not as expected.
    pub fn load(root: &Path) -> Result<XqfttsCatalog, CatalogError> {
        let file = root.join("XQFTTSCatalog.xml");
        let text = std::fs::read_to_string(&file).map_err(|e| CatalogError {
            file: file.clone(),
            line: 0,
            message: format!("cannot read: {e}"),
        })?;
        let doc = xml::parse(&text).map_err(|e| CatalogError {
            file: file.clone(),
            line: e.line,
            message: e.message,
        })?;
        let mut cx = Cx {
            file: &file,
            query_dir: PathBuf::new(),
            result_dir: PathBuf::new(),
            extension: String::new(),
        };
        if doc.local_name() != "test-suite" {
            return Err(cx.err(&doc, "root element is not <test-suite>"));
        }
        cx.query_dir = root.join(cx.req(&doc, "XQueryQueryOffsetPath")?);
        cx.result_dir = root.join(cx.req(&doc, "ResultOffsetPath")?);
        cx.extension = cx.req(&doc, "XQueryFileExtension")?.to_owned();
        let mut catalog = XqfttsCatalog {
            root: root.to_path_buf(),
            sources: HashMap::new(),
            resources: HashMap::new(),
            groups: Vec::new(),
        };
        for child in doc.elements() {
            match child.local_name() {
                "sources" => {
                    for s in child.elements() {
                        let kind = match s.local_name() {
                            "source" => {
                                let id = cx.req(s, "ID")?.to_owned();
                                let path = root.join(cx.req(s, "FileName")?);
                                catalog.sources.insert(id, path);
                                continue;
                            }
                            "stopwords" => AuxKind::StopWords,
                            "thesaurus" => AuxKind::Thesaurus,
                            "stemming-dictionary" => AuxKind::StemmingDictionary,
                            _ => continue,
                        };
                        let id = cx.req(s, "ID")?.to_owned();
                        catalog.resources.insert(
                            id,
                            AuxResource {
                                kind,
                                uri: s.attr("uri").map(str::to_owned),
                                file: root.join(cx.req(s, "FileName")?),
                            },
                        );
                    }
                }
                "test-group" => group(&cx, child, &[], &mut catalog.groups)?,
                _ => {}
            }
        }
        Ok(catalog)
    }

    /// Total number of test cases.
    #[must_use]
    pub fn test_case_count(&self) -> usize {
        self.groups.iter().map(|g| g.cases.len()).sum()
    }
}

fn group(
    cx: &Cx<'_>,
    el: &Element,
    path: &[&str],
    out: &mut Vec<XqfttsGroup>,
) -> Result<(), CatalogError> {
    let name = cx.req(el, "name")?;
    let mut path = path.to_vec();
    path.push(name);
    let mut cases = Vec::new();
    // A placeholder keeps this group before its subgroups.
    let index = out.len();
    out.push(XqfttsGroup {
        name: path.join(" / "),
        cases: Vec::new(),
    });
    for child in el.elements() {
        match child.local_name() {
            "test-case" => cases.push(case(cx, child)?),
            "test-group" => group(cx, child, &path, out)?,
            _ => {}
        }
    }
    if cases.is_empty() {
        out.remove(index);
    } else {
        out[index].cases = cases;
    }
    Ok(())
}

fn case(cx: &Cx<'_>, el: &Element) -> Result<XqfttsCase, CatalogError> {
    let name = cx.req(el, "name")?.to_owned();
    let file_path = cx.req(el, "FilePath")?;
    let mut query = None;
    let mut case = XqfttsCase {
        name,
        scenario: el.attr("scenario").unwrap_or("standard").to_owned(),
        query: PathBuf::new(),
        inputs: Vec::new(),
        context_item: None,
        aux: Vec::new(),
        outputs: Vec::new(),
        errors: Vec::new(),
    };
    for c in el.elements() {
        match c.local_name() {
            "query" => {
                let q = cx.req(c, "name")?;
                query = Some(cx.query_dir.join(format!("{file_path}{q}{}", cx.extension)));
            }
            "input-file" => case.inputs.push(XqfttsInput {
                variable: cx.req(c, "variable")?.to_owned(),
                source: c.text().trim().to_owned(),
            }),
            "contextItem" => case.context_item = Some(c.text().trim().to_owned()),
            "aux-URI" => case.aux.push(c.text().trim().to_owned()),
            "output-file" => {
                let compare = match cx.req(c, "compare")? {
                    "XML" => Compare::Xml,
                    "Fragment" => Compare::Fragment,
                    "Text" => Compare::Text,
                    "Ignore" => Compare::Ignore,
                    "Inspect" => Compare::Inspect,
                    other => return Err(cx.err(c, &format!("unknown comparison {other}"))),
                };
                case.outputs.push(XqfttsOutput {
                    file: cx
                        .result_dir
                        .join(format!("{file_path}{}", c.text().trim())),
                    compare,
                });
            }
            "expected-error" => case.errors.push(c.text().trim().to_owned()),
            _ => {}
        }
    }
    case.query = query.ok_or_else(|| cx.err(el, "test case has no <query>"))?;
    Ok(case)
}
