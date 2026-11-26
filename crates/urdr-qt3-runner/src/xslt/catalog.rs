//! The XSLT 3.0 test catalog model and its reader.
//!
//! [`XsltCatalog::load`] reads `catalog.xml` of `w3c/xslt30-test` and every
//! test-set file it lists. Paths are resolved against the file that
//! mentions them. Like the QT3 reader, it is strict: an element it does not
//! know is an error, so a change in the suite is noticed.
//!
//! The catalog schema is `admin/catalog-schema.xsd` in the suite
//! repository.

use std::path::{Path, PathBuf};

use crate::catalog::{CatalogError, Dependency};
use crate::xml::{self, Element};

/// Namespace of the XSLT test catalog.
pub const CATALOG_NS: &str = "http://www.w3.org/2012/10/xslt-test-catalog";

/// The whole suite.
#[derive(Debug, Clone, PartialEq)]
pub struct XsltCatalog {
    /// Directory holding `catalog.xml`.
    pub root: PathBuf,
    /// Test sets in catalog order.
    pub test_sets: Vec<XsltTestSet>,
}

/// One test-set file.
#[derive(Debug, Clone, PartialEq)]
pub struct XsltTestSet {
    /// Name, for example `apply-templates`.
    pub name: String,
    /// Absolute path of the test-set file.
    pub file: PathBuf,
    /// Description text.
    pub description: String,
    /// Environments local to this set.
    pub environments: Vec<XsltEnvironment>,
    /// Dependencies that apply to every test case in the set.
    pub dependencies: Vec<Dependency>,
    /// Test cases in file order.
    pub test_cases: Vec<XsltTestCase>,
}

/// One test case.
#[derive(Debug, Clone, PartialEq)]
pub struct XsltTestCase {
    /// Unique name, for example `apply-templates-001`.
    pub name: String,
    /// Description text.
    pub description: String,
    /// Environment the transformation runs in, if any.
    pub environment: Option<XsltEnvironmentRef>,
    /// Dependencies of this test case (the set's dependencies also apply).
    pub dependencies: Vec<Dependency>,
    /// How to run the transformation.
    pub test: Transformation,
    /// The expected result.
    pub result: XsltAssertion,
}

/// A test case's environment: a reference by name or an inline definition.
#[derive(Debug, Clone, PartialEq)]
pub enum XsltEnvironmentRef {
    /// Refers to an environment of the test set.
    Named(String),
    /// Defined in the test case.
    Inline(Box<XsltEnvironment>),
}

/// Source documents, stylesheets and other resources a transformation
/// may use.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct XsltEnvironment {
    /// Name, for shared environments.
    pub name: Option<String>,
    /// Source documents.
    pub sources: Vec<XsltSource>,
    /// Stylesheets that come with the environment.
    pub stylesheets: Vec<Stylesheet>,
    /// Packages that come with the environment.
    pub packages: Vec<PackageRef>,
    /// Schemas.
    pub schemas: Vec<XsltSchema>,
    /// Available collations, by URI.
    pub collations: Vec<String>,
    /// Available collections.
    pub collections: Vec<XsltCollection>,
    /// Unparsed resources.
    pub resources: Vec<XsltResource>,
    /// Stylesheet parameters.
    pub params: Vec<XsltParam>,
    /// Output settings.
    pub outputs: Vec<Output>,
}

/// A source document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XsltSource {
    /// `role`: `.` for the global context item and initial match selection,
    /// `$name` for a stylesheet parameter, absent for a document only
    /// reachable by its URI.
    pub role: Option<String>,
    /// File holding the document.
    pub file: Option<PathBuf>,
    /// Document written inline.
    pub content: Option<String>,
    /// The catalog file an inline document is written in: its base URI,
    /// as for any XML written inside another document.
    pub content_file: Option<PathBuf>,
    /// URI under which `fn:doc` finds it.
    pub uri: Option<String>,
    /// XPath expression selecting the item to use from the document.
    pub select: Option<String>,
    /// Whether the source is read as a stream.
    pub streaming: bool,
    /// `validation`: `strict`, `lax`, `skip`...
    pub validation: Option<String>,
    /// XML version of the document.
    pub xml_version: Option<String>,
    /// The document holds the stylesheet (embedded stylesheet).
    pub defines_stylesheet: bool,
    /// XInclude processing requested.
    pub xinclude: bool,
}

