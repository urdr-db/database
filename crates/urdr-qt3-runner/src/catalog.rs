//! The QT3 catalog model and its reader.
//!
//! [`Catalog::load`] reads `catalog.xml` and every test-set file it lists.
//! Paths in the model are resolved against the file that mentions them.
//! The reader is strict: an element it does not know is an error, so a
//! change in the suite is noticed instead of silently ignored.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::xml::{self, Element};

/// The whole suite: global environments and every test set.
#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    /// Directory holding `catalog.xml`.
    pub root: PathBuf,
    /// `test-suite` attribute, `FOTS` for QT3.
    pub test_suite: String,
    /// `version` attribute, for example `3.1`.
    pub version: String,
    /// Environments any test set may reference by name.
    pub environments: Vec<Environment>,
    /// Test sets in catalog order.
    pub test_sets: Vec<TestSet>,
}

/// One test-set file.
#[derive(Debug, Clone, PartialEq)]
pub struct TestSet {
    /// Name, for example `fn-abs`.
    pub name: String,
    /// Absolute path of the test-set file.
    pub file: PathBuf,
    /// Description text.
    pub description: String,
    /// Links to the specifications the set covers.
    pub links: Vec<Link>,
    /// Environments local to this set.
    pub environments: Vec<Environment>,
    /// Dependencies that apply to every test case in the set.
    pub dependencies: Vec<Dependency>,
    /// Test cases in file order.
    pub test_cases: Vec<TestCase>,
}

/// A link from a test set to a specification section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Link type, usually `spec`.
    pub kind: String,
    /// Document identifier, for example `http://www.w3.org/TR/xpath-functions-31/`.
    pub document: String,
    /// Fragment identifier within the document.
    pub idref: Option<String>,
    /// Section number, when given.
    pub section_number: Option<String>,
}

/// One test case.
#[derive(Debug, Clone, PartialEq)]
pub struct TestCase {
    /// Unique name, for example `fn-abs-1`.
    pub name: String,
    /// Description text.
    pub description: String,
    /// `covers` attribute.
    pub covers: Option<String>,
    /// `covers-30` attribute.
    pub covers_30: Option<String>,
    /// Environment the query runs in, if any.
    pub environment: Option<EnvironmentRef>,
    /// Library modules the query may import.
    pub modules: Vec<Module>,
    /// Dependencies of this test case (the set's dependencies also apply).
    pub dependencies: Vec<Dependency>,
    /// The query.
    pub test: Query,
    /// The expected result.
    pub result: Assertion,
}

/// A test case's environment: a reference by name or an inline definition.
#[derive(Debug, Clone, PartialEq)]
pub enum EnvironmentRef {
    /// Refers to an environment of the test set or catalog.
    Named(String),
    /// Defined in the test case.
    Inline(Box<Environment>),
}

/// The query text of a test case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Query {
    /// Query written inside the test case.
    Inline(String),
    /// Query stored in a separate file.
    File(PathBuf),
}

impl Query {
    /// Returns the query text, reading the file if needed.
    ///
    /// # Errors
    /// If the query file cannot be read.
    pub fn text(&self) -> Result<String, CatalogError> {
        match self {
            Query::Inline(s) => Ok(s.clone()),
            Query::File(p) => std::fs::read_to_string(p).map_err(|e| CatalogError {
                file: p.clone(),
                line: 0,
                message: format!("cannot read query file: {e}"),
            }),
        }
    }
}

/// A static and dynamic context for running a query.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Environment {
    /// Name, for shared environments.
    pub name: Option<String>,
    /// Schemas to import.
    pub schemas: Vec<Schema>,
    /// Source documents (context item or variables).
    pub sources: Vec<Source>,
    /// Unparsed resources (text, JSON) by URI.
    pub resources: Vec<Resource>,
    /// External variables.
    pub params: Vec<Param>,
    /// Statically known namespaces.
    pub namespaces: Vec<Namespace>,
    /// Available collections.
    pub collections: Vec<Collection>,
    /// Available collations.
    pub collations: Vec<Collation>,
    /// Decimal formats.
    pub decimal_formats: Vec<DecimalFormat>,
    /// Static base URI (`#UNDEFINED` means absent).
    pub static_base_uri: Option<String>,
    /// Expression that computes the context item.
    pub context_item: Option<String>,
}

