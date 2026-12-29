//! `import module` in queries the server runs: library modules stored in
//! a database (decisions `stored-modules` and `module-imports`).
//!
//! A query names its module with location hints:
//!
//! ```xquery
//! import module namespace t = "urn:edition:text" at "/edition/modules/text.xqm";
//! ```
//!
//! A module is a binary resource holding UTF-8 text, as `urdr import`
//! stores `.xqm` files. Each hint is a stored resource, `/database/path` or
//! `urdr:/database/path`, or a path relative to the importing module: a
//! stored module's own path, or for the query itself its `declare base-uri`
//! if that names a place in the server, else its context document's path.
//! Addresses on the web, files and `xmldb:` URIs are refused: the server
//! runs only code stored in a database.
//!
//! Loading a module needs `read` on it, as reading any document does, and
//! one more thing (decision `module-imports`). A module runs with the
//! privileges of whoever runs the query, so whoever may change it could act
//! as that person. A module is therefore loaded only if everyone who may
//! write to its collection already holds every privilege of the caller
//! ([`urdr_security::access::AccessControl::writers_lacking`]), the rule
//! decision 76 applies to taking over accounts. So an application that an
//! administrator stores where others may only read works for everyone; a
//! developer's modules work for users with fewer privileges than the
//! developer; an administrator imports only modules that only
//! administrators may change.
//!
//! Every module read is recorded with its stamp ([`ModulePrint`]), so a
//! compiled query that imports modules can be kept and used again while
//! each module's stamp is unchanged and the rule above still holds
//! ([`crate::plans`]).

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use urdr_xml_validate::xsd::Schema;
use urdr_xq_analyze::{LibrarySource, ModuleResolver, SchemaImportError};

use crate::available::STORED_SCHEME;
use crate::error::ErrorCode;
use crate::query_schemas::QuerySchemas;
use crate::resources::{Found, Resources};
use crate::schemas::{resolve, split};

/// A module a compiled query read, and its stamp then: `None` if it could
/// not be stamped, which no later stamp equals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModulePrint {
    /// `/database/path`.
    pub(crate) path: String,
    pub(crate) print: Option<u64>,
}

impl ModulePrint {
    /// Whether the module is unchanged, as `user` may see it now, and may
    /// still be run by `user` ([`trusted`]).
    pub(crate) fn holds(&self, resources: &Resources, user: &str) -> bool {
        self.print.is_some()
            && stamp(resources, user, &self.path) == self.print
            && trusted(resources, user, &self.path, Code::Module).is_ok()
    }
}

/// What kind of stored code [`trusted`] checks, for its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Code {
    /// An XQuery library module.
    Module,
    /// An XSLT stylesheet, stylesheet module or package.
    Stylesheet,
}

/// `Ok` if everyone who may change the stored code at `path` already
/// holds every privilege of `user`, so running it as `user` gives none of
/// them more (decision `module-imports`). Otherwise why not: naming those
/// users to someone who may manage users, who could list them anyway.
pub(crate) fn trusted(
    resources: &Resources,
    user: &str,
    path: &str,
    code: Code,
) -> Result<(), String> {
    let Some((database, doc_path)) = split(path) else {
        return Err(format!("{path} names no stored document"));
    };
    let collection = match doc_path.rsplit_once('/') {
        Some((collection, _)) => collection,
        None => return Err(format!("{path} names no stored document")),
    };
    let access = resources.access();
    let lacking = access.writers_lacking(user, database, collection);
    if lacking.is_empty() {
        return Ok(());
    }
    let who = if access.allowed(user, &urdr_security::access::Action::ManageUsers) {
        let s = if lacking.len() == 1 { "" } else { "s" };
        format!("user{s} {}", lacking.join(", "))
    } else {
        "someone".to_owned()
    };
    let runs = match code {
        Code::Module => "a module runs with the privileges of whoever imports it",
        Code::Stylesheet => "a stylesheet runs with the privileges of whoever runs it",
    };
    Err(format!(
        "{path} may be changed by {who} without every privilege {user} has, and {runs}; \
         it is loaded only if everyone who may write to {database}/{collection} holds all \
         of yours"
    ))
}

/// The stamp of the stored resource at `path` as `user` may see it: `None`
/// if it is not there or may not be read.
fn stamp(resources: &Resources, user: &str, path: &str) -> Option<u64> {
    let (database, doc_path) = split(path)?;
    let (incarnation, version) = resources.stamp(user, database, doc_path).ok()?;
    Some(crate::schema_cache::print_stamp(incarnation, version))
}