/// A stylesheet module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stylesheet {
    /// The file.
    pub file: PathBuf,
    /// `principal` (the default) or `secondary`.
    pub role: Option<String>,
    /// XML version of the stylesheet document.
    pub xml_version: Option<String>,
}

impl Stylesheet {
    /// Whether this is the principal stylesheet module.
    #[must_use]
    pub fn is_principal(&self) -> bool {
        self.role.as_deref().is_none_or(|r| r == "principal")
    }
}

/// A package used by the transformation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRef {
    /// The package file.
    pub file: PathBuf,
    /// `principal` or `secondary`.
    pub role: Option<String>,
    /// Package name URI.
    pub uri: Option<String>,
    /// Package version.
    pub package_version: Option<String>,
}

/// A schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsltSchema {
    /// Schema document.
    pub file: PathBuf,
    /// Role, for example `source-reference` or `stylesheet-import`.
    pub role: Option<String>,
    /// Target namespace.
    pub uri: Option<String>,
    /// XSD version.
    pub xsd_version: Option<String>,
}

/// A collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsltCollection {
    /// Collection URI.
    pub uri: String,
    /// Documents in the collection.
    pub sources: Vec<XsltSource>,
}

/// An unparsed resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsltResource {
    /// File holding it.
    pub file: PathBuf,
    /// URI under which it is found.
    pub uri: String,
    /// Media type.
    pub media_type: Option<String>,
    /// Encoding.
    pub encoding: Option<String>,
}

/// A stylesheet or invocation parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsltParam {
    /// Parameter name, a lexical QName or EQName; absent for the
    /// positional arguments of an initial function.
    pub name: Option<String>,
    /// XPath expression for the value.
    pub select: String,
    /// Declared type.
    pub as_type: Option<String>,
    /// A static parameter, supplied at compile time.
    pub is_static: bool,
    /// A tunnel parameter.
    pub tunnel: bool,
    /// Namespaces in scope of the `param` element, `(prefix, uri)`, for
    /// prefixes in its name and expression.
    pub namespaces: Vec<(String, String)>,
}

/// How the result is delivered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    /// Serialize the principal result.
    pub serialize: Option<bool>,
    /// The serialized result must be well-formed XML.
    pub well_formed: Option<bool>,
    /// Build a tree from the raw result.
    pub tree: Option<bool>,
    /// Variable the raw result is bound to.
    pub result_var: Option<String>,
    /// Base output URI (relative to the test set), or `#absent`.
    pub file: Option<String>,
}

/// How the transformation is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Initial {
    // Names are lexical QNames; their prefixes are resolved with
    // `Transformation::namespaces`.
    /// Apply templates in this mode (`#default`, `#unnamed` or a QName),
    /// optionally to a selected value.
    Mode {
        /// Mode name.
        name: String,
        /// Initial match selection.
        select: Option<String>,
        /// Parameters of the initial mode.
        params: Vec<XsltParam>,
    },
    /// Call this named template.
    Template {
        /// Template name.
        name: String,
        /// Parameters of the template.
        params: Vec<XsltParam>,
    },
    /// Call this stylesheet function.
    Function {
        /// Function name.
        name: String,
        /// Arguments, in order.
        params: Vec<XsltParam>,
    },
}