/// A schema used by an environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schema {
    /// Target namespace.
    pub uri: Option<String>,
    /// Schema document.
    pub file: Option<PathBuf>,
    /// Role, when given.
    pub role: Option<String>,
    /// Required XSD version.
    pub xsd_version: Option<String>,
}

/// A source document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// `.` for the context item or `$name` for a variable; absent for
    /// documents only reachable through `fn:doc`.
    pub role: Option<String>,
    /// Document file.
    pub file: Option<PathBuf>,
    /// URI the document is known by.
    pub uri: Option<String>,
    /// `strict`, `lax` or `skip` schema validation.
    pub validation: Option<String>,
}

/// An unparsed resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// Resource file.
    pub file: PathBuf,
    /// URI the resource is known by.
    pub uri: String,
    /// Media type.
    pub media_type: Option<String>,
    /// Character encoding.
    pub encoding: Option<String>,
}

/// An external variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    /// Variable name (may be prefixed).
    pub name: String,
    /// Expression giving its value.
    pub select: Option<String>,
    /// Declared type.
    pub as_type: Option<String>,
    /// Whether the query itself declares the variable.
    pub declared: bool,
    /// Namespaces declared on the `param` element itself (`xmlns:p`),
    /// which its name may use.
    pub namespaces: Vec<Namespace>,
}

/// A namespace binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Namespace {
    /// Prefix.
    pub prefix: String,
    /// Namespace URI.
    pub uri: String,
}

/// A collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// Collection URI; absent (or empty in the catalog) for the default
    /// collection.
    pub uri: Option<String>,
    /// Documents in the collection.
    pub sources: Vec<Source>,
    /// Queries whose results are in the collection.
    pub queries: Vec<String>,
}

/// A collation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collation {
    /// Collation URI.
    pub uri: String,
    /// Whether it is the default collation.
    pub default: bool,
}

/// A decimal format: its name and its properties as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecimalFormat {
    /// Name, absent for the default format.
    pub name: Option<String>,
    /// Properties such as `decimal-separator`.
    pub properties: BTreeMap<String, String>,
}

/// A library module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// Module namespace URI.
    pub uri: String,
    /// Module file.
    pub file: PathBuf,
    /// Location hint the query uses, when given.
    pub location: Option<String>,
}

/// A dependency on a spec version, feature or other property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// Kind, for example `spec` or `feature`.
    pub kind: String,
    /// Value, for example `XP31+ XQ31+` or `higherOrderFunctions`.
    pub value: String,
    /// `false` when the test applies only if the dependency is *not* met.
    pub satisfied: bool,
}

/// An expected result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Assertion {
    /// Every assertion holds.
    AllOf(Vec<Assertion>),
    /// At least one assertion holds.
    AnyOf(Vec<Assertion>),
    /// The assertion does not hold.
    Not(Box<Assertion>),
    /// The XPath expression is true with `$result` bound.
    Assert(String),
    /// The result equals the value of the expression.
    AssertEq(String),
    /// The result is deep-equal to the value of the expression.
    AssertDeepEq(String),
    /// The result has this many items.
    AssertCount(u64),
    /// The result is the empty sequence.
    AssertEmpty,
    /// The result is `true()`.
    AssertTrue,
    /// The result is `false()`.
    AssertFalse,
    /// The result is a permutation of the value of the expression.
    AssertPermutation(String),
    /// The string value of the result equals the text.
    AssertStringValue {
        /// Expected text.
        expected: String,
        /// Compare after normalising whitespace.
        normalize_space: bool,
    },
    /// The result matches the sequence type.
    AssertType(String),
    /// The result serialises to equivalent XML.
    AssertXml {
        /// Expected XML.
        expected: Expected,
        /// Ignore namespace prefixes when comparing.
        ignore_prefixes: bool,
    },
    /// The serialised result matches the regular expression.
    SerializationMatches {
        /// Regular expression.
        expected: Expected,
        /// Regex flags.
        flags: Option<String>,
    },
    /// Serialising the result raises this error code.
    AssertSerializationError(String),
    /// Evaluation raises this error code (`*` means any).
    Error(String),
}

