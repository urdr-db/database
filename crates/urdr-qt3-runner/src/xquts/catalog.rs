//! Reading the XQUTS catalog (`XQUTSCatalog.xml`).
//!
//! The catalog nests test groups; a group may declare that its tests
//! need an optional feature (`<depends-on><feature supported="…">`).
//! Each test case has one or more *states*, run in order on the same
//! documents: typically an updating query, then a query that reads the
//! changed documents and is compared with an expected result.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::catalog::CatalogError;
use crate::xml::{self, Element};

/// The whole suite.
#[derive(Debug, Clone)]
pub struct XqutsCatalog {
    /// The suite directory.
    pub root: PathBuf,
    /// Source documents by ID.
    pub sources: HashMap<String, PathBuf>,
    /// The schema ID of each source document that names one: a
    /// schema-aware processor reads the document validated against it.
    pub source_schemas: HashMap<String, String>,
    /// Schemas by ID.
    pub schemas: HashMap<String, XqutsSchema>,
    /// Groups that hold test cases, in catalog order.
    pub groups: Vec<XqutsGroup>,
}

/// A schema of the suite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XqutsSchema {
    /// Its target namespace.
    pub uri: String,
    /// The schema document.
    pub file: PathBuf,
}

/// A test group with test cases of its own.
#[derive(Debug, Clone)]
pub struct XqutsGroup {
    /// The names of the group and its ancestors, joined by ` / `.
    pub name: String,
    /// The features the group and its ancestors depend on.
    pub features: Vec<FeatureDependency>,
    /// Its test cases.
    pub cases: Vec<XqutsCase>,
}

/// A dependency on an optional feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureDependency {
    /// The feature, such as `revalidation:skip` or `put:comment`.
    pub name: String,
    /// Whether the tests need the feature (`true`) or need it to be
    /// missing (`false`).
    pub supported: bool,
}

/// One test case.
#[derive(Debug, Clone)]
pub struct XqutsCase {
    /// Its name, unique in the suite.
    pub name: String,
    /// `standard` or `runtime-error`.
    pub scenario: String,
    /// The states, in order.
    pub states: Vec<XqutsState>,
}

/// One state: a query, what it reads, and what it should give.
#[derive(Debug, Clone)]
pub struct XqutsState {
    /// The query file.
    pub query: PathBuf,
    /// External variables bound to source documents or their URIs.
    pub inputs: Vec<XqutsInput>,
    /// Acceptable results; any one of them passes.
    pub outputs: Vec<XqutsOutput>,
    /// Acceptable error codes; when present, the state must raise one.
    pub errors: Vec<String>,
}

/// An external variable of a state's query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XqutsInput {
    /// The variable's local name.
    pub variable: String,
    /// The source ID.
    pub source: String,
    /// `true` for `<input-URI>` (the variable holds the source's URI),
    /// `false` for `<input-file>` (it holds the document).
    pub uri: bool,
}

/// An expected result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XqutsOutput {
    /// The file holding it.
    pub file: PathBuf,
    /// How to compare.
    pub compare: Compare,
}

/// How a result is compared with the expected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    /// As an XML document.
    Xml,
    /// As XML content with several top-level nodes.
    Fragment,
    /// As text, wrapped in an element.
    Text,
    /// Only whether the query succeeded.
    Ignore,
    /// By a person: the runner only checks that the query succeeded.
    Inspect,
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