/// A test case's `<test>` element.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Transformation {
    /// Stylesheet modules named by the test.
    pub stylesheets: Vec<Stylesheet>,
    /// Packages named by the test.
    pub packages: Vec<PackageRef>,
    /// Entry point; `None` means the default (`xsl:initial-template` if
    /// present, otherwise the default mode).
    pub initial: Option<Initial>,
    /// Stylesheet parameters (static and dynamic).
    pub params: Vec<XsltParam>,
    /// Output settings.
    pub output: Option<Output>,
    /// Streaming posture test, with the context posture.
    pub posture_and_sweep: Option<String>,
    /// Namespaces in scope of the initial-mode, -template or -function
    /// element, `(prefix, uri)`, for prefixes in its name.
    pub namespaces: Vec<(String, String)>,
}

/// An expected result. Namespaces in scope of XPath assertions are kept
/// with them, because assertions may use prefixes declared in the catalog.
#[derive(Debug, Clone, PartialEq)]
pub enum XsltAssertion {
    /// All must hold.
    AllOf(Vec<XsltAssertion>),
    /// At least one must hold.
    AnyOf(Vec<XsltAssertion>),
    /// Must not hold.
    Not(Box<XsltAssertion>),
    /// XPath expression, evaluated with the result document as context
    /// item, whose effective boolean value must be true.
    Assert(XPathCheck),
    /// The result equals the value of the expression.
    AssertEq(XPathCheck),
    /// The result is deep-equal to the value of the expression.
    AssertDeepEq(XPathCheck),
    /// The result has this many items.
    AssertCount(XPathCheck),
    /// The result is empty.
    AssertEmpty,
    /// The result matches the sequence type.
    AssertType(XPathCheck),
    /// The string value of the result equals the text.
    AssertStringValue {
        /// Expected text.
        expected: String,
        /// Compare after normalising whitespace.
        normalize_space: bool,
    },
    /// The result serialises to equivalent XML.
    AssertXml {
        /// Expected XML, inline.
        expected: Option<String>,
        /// Expected XML, in a file.
        file: Option<PathBuf>,
        /// Ignore namespace prefixes.
        ignore_prefixes: bool,
        /// Read both sides as XML 1.1 (`xml-version="1.1"`).
        xml11: bool,
    },
    /// The serialised result matches the regular expression.
    SerializationMatches {
        /// Regular expression.
        regex: String,
        /// Regex flags.
        flags: Option<String>,
    },
    /// The serialised result equals the expected text.
    AssertSerialization {
        /// Expected serialization, inline.
        expected: Option<String>,
        /// Expected serialization, in a file.
        file: Option<PathBuf>,
        /// Output method used.
        method: Option<String>,
        /// The encoding of the file, when the assertion names it.
        encoding: Option<String>,
    },
    /// Serialising the result raises this error code.
    AssertSerializationError(String),
    /// A secondary result document with this URI satisfies the assertion.
    AssertResultDocument {
        /// The `href` used by `xsl:result-document`, relative.
        uri: String,
        /// What its content must satisfy.
        assertion: Box<XsltAssertion>,
    },
    /// An `xsl:message` satisfies the assertion.
    AssertMessage(Box<XsltAssertion>),
    /// The processor reports a warning.
    AssertWarning,
    /// Streaming analysis gives this posture and sweep.
    AssertPostureAndSweep {
        /// Expected posture.
        posture: String,
        /// Expected sweep.
        sweep: String,
    },
    /// The transformation raises this error code (`*` means any).
    Error(String),
}

/// An XPath expression with the namespaces in scope where it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XPathCheck {
    /// The expression.
    pub xpath: String,
    /// In-scope namespaces of the catalog element, `(prefix, uri)`. The
    /// default element namespace is always none for assertions.
    pub namespaces: Vec<(String, String)>,
}