/// Library modules as one user may read them.
pub(crate) struct StoredModules<'a> {
    resources: &'a Resources,
    user: &'a str,
    /// The context document's path, which relative hints in the query
    /// resolve against when it declares no base URI in the server.
    context: Option<String>,
    /// Every module read, in order.
    read: RefCell<Vec<ModulePrint>>,
    /// Whether a hint was resolved against [`StoredModules::context`].
    used_context: Cell<bool>,
}

impl<'a> StoredModules<'a> {
    /// The modules `user` may read, with relative hints in the query
    /// resolving against `context`, a path such as
    /// `/archive/letters/1.xml`, unless it declares a base URI.
    pub(crate) fn new(resources: &'a Resources, user: &'a str, context: Option<String>) -> Self {
        Self {
            resources,
            user,
            context,
            read: RefCell::default(),
            used_context: Cell::new(false),
        }
    }

    /// The modules read so far, with their stamps.
    pub(crate) fn read(&self) -> Vec<ModulePrint> {
        self.read.borrow().clone()
    }

    /// The context document's path, if a hint was resolved against it.
    pub(crate) fn used_context(&self) -> Option<String> {
        if self.used_context.get() {
            self.context.clone()
        } else {
            None
        }
    }

    /// Where hint `location`, written in a module whose static base URI is
    /// `base`, points: a path such as `/edition/modules/text.xqm`.
    fn place(&self, location: &str, base: Option<&str>) -> Result<String, String> {
        let location = location.trim();
        let base = match base.filter(|b| in_server(b)) {
            Some(b) => Some(b.to_owned()),
            None => {
                let relative = !location.starts_with('/') && !has_scheme(location);
                if relative && self.context.is_some() {
                    self.used_context.set(true);
                }
                self.context.clone()
            }
        };
        let resolved = match &base {
            Some(base) => resolve(location, base),
            None if location.starts_with('/') || location.starts_with("urdr:/") => {
                resolve(location, "/")
            }
            None if !has_scheme(location) => {
                return Err(format!(
                    "the location {location:?} is relative, and the query has no context \
                     document or base URI in the server to resolve it against; write it as \
                     /database/collection/module.xqm"
                ));
            }
            None => Err(location.to_owned()),
        };
        match resolved {
            Ok(path) => Ok(path),
            Err(uri) if uri.starts_with("xmldb:") => Err(format!(
                "{uri} is an eXist-db location; write it as /database/collection/module.xqm"
            )),
            Err(uri) => Err(format!(
                "{uri} is not in the server; modules are loaded only from a database, \
                 as /database/collection/module.xqm"
            )),
        }
    }

    /// The module stored at `path`.
    fn load(&self, path: &str) -> Result<LibrarySource, String> {
        let Some((database, doc_path)) = split(path) else {
            return Err(format!(
                "{path} names no stored module; write /database/collection/module.xqm"
            ));
        };
        // The stamp is taken before the text is read: if the module
        // changes in between, the stamp kept is the older one, and the
        // next use only compiles again.
        let print = stamp(self.resources, self.user, path);
        let found = self
            .resources
            .resource(self.user, database, doc_path)
            .map_err(|e| match e.code {
                ErrorCode::RES0001 => format!("{path} is not stored"),
                _ => e.message,
            })?;
        let bytes = match found.0 {
            Found::Binary(bytes) => bytes,
            Found::Xml(_) => {
                return Err(format!(
                    "{path} is an XML document; store a module as text, a binary \
                     resource, as `urdr import` stores .xqm files"
                ));
            }
        };
        let bytes = bytes
            .strip_prefix(b"\xEF\xBB\xBF".as_slice())
            .unwrap_or(&bytes);
        let text = std::str::from_utf8(bytes)
            .map_err(|_| format!("{path} is not UTF-8 text"))?
            .to_owned();
        trusted(self.resources, self.user, path, Code::Module)?;
        self.read.borrow_mut().push(ModulePrint {
            path: path.to_owned(),
            print,
        });
        Ok(LibrarySource {
            text,
            location: Some(path.to_owned()),
            base_uri: Some(format!("{STORED_SCHEME}{path}")),
        })
    }