impl XqutsCatalog {
    /// Reads `XQUTSCatalog.xml` in `root`.
    ///
    /// # Errors
    /// If the catalog cannot be read or is not as expected.
    pub fn load(root: &Path) -> Result<XqutsCatalog, CatalogError> {
        let file = root.join("XQUTSCatalog.xml");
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
        let mut catalog = XqutsCatalog {
            root: root.to_path_buf(),
            sources: HashMap::new(),
            source_schemas: HashMap::new(),
            schemas: HashMap::new(),
            groups: Vec::new(),
        };
        for child in doc.elements() {
            match child.local_name() {
                "sources" => {
                    for s in child.elements() {
                        if !matches!(s.local_name(), "source" | "schema") {
                            continue;
                        }
                        let id = cx.req(s, "ID")?.to_owned();
                        let path = root.join(cx.req(s, "FileName")?);
                        match s.local_name() {
                            "source" => {
                                if let Some(schema) = s.attr("schema") {
                                    catalog.source_schemas.insert(id.clone(), schema.to_owned());
                                }
                                catalog.sources.insert(id, path);
                            }
                            "schema" => {
                                let uri = cx.req(s, "uri")?.to_owned();
                                catalog.schemas.insert(id, XqutsSchema { uri, file: path });
                            }
                            _ => {}
                        }
                    }
                }
                "test-group" => group(&cx, child, &[], &[], &mut catalog.groups)?,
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
    features: &[FeatureDependency],
    out: &mut Vec<XqutsGroup>,
) -> Result<(), CatalogError> {
    let name = cx.req(el, "name")?;
    let mut path = path.to_vec();
    path.push(name);
    let mut features = features.to_vec();
    // `<depends-on>` sits in `<GroupInfo>`.
    let info = el.elements().filter(|e| e.local_name() == "GroupInfo");
    for dep in el
        .elements()
        .chain(info.flat_map(Element::elements))
        .filter(|e| e.local_name() == "depends-on")
    {
        for f in dep.elements().filter(|e| e.local_name() == "feature") {
            features.push(FeatureDependency {
                name: f.text().trim().to_owned(),
                supported: f.attr("supported") != Some("false"),
            });
        }
    }
    let mut cases = Vec::new();
    // A placeholder keeps this group before its subgroups.
    let index = out.len();
    out.push(XqutsGroup {
        name: path.join(" / "),
        features: features.clone(),
        cases: Vec::new(),
    });
    for child in el.elements() {
        match child.local_name() {
            "test-case" => cases.push(case(cx, child)?),
            "test-group" => group(cx, child, &path, &features, out)?,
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

fn case(cx: &Cx<'_>, el: &Element) -> Result<XqutsCase, CatalogError> {
    let name = cx.req(el, "name")?.to_owned();
    let file_path = cx.req(el, "FilePath")?;
    let mut states = Vec::new();
    for s in el.elements().filter(|e| e.local_name() == "state") {
        let mut query = None;
        let mut state = XqutsState {
            query: PathBuf::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            errors: Vec::new(),
        };
        for c in s.elements() {
            match c.local_name() {
                "query" => {
                    let q = cx.req(c, "name")?;
                    query = Some(cx.query_dir.join(format!("{file_path}{q}{}", cx.extension)));
                }
                kind @ ("input-file" | "input-URI") => state.inputs.push(XqutsInput {
                    variable: cx.req(c, "variable")?.to_owned(),
                    source: c.text().trim().to_owned(),
                    uri: kind == "input-URI",
                }),
                "output-file" => {
                    let compare = match cx.req(c, "compare")? {
                        "XML" => Compare::Xml,
                        "Fragment" => Compare::Fragment,
                        "Text" => Compare::Text,
                        "Ignore" => Compare::Ignore,
                        "Inspect" => Compare::Inspect,
                        other => return Err(cx.err(c, &format!("unknown comparison {other}"))),
                    };
                    state.outputs.push(XqutsOutput {
                        file: cx
                            .result_dir
                            .join(format!("{file_path}{}", c.text().trim())),
                        compare,
                    });
                }
                "expected-error" => state.errors.push(c.text().trim().to_owned()),
                _ => {}
            }
        }
        state.query = query.ok_or_else(|| cx.err(s, "<state> has no <query>"))?;
        states.push(state);
    }
    if states.is_empty() {
        return Err(cx.err(el, "test case has no <state>"));
    }
    Ok(XqutsCase {
        name,
        scenario: el.attr("scenario").unwrap_or("standard").to_owned(),
        states,
    })
}