impl XsltCatalog {
    /// Reads `catalog.xml` in `root` and every test set it lists.
    ///
    /// # Errors
    /// The first file that cannot be read or does not match the catalog
    /// schema.
    pub fn load(root: &Path) -> Result<XsltCatalog, CatalogError> {
        let file = root.join("catalog.xml");
        let doc = read_doc(&file)?;
        let cx = Cx {
            file: &file,
            dir: root,
        };
        if doc.local_name() != "catalog" {
            return Err(cx.err(&doc, "root element is not <catalog>"));
        }
        let mut catalog = XsltCatalog {
            root: root.to_path_buf(),
            test_sets: Vec::new(),
        };
        for child in doc.elements() {
            match child.local_name() {
                "test-set" => {
                    let rel = cx.req(child, "file")?;
                    catalog.test_sets.push(load_test_set(&root.join(rel))?);
                }
                other => return Err(cx.err(child, &format!("unexpected <{other}> in catalog"))),
            }
        }
        Ok(catalog)
    }

    /// Total number of test cases.
    #[must_use]
    pub fn test_case_count(&self) -> usize {
        self.test_sets.iter().map(|s| s.test_cases.len()).sum()
    }

    /// Resolves a test case's environment: inline, then the test set's
    /// environments. `None` if the name is unknown.
    #[must_use]
    pub fn resolve_environment<'a>(
        &'a self,
        set: &'a XsltTestSet,
        env: &'a XsltEnvironmentRef,
    ) -> Option<&'a XsltEnvironment> {
        match env {
            XsltEnvironmentRef::Inline(e) => Some(e),
            XsltEnvironmentRef::Named(name) => set
                .environments
                .iter()
                .find(|e| e.name.as_deref() == Some(name.as_str())),
        }
    }
}

fn read_doc(file: &Path) -> Result<Element, CatalogError> {
    let text = std::fs::read_to_string(file).map_err(|e| CatalogError {
        file: file.to_path_buf(),
        line: 0,
        message: format!("cannot read: {e}"),
    })?;
    xml::parse(&text).map_err(|e| CatalogError {
        file: file.to_path_buf(),
        line: e.line,
        message: e.message,
    })
}

/// Namespaces in scope, innermost last.
type Namespaces = Vec<(String, String)>;

fn with_declarations(outer: &Namespaces, el: &Element) -> Namespaces {
    let mut ns = outer.clone();
    for (k, v) in &el.attrs {
        if let Some(prefix) = k.strip_prefix("xmlns:") {
            ns.retain(|(p, _)| p != prefix);
            ns.push((prefix.to_owned(), v.clone()));
        }
    }
    ns
}

fn load_test_set(file: &Path) -> Result<XsltTestSet, CatalogError> {
    let doc = read_doc(file)?;
    let dir = file.parent().unwrap_or(Path::new("."));
    let cx = Cx { file, dir };
    if doc.local_name() != "test-set" {
        return Err(cx.err(&doc, "root element is not <test-set>"));
    }
    let ns = with_declarations(&Vec::new(), &doc);
    let mut set = XsltTestSet {
        name: cx.req(&doc, "name")?.to_owned(),
        file: file.to_path_buf(),
        description: String::new(),
        environments: Vec::new(),
        dependencies: Vec::new(),
        test_cases: Vec::new(),
    };
    for child in doc.elements() {
        match child.local_name() {
            "description" | "keywords" => {}
            "environment" => set.environments.push(cx.environment(child, &ns)?),
            "dependencies" => set.dependencies.extend(cx.dependencies(child)?),
            "test-case" => set.test_cases.push(cx.test_case(child, &ns)?),
            other => return Err(cx.err(child, &format!("unexpected <{other}> in test-set"))),
        }
    }
    Ok(set)
}

/// Context for reading one file.
struct Cx<'a> {
    file: &'a Path,
    dir: &'a Path,
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