    /// The modules the hints `locations` name, written in a module whose
    /// static base URI is `base`.
    pub(crate) fn library(
        &self,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<LibrarySource>, String> {
        if locations.is_empty() {
            return Err(
                "name the module with a location: import module namespace ... at \
                 \"/database/collection/module.xqm\""
                    .to_owned(),
            );
        }
        let mut found = Vec::with_capacity(locations.len());
        for location in locations {
            let path = self.place(location, base)?;
            found.push(self.load(&path)?);
        }
        Ok(found)
    }
}

/// Whether static base URI `base` names a place in the server.
fn in_server(base: &str) -> bool {
    base.starts_with('/') || base.starts_with("urdr:/")
}

fn has_scheme(s: &str) -> bool {
    s.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// What a query imports: stored library modules and schemas.
pub(crate) struct QueryImports<'a> {
    pub(crate) schemas: QuerySchemas<'a>,
    pub(crate) modules: StoredModules<'a>,
}

impl ModuleResolver for QueryImports<'_> {
    fn resolve(&self, _namespace: &str, _locations: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn library(
        &self,
        _namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<LibrarySource>, String> {
        self.modules.library(locations, base)
    }

    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<Schema>>, SchemaImportError> {
        self.schemas.schema(namespace, locations)
    }
}

/// The modules `fn:load-xquery-module` loads while a query runs: the same
/// as `import module`, as the query's user may read them. A relative hint
/// resolves against the static base URI of the code that makes the call
/// (in a library module, the module's own place), else against `context`.
#[derive(Debug)]
pub(crate) struct QueryModules {
    pub(crate) resources: Arc<Resources>,
    pub(crate) user: String,
    /// The path of the query's context document, or the base URI of the
    /// stylesheet that was asked for.
    pub(crate) context: Option<String>,
}

impl urdr_xq_exec::ModuleSource for QueryModules {
    fn resolve(&self, _namespace: &str, _locations: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn library(
        &self,
        _namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<LibrarySource>, String> {
        StoredModules::new(&self.resources, &self.user, self.context.clone())
            .library(locations, base)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::plans::PlanKey;
    use crate::{AccessControl, CancelToken, Engine, QueryRequest, ScramCredential, StoreMode};
    use urdr_xq_syntax::Language;

    #[test]
    fn a_plan_that_imports_modules_is_kept_with_their_stamps() {
        let dir = tempfile::tempdir().unwrap();
        let admin = ScramCredential::new("admin password", 4096).unwrap();
        let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
        let a = e.session("admin");
        a.create_database("d").unwrap();
        a.create_collection("d", "m").unwrap();
        let store = |path: &str, text: &str| {
            a.store_binary("d", path, StoreMode::Upsert, text.as_bytes().to_vec())
                .unwrap();
        };
        store(
            "m/a.xqm",
            r#"module namespace a = "urn:a"; import module namespace b = "urn:b" at "b.xqm";
               declare function a:f() { b:g() };"#,
        );
        store(
            "m/b.xqm",
            r#"module namespace b = "urn:b"; declare function b:g() { 1 };"#,
        );
        let query = r#"import module namespace a = "urn:a" at "/d/m/a.xqm"; a:f()"#;
        let request = QueryRequest {
            query: query.into(),
            ..QueryRequest::default()
        };
        a.execute(&request, &CancelToken::new())
            .unwrap()
            .for_each(drop);
        let key = PlanKey::new(query, Language::XQuery, Vec::new()).unwrap();
        let kept = e.resources.plans.get(&key).unwrap();
        let paths: Vec<&str> = kept.modules.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, ["/d/m/a.xqm", "/d/m/b.xqm"]);
        assert!(kept.modules.iter().all(|m| m.holds(&e.resources, "admin")));
        assert_eq!(kept.context, None);

        // Storing another document changes no stamp; storing the module
        // again, even unchanged, does.
        store("m/c.xqm", "module namespace c = \"urn:c\";");
        assert!(kept.modules.iter().all(|m| m.holds(&e.resources, "admin")));
        store(
            "m/b.xqm",
            r#"module namespace b = "urn:b"; declare function b:g() { 1 };"#,
        );
        assert!(kept.modules[0].holds(&e.resources, "admin"));
        assert!(!kept.modules[1].holds(&e.resources, "admin"));
        // A user who may not read the module never matches a stamp.
        a.create_user("nobody", "nobody password").unwrap();
        assert!(!kept.modules[0].holds(&e.resources, "nobody"));
    }

    #[test]
    fn schemes_are_told_from_paths() {
        assert!(has_scheme("https://example.org/m.xqm"));
        assert!(has_scheme("xmldb:exist:///db/m.xqm"));
        assert!(!has_scheme("/edition/m.xqm"));
        assert!(!has_scheme("modules/m.xqm"));
        assert!(in_server("/edition/queries/"));
        assert!(in_server("urdr:/edition/queries/q.xq"));
        assert!(!in_server("http://example.org/"));
    }
}