/// Expected content written inline or in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    /// Inline text.
    Inline(String),
    /// A file holding the content.
    File(PathBuf),
}

/// A failure to read the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    /// File being read.
    pub file: PathBuf,
    /// 1-based line, or 0 when unknown.
    pub line: usize,
    /// What went wrong.
    pub message: String,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file.display(), self.line, self.message)
    }
}

impl std::error::Error for CatalogError {}

impl Catalog {
    /// Reads `catalog.xml` in `root` and every test set it lists.
    ///
    /// # Errors
    /// The first file that cannot be read or does not match the catalog
    /// schema.
    pub fn load(root: &Path) -> Result<Catalog, CatalogError> {
        let file = root.join("catalog.xml");
        let doc = read_doc(&file)?;
        let cx = Cx {
            file: &file,
            dir: root,
        };
        if doc.local_name() != "catalog" {
            return Err(cx.err(&doc, "root element is not <catalog>"));
        }
        let mut catalog = Catalog {
            root: root.to_path_buf(),
            test_suite: doc.attr("test-suite").unwrap_or_default().to_owned(),
            version: doc.attr("version").unwrap_or_default().to_owned(),
            environments: Vec::new(),
            test_sets: Vec::new(),
        };
        for child in doc.elements() {
            match child.local_name() {
                "environment" => catalog.environments.push(cx.environment(child)?),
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

    /// A catalog-level environment by name.
    #[must_use]
    pub fn environment(&self, name: &str) -> Option<&Environment> {
        self.environments
            .iter()
            .find(|e| e.name.as_deref() == Some(name))
    }

    /// Resolves a test case's environment: inline, then the test set's
    /// environments, then the catalog's. `None` if the name is unknown.
    #[must_use]
    pub fn resolve_environment<'a>(
        &'a self,
        set: &'a TestSet,
        env: &'a EnvironmentRef,
    ) -> Option<&'a Environment> {
        match env {
            EnvironmentRef::Inline(e) => Some(e),
            EnvironmentRef::Named(name) => set
                .environments
                .iter()
                .find(|e| e.name.as_deref() == Some(name.as_str()))
                .or_else(|| self.environment(name)),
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

fn load_test_set(file: &Path) -> Result<TestSet, CatalogError> {
    let doc = read_doc(file)?;
    let dir = file.parent().unwrap_or(Path::new("."));
    let cx = Cx { file, dir };
    if doc.local_name() != "test-set" {
        return Err(cx.err(&doc, "root element is not <test-set>"));
    }
    let mut set = TestSet {
        name: cx.req(&doc, "name")?.to_owned(),
        file: file.to_path_buf(),
        description: String::new(),
        links: Vec::new(),
        environments: Vec::new(),
        dependencies: Vec::new(),
        test_cases: Vec::new(),
    };
    for child in doc.elements() {
        match child.local_name() {
            "description" => set.description = child.text(),
            "link" => set.links.push(Link {
                kind: cx.req(child, "type")?.to_owned(),
                document: cx.req(child, "document")?.to_owned(),
                idref: child.attr("idref").map(str::to_owned),
                section_number: child.attr("section-number").map(str::to_owned),
            }),
            "environment" => set.environments.push(cx.environment(child)?),
            "dependency" => set.dependencies.push(cx.dependency(child)?),
            "test-case" => set.test_cases.push(cx.test_case(child)?),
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
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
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

    fn opt_path(&self, el: &Element, attr: &str) -> Option<PathBuf> {
        el.attr(attr).map(|f| self.path(f))
    }

    fn bool_attr(&self, el: &Element, attr: &str, default: bool) -> Result<bool, CatalogError> {
        match el.attr(attr) {
            None => Ok(default),
            Some(v) => {
                parse_bool(v).ok_or_else(|| self.err(el, &format!("@{attr} is not a boolean: {v}")))
            }
        }
    }

    fn dependency(&self, el: &Element) -> Result<Dependency, CatalogError> {
        Ok(Dependency {
            kind: self.req(el, "type")?.to_owned(),
            value: self.req(el, "value")?.to_owned(),
            satisfied: self.bool_attr(el, "satisfied", true)?,
        })
    }

    fn source(&self, el: &Element) -> Source {
        Source {
            role: el.attr("role").map(str::to_owned),
            file: self.opt_path(el, "file"),
            uri: el.attr("uri").map(str::to_owned),
            validation: el.attr("validation").map(str::to_owned),
        }
    }

    fn environment(&self, el: &Element) -> Result<Environment, CatalogError> {
        let mut env = Environment {
            name: el.attr("name").map(str::to_owned),
            ..Environment::default()
        };
        for c in el.elements() {
            match c.local_name() {
                "schema" => env.schemas.push(Schema {
                    uri: c.attr("uri").map(str::to_owned),
                    file: self.opt_path(c, "file"),
                    role: c.attr("role").map(str::to_owned),
                    xsd_version: c.attr("xsd-version").map(str::to_owned),
                }),
                "source" => env.sources.push(self.source(c)),
                "resource" => env.resources.push(Resource {
                    file: self.path(self.req(c, "file")?),
                    uri: self.req(c, "uri")?.to_owned(),
                    media_type: c.attr("media-type").map(str::to_owned),
                    encoding: c.attr("encoding").map(str::to_owned),
                }),
                "param" => env.params.push(Param {
                    name: self.req(c, "name")?.to_owned(),
                    select: c.attr("select").map(str::to_owned),
                    as_type: c.attr("as").map(str::to_owned),
                    declared: self.bool_attr(c, "declared", false)?,
                    namespaces: c
                        .attrs
                        .iter()
                        .filter_map(|(k, v)| {
                            k.strip_prefix("xmlns:").map(|p| Namespace {
                                prefix: p.to_owned(),
                                uri: v.clone(),
                            })
                        })
                        .collect(),
                }),
                "namespace" => env.namespaces.push(Namespace {
                    prefix: self.req(c, "prefix")?.to_owned(),
                    uri: self.req(c, "uri")?.to_owned(),
                }),
                "collection" => {
                    let mut col = Collection {
                        // `uri=""` also names the default collection.
                        uri: c.attr("uri").filter(|u| !u.is_empty()).map(str::to_owned),
                        sources: Vec::new(),
                        queries: Vec::new(),
                    };
                    for s in c.elements() {
                        match s.local_name() {
                            "source" => col.sources.push(self.source(s)),
                            "query" => col.queries.push(s.text()),
                            other => {
                                return Err(
                                    self.err(s, &format!("unexpected <{other}> in collection"))
                                );
                            }
                        }
                    }
                    env.collections.push(col);
                }
                "collation" => env.collations.push(Collation {
                    uri: self.req(c, "uri")?.to_owned(),
                    default: self.bool_attr(c, "default", false)?,
                }),
                "decimal-format" => env.decimal_formats.push(DecimalFormat {
                    name: c.attr("name").map(str::to_owned),
                    properties: c
                        .attrs
                        .iter()
                        .filter(|(k, _)| k != "name")
                        .cloned()
                        .collect(),
                }),
                "static-base-uri" => env.static_base_uri = c.attr("uri").map(str::to_owned),
                "context-item" => env.context_item = c.attr("select").map(str::to_owned),
                other => return Err(self.err(c, &format!("unexpected <{other}> in environment"))),
            }
        }
        Ok(env)
    }

    fn test_case(&self, el: &Element) -> Result<TestCase, CatalogError> {
        let name = self.req(el, "name")?.to_owned();
        let mut description = String::new();
        let mut environment = None;
        let mut modules = Vec::new();
        let mut dependencies = Vec::new();
        let mut test = None;
        let mut result = None;
        for c in el.elements() {
            match c.local_name() {
                "description" => description = c.text(),
                "created" | "modified" => {}
                "environment" => {
                    environment = Some(match c.attr("ref") {
                        Some(r) => EnvironmentRef::Named(r.to_owned()),
                        None => EnvironmentRef::Inline(Box::new(self.environment(c)?)),
                    });
                }
                "module" => modules.push(Module {
                    uri: self.req(c, "uri")?.to_owned(),
                    file: self.path(self.req(c, "file")?),
                    location: c.attr("location").map(str::to_owned),
                }),
                "dependency" => dependencies.push(self.dependency(c)?),
                "test" => {
                    test = Some(match c.attr("file") {
                        Some(f) => Query::File(self.path(f)),
                        None => Query::Inline(c.text()),
                    });
                }
                "result" => {
                    let mut kids = c.elements();
                    let (Some(a), None) = (kids.next(), kids.next()) else {
                        return Err(self.err(c, "<result> must hold exactly one assertion"));
                    };
                    result = Some(self.assertion(a)?);
                }
                other => {
                    return Err(self.err(c, &format!("unexpected <{other}> in test-case {name}")));
                }
            }
        }
        let test = test.ok_or_else(|| self.err(el, &format!("test-case {name} has no <test>")))?;
        let result =
            result.ok_or_else(|| self.err(el, &format!("test-case {name} has no <result>")))?;
        Ok(TestCase {
            covers: el.attr("covers").map(str::to_owned),
            covers_30: el.attr("covers-30").map(str::to_owned),
            name,
            description,
            environment,
            modules,
            dependencies,
            test,
            result,
        })
    }

    /// Expected content: a file, or the element's text. `assert-xml` text
    /// is XML written as a string (in CDATA or escaped), never markup.
    fn expected(&self, el: &Element) -> Expected {
        match el.attr("file") {
            Some(f) => Expected::File(self.path(f)),
            None => Expected::Inline(el.text()),
        }
    }

    fn assertion(&self, el: &Element) -> Result<Assertion, CatalogError> {
        let children = |cx: &Self| -> Result<Vec<Assertion>, CatalogError> {
            el.elements().map(|c| cx.assertion(c)).collect()
        };
        Ok(match el.local_name() {
            "all-of" => Assertion::AllOf(children(self)?),
            "any-of" => Assertion::AnyOf(children(self)?),
            "not" => {
                let mut kids = children(self)?;
                if kids.len() != 1 {
                    return Err(self.err(el, "<not> must hold exactly one assertion"));
                }
                Assertion::Not(Box::new(kids.remove(0)))
            }
            "assert" => Assertion::Assert(el.text()),
            "assert-eq" => Assertion::AssertEq(el.text()),
            "assert-deep-eq" => Assertion::AssertDeepEq(el.text()),
            "assert-count" => {
                let t = el.text();
                Assertion::AssertCount(
                    t.trim()
                        .parse()
                        .map_err(|_| self.err(el, &format!("bad assert-count: {t}")))?,
                )
            }
            "assert-empty" => Assertion::AssertEmpty,
            "assert-true" => Assertion::AssertTrue,
            "assert-false" => Assertion::AssertFalse,
            "assert-permutation" => Assertion::AssertPermutation(el.text()),
            "assert-string-value" => Assertion::AssertStringValue {
                expected: el.text(),
                normalize_space: self.bool_attr(el, "normalize-space", false)?,
            },
            "assert-type" => Assertion::AssertType(el.text()),
            "assert-xml" => Assertion::AssertXml {
                expected: self.expected(el),
                ignore_prefixes: self.bool_attr(el, "ignore-prefixes", false)?,
            },
            "serialization-matches" => Assertion::SerializationMatches {
                expected: self.expected(el),
                flags: el.attr("flags").map(str::to_owned),
            },
            "assert-serialization-error" => {
                Assertion::AssertSerializationError(self.req(el, "code")?.to_owned())
            }
            "error" => Assertion::Error(self.req(el, "code")?.to_owned()),
            other => return Err(self.err(el, &format!("unknown assertion <{other}>"))),
        })
    }
}