fn opt(el: &Element, attr: &str) -> Option<String> {
    el.attr(attr).map(str::to_owned)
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

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn bool_attr(&self, el: &Element, attr: &str) -> Result<Option<bool>, CatalogError> {
        match el.attr(attr) {
            None => Ok(None),
            Some(v) => parse_bool(v)
                .map(Some)
                .ok_or_else(|| self.err(el, &format!("@{attr} is not a boolean: {v}"))),
        }
    }

    /// The children of `<dependencies>`: each element name is the kind of
    /// dependency (`spec`, `feature`, `year_component_values`...).
    fn dependencies(&self, el: &Element) -> Result<Vec<Dependency>, CatalogError> {
        let mut out = Vec::new();
        for d in el.elements() {
            out.push(Dependency {
                kind: d.local_name().to_owned(),
                value: d.attr("value").unwrap_or_default().to_owned(),
                satisfied: self.bool_attr(d, "satisfied")?.unwrap_or(true),
            });
        }
        Ok(out)
    }

    fn source(&self, el: &Element) -> Result<XsltSource, CatalogError> {
        let mut content = None;
        for c in el.elements() {
            match c.local_name() {
                "content" => content = Some(c.text()),
                "description" => {}
                other => return Err(self.err(c, &format!("unexpected <{other}> in source"))),
            }
        }
        Ok(XsltSource {
            role: opt(el, "role"),
            file: el.attr("file").map(|f| self.path(f)),
            content_file: content.as_ref().map(|_| self.file.to_path_buf()),
            content,
            uri: opt(el, "uri"),
            select: opt(el, "select"),
            streaming: self.bool_attr(el, "streaming")?.unwrap_or(false),
            validation: opt(el, "validation"),
            xml_version: opt(el, "xml-version"),
            defines_stylesheet: self.bool_attr(el, "defines-stylesheet")?.unwrap_or(false),
            xinclude: self.bool_attr(el, "xinclude")?.unwrap_or(false),
        })
    }

    fn stylesheet(&self, el: &Element) -> Result<Stylesheet, CatalogError> {
        Ok(Stylesheet {
            file: self.path(self.req(el, "file")?),
            role: opt(el, "role"),
            xml_version: opt(el, "xml-version"),
        })
    }

    fn package(&self, el: &Element) -> Result<PackageRef, CatalogError> {
        Ok(PackageRef {
            file: self.path(self.req(el, "file")?),
            role: opt(el, "role"),
            uri: opt(el, "uri"),
            package_version: opt(el, "package-version"),
        })
    }

    fn param(&self, el: &Element, ns: &Namespaces) -> Result<XsltParam, CatalogError> {
        Ok(XsltParam {
            name: opt(el, "name"),
            select: self.req(el, "select")?.to_owned(),
            as_type: opt(el, "as"),
            is_static: self.bool_attr(el, "static")?.unwrap_or(false),
            tunnel: self.bool_attr(el, "tunnel")?.unwrap_or(false),
            namespaces: with_declarations(ns, el),
        })
    }

    fn output(&self, el: &Element) -> Result<Output, CatalogError> {
        Ok(Output {
            serialize: self.bool_attr(el, "serialize")?,
            well_formed: self.bool_attr(el, "well-formed")?,
            tree: self.bool_attr(el, "tree")?,
            result_var: opt(el, "result-var"),
            file: opt(el, "file"),
        })
    }

    fn environment(&self, el: &Element, ns: &Namespaces) -> Result<XsltEnvironment, CatalogError> {
        let ns = with_declarations(ns, el);
        let mut env = XsltEnvironment {
            name: opt(el, "name"),
            ..XsltEnvironment::default()
        };
        for c in el.elements() {
            match c.local_name() {
                "source" => env.sources.push(self.source(c)?),
                "stylesheet" => env.stylesheets.push(self.stylesheet(c)?),
                "package" => env.packages.push(self.package(c)?),
                "schema" => env.schemas.push(XsltSchema {
                    file: self.path(self.req(c, "file")?),
                    role: opt(c, "role"),
                    uri: opt(c, "uri"),
                    xsd_version: opt(c, "xsd-version"),
                }),
                "collation" => env.collations.push(self.req(c, "uri")?.to_owned()),
                "collection" => {
                    let mut sources = Vec::new();
                    for s in c.elements() {
                        match s.local_name() {
                            "source" => sources.push(self.source(s)?),
                            other => {
                                return Err(
                                    self.err(s, &format!("unexpected <{other}> in collection"))
                                );
                            }
                        }
                    }
                    env.collections.push(XsltCollection {
                        uri: self.req(c, "uri")?.to_owned(),
                        sources,
                    });
                }
                "resource" => env.resources.push(XsltResource {
                    file: self.path(self.req(c, "file")?),
                    uri: self.req(c, "uri")?.to_owned(),
                    media_type: opt(c, "media-type"),
                    encoding: opt(c, "encoding"),
                }),
                "param" => env.params.push(self.param(c, &ns)?),
                "output" => env.outputs.push(self.output(c)?),
                "description" => {}
                other => return Err(self.err(c, &format!("unexpected <{other}> in environment"))),
            }
        }
        Ok(env)
    }

    fn initial_params(
        &self,
        el: &Element,
        ns: &Namespaces,
    ) -> Result<Vec<XsltParam>, CatalogError> {
        let ns = with_declarations(ns, el);
        let mut params = Vec::new();
        for p in el.elements() {
            match p.local_name() {
                "param" => params.push(self.param(p, &ns)?),
                other => {
                    return Err(
                        self.err(p, &format!("unexpected <{other}> in <{}>", el.local_name()))
                    );
                }
            }
        }
        Ok(params)
    }

    fn transformation(
        &self,
        el: &Element,
        ns: &Namespaces,
    ) -> Result<Transformation, CatalogError> {
        let ns = with_declarations(ns, el);
        let mut t = Transformation::default();
        for c in el.elements() {
            if matches!(
                c.local_name(),
                "initial-template" | "initial-mode" | "initial-function"
            ) {
                t.namespaces = with_declarations(&ns, c);
            }
            match c.local_name() {
                "stylesheet" => t.stylesheets.push(self.stylesheet(c)?),
                "package" => t.packages.push(self.package(c)?),
                "param" => t.params.push(self.param(c, &ns)?),
                "output" => t.output = Some(self.output(c)?),
                "initial-template" => {
                    t.initial = Some(Initial::Template {
                        name: self.req(c, "name")?.to_owned(),
                        params: self.initial_params(c, &ns)?,
                    });
                }
                "initial-mode" => {
                    t.initial = Some(Initial::Mode {
                        name: opt(c, "name").unwrap_or_else(|| "#default".into()),
                        select: opt(c, "select"),
                        params: self.initial_params(c, &ns)?,
                    });
                }
                "initial-function" => {
                    t.initial = Some(Initial::Function {
                        name: self.req(c, "name")?.to_owned(),
                        params: self.initial_params(c, &ns)?,
                    });
                }
                "posture-and-sweep" => {
                    t.posture_and_sweep = Some(opt(c, "context-posture").unwrap_or_default());
                }
                other => return Err(self.err(c, &format!("unexpected <{other}> in test"))),
            }
        }
        Ok(t)
    }

    fn test_case(&self, el: &Element, ns: &Namespaces) -> Result<XsltTestCase, CatalogError> {
        let ns = with_declarations(ns, el);
        let mut case = XsltTestCase {
            name: self.req(el, "name")?.to_owned(),
            description: String::new(),
            environment: None,
            dependencies: Vec::new(),
            test: Transformation::default(),
            result: XsltAssertion::AllOf(Vec::new()),
        };
        let mut saw_result = false;
        for c in el.elements() {
            match c.local_name() {
                "description" => case.description = c.text(),
                "created" | "modified" | "keywords" | "link" => {}
                "environment" => {
                    case.environment = Some(match c.attr("ref") {
                        Some(r) => XsltEnvironmentRef::Named(r.to_owned()),
                        None => XsltEnvironmentRef::Inline(Box::new(self.environment(c, &ns)?)),
                    });
                }
                "dependencies" => case.dependencies.extend(self.dependencies(c)?),
                "test" => case.test = self.transformation(c, &ns)?,
                "result" => {
                    let ns = with_declarations(&ns, c);
                    let mut list = Vec::new();
                    for a in c.elements() {
                        list.push(self.assertion(a, &ns)?);
                    }
                    case.result = match list.len() {
                        1 => list.remove(0),
                        _ => XsltAssertion::AllOf(list),
                    };
                    saw_result = true;
                }
                other => return Err(self.err(c, &format!("unexpected <{other}> in test-case"))),
            }
        }
        if !saw_result {
            return Err(self.err(el, "test-case lacks <result>"));
        }
        Ok(case)
    }

    fn check(&self, el: &Element, ns: &Namespaces) -> XPathCheck {
        XPathCheck {
            xpath: el.text(),
            namespaces: with_declarations(ns, el),
        }
    }

    fn inner(&self, el: &Element, ns: &Namespaces) -> Result<Vec<XsltAssertion>, CatalogError> {
        let ns = with_declarations(ns, el);
        el.elements().map(|a| self.assertion(a, &ns)).collect()
    }

    fn single(&self, el: &Element, ns: &Namespaces) -> Result<Box<XsltAssertion>, CatalogError> {
        let mut list = self.inner(el, ns)?;
        Ok(Box::new(match list.len() {
            1 => list.remove(0),
            _ => XsltAssertion::AllOf(list),
        }))
    }

    fn assertion(&self, el: &Element, ns: &Namespaces) -> Result<XsltAssertion, CatalogError> {
        Ok(match el.local_name() {
            "all-of" => XsltAssertion::AllOf(self.inner(el, ns)?),
            "any-of" => XsltAssertion::AnyOf(self.inner(el, ns)?),
            "not" => XsltAssertion::Not(self.single(el, ns)?),
            "assert" => XsltAssertion::Assert(self.check(el, ns)),
            "assert-eq" => XsltAssertion::AssertEq(self.check(el, ns)),
            "assert-deep-eq" => XsltAssertion::AssertDeepEq(self.check(el, ns)),
            "assert-count" => XsltAssertion::AssertCount(self.check(el, ns)),
            "assert-empty" => XsltAssertion::AssertEmpty,
            "assert-type" => XsltAssertion::AssertType(self.check(el, ns)),
            "assert-string-value" => XsltAssertion::AssertStringValue {
                expected: el.text(),
                normalize_space: self.bool_attr(el, "normalize-space")?.unwrap_or(false),
            },
            "assert-xml" => {
                let file = el.attr("file").map(|f| self.path(f));
                XsltAssertion::AssertXml {
                    expected: file.is_none().then(|| el.text()),
                    file,
                    ignore_prefixes: self.bool_attr(el, "ignore-prefixes")?.unwrap_or(false),
                    xml11: el.attr("xml-version") == Some("1.1"),
                }
            }
            "serialization-matches" => XsltAssertion::SerializationMatches {
                regex: el.text(),
                flags: opt(el, "flags"),
            },
            "assert-serialization" => {
                let file = el.attr("file").map(|f| self.path(f));
                XsltAssertion::AssertSerialization {
                    expected: file.is_none().then(|| el.text()),
                    file,
                    method: opt(el, "method"),
                    encoding: opt(el, "encoding"),
                }
            }
            "assert-serialization-error" => {
                XsltAssertion::AssertSerializationError(self.req(el, "code")?.to_owned())
            }
            "assert-result-document" => XsltAssertion::AssertResultDocument {
                uri: self.req(el, "uri")?.to_owned(),
                assertion: self.single(el, ns)?,
            },
            "assert-message" => XsltAssertion::AssertMessage(self.single(el, ns)?),
            "assert-warning" => XsltAssertion::AssertWarning,
            "assert-posture-and-sweep" => XsltAssertion::AssertPostureAndSweep {
                posture: self.req(el, "result-posture")?.to_owned(),
                sweep: self.req(el, "result-sweep")?.to_owned(),
            },
            "error" => XsltAssertion::Error(self.req(el, "code")?.to_owned()),
            other => return Err(self.err(el, &format!("unknown assertion <{other}>"))),
        })
    }
}
