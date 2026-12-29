//! Where schemas come from (package SA-08, decision `schema-sources`):
//! documents stored in a database, or copies of documents on the web that
//! the server downloads from the sites an administrator lists and keeps.
//!
//! [`Sources`] is the one way validators find schema documents, the main
//! one and every include, import or external reference, whatever the
//! schema language. All checks sit behind it: `read` permission for a
//! stored document, and the list of schema sites, the address checks and
//! the limits for one on the web ([`crate::fetch`]). Nothing is ever read
//! from the server's own file system, and no other scheme than `https:`
//! is fetched, except plain `http:` when the user agreed to it.

use std::cell::RefCell;
use std::path::Path;

use urdr_security::schema_sites::{SchemaSites, is_plain_http};
use urdr_xdm::NodeHandle;
use urdr_xml_parse::EntityResolver;
use urdr_xml_parse::uri::{has_scheme, resolve_reference};
use urdr_xml_parse::{ParseOptions, TreeBuilder, parse_tree};
use urdr_xml_validate::rng;
use urdr_xml_validate::xsd::SchemaResolver;

use crate::error::{EngineError, ErrorCode};
use crate::fetch::Fetcher;
use crate::resources::{Found, Resources};
use crate::schema_store::{SchemaSiteList, SchemaStore, needs_agreement};

/// Schemas on the web: the sites, the downloader and the kept copies.
#[derive(Debug)]
pub(crate) struct Web {
    pub(crate) fetcher: Fetcher,
    pub(crate) store: SchemaStore,
    /// Held while the list of added sites changes, so two changes at
    /// once do not lose one.
    pub(crate) editing: std::sync::Mutex<()>,
    /// Compiled XML Schemas, kept by content (decision
    /// `query-schema-import`).
    pub(crate) compiled: crate::schema_cache::SchemaCache<urdr_xml_validate::xsd::Schema>,
    /// Compiled RELAX NG grammars, for validation, likewise.
    pub(crate) grammars: crate::schema_cache::SchemaCache<crate::validation::Grammar>,
}

impl Web {
    /// The sites `sites` allows, with those administrators added before,
    /// as the store kept them.
    pub(crate) fn new(
        root: &Path,
        sites: SchemaSites,
        tls: Option<std::sync::Arc<dyn crate::fetch::SchemaTls>>,
    ) -> Self {
        let store = SchemaStore::new(root);
        let added = store.added_sites();
        // Patterns that no longer read add nothing.
        let added: Vec<String> = added
            .into_iter()
            .filter(|h| SchemaSites::pattern(h).is_ok())
            .collect();
        let sites = sites.with_added(&added).unwrap_or(sites);
        Self {
            fetcher: Fetcher::new(sites, tls),
            store,
            editing: std::sync::Mutex::default(),
            compiled: crate::schema_cache::SchemaCache::default(),
            grammars: crate::schema_cache::SchemaCache::default(),
        }
    }

    /// The sites, fixed and added.
    pub(crate) fn sites(&self) -> SchemaSiteList {
        let sites = self.fetcher.sites();
        SchemaSiteList {
            fixed: sites.fixed().to_vec(),
            added: sites.added().to_vec(),
        }
    }

    /// Adds `pattern` to the sites administrators added, saving the list
    /// before it takes effect. Adding one already listed changes nothing.
    pub(crate) fn add_site(&self, pattern: &str) -> Result<SchemaSiteList, EngineError> {
        let pattern = SchemaSites::pattern(pattern)
            .map_err(|e| EngineError::new(ErrorCode::RES0003, e.to_string()))?;
        let _one_at_a_time = self.editing.lock().unwrap_or_else(|e| e.into_inner());
        let sites = self.fetcher.sites();
        if sites.fixed().contains(&pattern) || sites.added().contains(&pattern) {
            return Ok(self.sites());
        }
        let mut added = sites.added().to_vec();
        added.push(pattern);
        self.set_added(&sites, &added)
    }

    /// Removes `pattern` from the sites administrators added. Copies
    /// already kept from it are no longer used, since every use checks
    /// the list first.
    pub(crate) fn remove_site(&self, pattern: &str) -> Result<SchemaSiteList, EngineError> {
        let pattern = pattern.trim().to_ascii_lowercase();
        let _one_at_a_time = self.editing.lock().unwrap_or_else(|e| e.into_inner());
        let sites = self.fetcher.sites();
        if sites.fixed().contains(&pattern) {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                format!(
                    "{pattern} is set in the server's configuration ([schemas] hosts or \
                     --allow-schema-host) and can only be removed there"
                ),
            ));
        }
        if !sites.added().contains(&pattern) {
            return Err(EngineError::new(
                ErrorCode::RES0001,
                format!("{pattern} is not on the list of schema sites"),
            ));
        }
        let added: Vec<String> = sites
            .added()
            .iter()
            .filter(|h| **h != pattern)
            .cloned()
            .collect();
        self.set_added(&sites, &added)
    }

    fn set_added(
        &self,
        sites: &SchemaSites,
        added: &[String],
    ) -> Result<SchemaSiteList, EngineError> {
        let next = sites
            .with_added(added)
            .map_err(|e| EngineError::new(ErrorCode::RES0003, e.to_string()))?;
        self.store.save_added_sites(added)?;
        self.fetcher.set_sites(next);
        Ok(self.sites())
    }
}

/// Where `location`, written in a document whose base is `base`, points:
/// `Ok` with a path in this server such as `/archive/letters.xsd`, or
/// `Err` with the absolute URI of a resource elsewhere. `base` is a path
/// in the server, or the address of a schema fetched from the web.
pub(crate) fn resolve(location: &str, base: &str) -> Result<String, String> {
    // Stored schemas read as RELAX NG wants them have `urdr:` bases.
    if let Some(path) = location.strip_prefix(STORED).filter(|p| p.starts_with('/')) {
        return Ok(path.to_owned());
    }
    let base = base
        .strip_prefix(STORED)
        .filter(|p| p.starts_with('/'))
        .unwrap_or(base);
    if has_scheme(location) {
        return Err(location.to_owned());
    }
    if has_scheme(base) {
        return Err(resolve_reference(location, base).unwrap_or_else(|| location.to_owned()));
    }
    // Paths in the server resolve like URIs; the scheme is only there for
    // the resolution and is removed again.
    match resolve_reference(location, &format!("urdr:{base}")) {
        Some(r) => Ok(r.trim_start_matches("urdr:").to_owned()),
        None => Err(location.to_owned()),
    }
}

/// `/database/collection/name` as the database and the document's path in
/// it.
pub(crate) fn split(path: &str) -> Option<(&str, &str)> {
    let path = path.strip_prefix('/')?;
    let (database, rest) = path.split_once('/')?;
    (!database.is_empty() && !rest.is_empty()).then_some((database, rest))
}

/// A schema tree [`Sources`] built, with what reading it again records.
struct Memo {
    tree: NodeHandle,
    /// As it is listed in [`Sources::used`].
    used: String,
    print: Print,
}

/// Where a schema document came from, for its fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PrintSource {
    /// A stored document, by its path in the server.
    Stored(String),
    /// A document on the web, by the address it was asked for.
    Web(String),
}

/// A schema document's fingerprint: a hash of its content, or `None` when
/// it was looked for and not there (or not readable), since its arrival
/// would change the schema too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Print {
    pub(crate) source: PrintSource,
    pub(crate) print: Option<u64>,
}

/// Schema documents as `user` may read them: stored ones with `read` on
/// their collection, web ones through the server's copies.
pub(crate) struct Sources<'a> {
    pub(crate) resources: &'a Resources,
    pub(crate) web: &'a Web,
    pub(crate) user: &'a str,
    /// Every schema document read, as a path or an address.
    pub(crate) used: RefCell<Vec<String>>,
    /// The first error a resolver call met that is not "not found", such
    /// as a refused site, so the caller can report it with its own code.
    pub(crate) failure: RefCell<Option<EngineError>>,
    /// Whether the user agreed to download schemas over plain `http:`.
    pub(crate) plain_http: bool,
    /// Plain `http:` schemas that were needed but not downloaded, since
    /// the user has not agreed and nobody downloaded them before.
    pub(crate) needs_http: RefCell<Vec<String>>,
    /// When kept, the fingerprint of every schema document read or looked
    /// for, so a compiled schema can be cached by its content
    /// ([`crate::schema_cache`]).
    pub(crate) prints: Option<RefCell<Vec<Print>>>,
    /// Every schema tree built, by its base URI, so a document read twice
    /// is the same tree. Schema readers find include and import cycles
    /// by the tree, so without this a cycle (`tei_all.xsd` and
    /// `tei_all_teix.xsd` import each other) never ends.
    /// Each with what it is listed as in `used`.
    trees: RefCell<std::collections::HashMap<String, Memo>>,
}

impl<'a> Sources<'a> {
    pub(crate) fn new(resources: &'a Resources, web: &'a Web, user: &'a str) -> Self {
        Self {
            resources,
            web,
            user,
            used: RefCell::default(),
            failure: RefCell::default(),
            plain_http: false,
            needs_http: RefCell::default(),
            prints: None,
            trees: RefCell::default(),
        }
    }

    /// The same, keeping the fingerprint of every schema document read.
    pub(crate) fn fingerprinting(mut self) -> Self {
        self.prints = Some(RefCell::default());
        self
    }

    fn print(&self, source: PrintSource, print: Option<u64>) {
        if let Some(prints) = &self.prints {
            prints.borrow_mut().push(Print { source, print });
        }
    }

    /// The tree built before for `key`, if any, recorded as read again.
    fn remembered(&self, key: &str) -> Option<NodeHandle> {
        let trees = self.trees.borrow();
        let memo = trees.get(key)?;
        self.used.borrow_mut().push(memo.used.clone());
        if self.prints.is_some() {
            self.print(memo.print.source.clone(), memo.print.print);
        }
        Some(memo.tree.clone())
    }

    /// The fingerprint of the stored document at `path` as this user may
    /// see it now, from its stamp ([`Resources::stamp`]) rather than its
    /// content, so checking it reads nothing: `None` if it is not there
    /// or may not be read.
    fn stamp(&self, path: &str) -> Option<u64> {
        let (database, doc_path) = split(path)?;
        let (incarnation, version) = self.resources.stamp(self.user, database, doc_path).ok()?;
        Some(crate::schema_cache::print_stamp(incarnation, version))
    }

    /// The fingerprints kept since [`Sources::fingerprinting`].
    pub(crate) fn take_prints(&self) -> Vec<Print> {
        self.prints.as_ref().map(RefCell::take).unwrap_or_default()
    }

    /// The fingerprint `source` has now, as this user reads it: `None` if
    /// it is not there or may not be read.
    pub(crate) fn print_now(&self, source: &PrintSource) -> Option<u64> {
        match source {
            PrintSource::Stored(path) => self.stamp(path),
            PrintSource::Web(url) => {
                let saved = self.prints.as_ref().map(RefCell::take);
                let now = self.web_bytes(url).ok().map(|(bytes, _)| {
                    // Reading again is not reading something new.
                    self.used.borrow_mut().pop();
                    crate::schema_cache::print_bytes(&bytes)
                });
                if let (Some(prints), Some(saved)) = (&self.prints, saved) {
                    *prints.borrow_mut() = saved;
                }
                now
            }
        }
    }

    /// The same, downloading plain `http:` schemas when `agreed`.
    pub(crate) fn allowing_http(mut self, agreed: bool) -> Self {
        self.plain_http = agreed;
        self
    }

    /// The stored document at `path` (`/database/…`), as a tree whose base
    /// URI is that path.
    pub(crate) fn stored(&self, path: &str) -> Result<NodeHandle, EngineError> {
        self.stored_as(path, path)
    }

    /// [`Sources::stored`], with `base` as the tree's base URI: RELAX NG
    /// resolves references against a URI with a scheme, so its schemas
    /// are read as `urdr:/database/…`.
    pub(crate) fn stored_as(&self, path: &str, base: &str) -> Result<NodeHandle, EngineError> {
        if let Some(tree) = self.remembered(base) {
            return Ok(tree);
        }
        let Some((database, doc_path)) = split(path) else {
            return Err(EngineError::new(
                ErrorCode::RES0001,
                format!("{path} names no document"),
            ));
        };
        // The stamp is taken before the content is read: if the document
        // changes in between, the stamp kept is older than the content,
        // and the next use only compiles again.
        let print = Print {
            source: PrintSource::Stored(path.to_owned()),
            print: if self.prints.is_some() {
                self.stamp(path)
            } else {
                None
            },
        };
        if self.prints.is_some() {
            self.print(print.source.clone(), print.print);
        }
        let doc = self.resources.document(self.user, database, doc_path)?;
        let events = doc.events();
        let mut builder = TreeBuilder::new().with_document_uri(Some(base));
        for e in events {
            builder
                .event(e)
                .map_err(|e| EngineError::new(ErrorCode::DOC0001, e.message().to_owned()))?;
        }
        let tree = builder
            .finish()
            .map_err(|e| EngineError::new(ErrorCode::DOC0001, e.message().to_owned()))?;
        self.used.borrow_mut().push(path.to_owned());
        let root = tree.root_handle();
        self.trees.borrow_mut().insert(
            base.to_owned(),
            Memo {
                tree: root.clone(),
                used: path.to_owned(),
                print,
            },
        );
        Ok(root)
    }

    /// The bytes of the stored resource at `path` (`/database/…`): a
    /// binary resource as stored, such as a DTD or a RELAX NG schema in
    /// compact syntax, which are not XML documents.
    ///
    /// # Errors
    /// `urdr:RES0001` if there is none, `urdr:PERM0001` without `read`,
    /// `urdr:SCHM0001` for an XML document.
    pub(crate) fn stored_bytes(&self, path: &str) -> Result<Vec<u8>, EngineError> {
        let Some((database, doc_path)) = split(path) else {
            return Err(EngineError::new(
                ErrorCode::RES0001,
                format!("{path} names no document"),
            ));
        };
        if self.prints.is_some() {
            let stamp = self.stamp(path);
            self.print(PrintSource::Stored(path.to_owned()), stamp);
        }
        match self.resources.resource(self.user, database, doc_path)?.0 {
            Found::Binary(bytes) => {
                self.used.borrow_mut().push(path.to_owned());
                Ok(bytes)
            }
            Found::Xml(_) => Err(EngineError::new(
                ErrorCode::SCHM0001,
                format!(
                    "{path} is an XML document; store a DTD or compact syntax schema as a binary resource"
                ),
            )),
        }
    }

    /// The bytes of the schema at `url` and the address they came from:
    /// the server's copy, downloaded first if it has none.
    ///
    /// # Errors
    /// `urdr:PERM0001` for an address that is not `https:` on a listed
    /// site, or that leads inside the server's network; `urdr:SCHM0001`
    /// if the download fails or passes a limit.
    pub(crate) fn web_bytes(&self, url: &str) -> Result<(Vec<u8>, String), EngineError> {
        if is_plain_http(url) && !self.plain_http {
            // A copy someone downloaded with agreement serves everyone;
            // otherwise the user is asked first.
            let (kept, checked) = self.web.store.kept(&self.web.fetcher, url)?;
            let Some((bytes, source)) = kept else {
                let e = needs_agreement(&checked);
                let mut needed = self.needs_http.borrow_mut();
                if !needed.contains(&checked) {
                    needed.push(checked);
                }
                return Err(e);
            };
            self.used.borrow_mut().push(source.clone());
            self.print(
                PrintSource::Web(url.to_owned()),
                Some(crate::schema_cache::print_bytes(&bytes)),
            );
            return Ok((bytes, source));
        }
        let (bytes, source) = self
            .web
            .store
            .get(&self.web.fetcher, url, self.plain_http)?;
        self.used.borrow_mut().push(source.clone());
        self.print(
            PrintSource::Web(url.to_owned()),
            Some(crate::schema_cache::print_bytes(&bytes)),
        );
        Ok((bytes, source))
    }

    /// The schema at `url` as a tree whose base URI is the address it
    /// came from, so its own relative references resolve there.
    pub(crate) fn web(&self, url: &str) -> Result<NodeHandle, EngineError> {
        if let Some(tree) = self.remembered(url) {
            return Ok(tree);
        }
        let (bytes, source) = self.web_bytes(url)?;
        let print = Print {
            source: PrintSource::Web(url.to_owned()),
            print: Some(crate::schema_cache::print_bytes(&bytes)),
        };
        let options = ParseOptions {
            base_uri: Some(&source),
            ..ParseOptions::default()
        };
        let tree = parse_tree(&bytes, options).map_err(|e| {
            EngineError::new(
                ErrorCode::SCHM0001,
                format!("the schema {url} is not well-formed: {}", e.message()),
            )
        })?;
        let root = tree.root_handle();
        self.trees.borrow_mut().insert(
            url.to_owned(),
            Memo {
                tree: root.clone(),
                used: source,
                print,
            },
        );
        Ok(root)
    }

    /// The schema document `location` names, written in a document whose
    /// base is `base`: a stored document or a web copy. `Ok(None)` if a
    /// stored one does not exist or may not be read, which is not an
    /// error by itself.
    ///
    /// # Errors
    /// As for [`Sources::web`], and `urdr:DOC0001` for a stored document
    /// that does not build.
    pub(crate) fn document(
        &self,
        location: &str,
        base: &str,
    ) -> Result<Option<NodeHandle>, EngineError> {
        match resolve(location, base) {
            Ok(path) => match self.stored(&path) {
                Ok(doc) => Ok(Some(doc)),
                Err(e) if e.code == ErrorCode::DOC0001 => Err(e),
                Err(_) => Ok(None),
            },
            Err(uri) => self.web(&uri).map(Some),
        }
    }

    /// Keeps `e` as the failure to report, unless one is kept already.
    pub(crate) fn remember(&self, e: EngineError) -> String {
        let message = e.message.clone();
        self.failure.borrow_mut().get_or_insert(e);
        message
    }
}

impl SchemaResolver for Sources<'_> {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(base), Some(location)) = (base, location) else {
            return Ok(None);
        };
        self.document(location, base).map_err(|e| self.remember(e))
    }
}

/// The scheme stored schemas are read under by RELAX NG and Schematron,
/// which resolve references against URIs with a scheme.
pub(crate) const STORED: &str = "urdr:";

/// RELAX NG's `include` and `externalRef`, and Schematron's `include`,
/// `extends` and `documents`, through [`Sources`]. Stored schemas are read
/// with the base URI `urdr:/database/…`.
pub(crate) struct UriSources<'a, 'b>(pub(crate) &'b Sources<'a>);

impl UriSources<'_, '_> {
    /// The schema document at `location` (a path in the server or an
    /// address), written in a document whose base is `base`, read as
    /// RELAX NG and Schematron want it. `Ok(None)` if it is not stored.
    pub(crate) fn root(
        &self,
        location: &str,
        base: &str,
    ) -> Result<Option<NodeHandle>, EngineError> {
        match resolve(location, base) {
            Ok(path) => self.stored(&path),
            Err(uri) => self.0.web(&uri).map(Some),
        }
    }

    fn stored(&self, path: &str) -> Result<Option<NodeHandle>, EngineError> {
        match self.0.stored_as(path, &format!("{STORED}{path}")) {
            Ok(doc) => Ok(Some(doc)),
            Err(e) if e.code == ErrorCode::RES0001 => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The text at `location`, for a RELAX NG schema in compact syntax,
    /// and the base URI its own references resolve against. `Ok(None)` if
    /// it is not stored.
    pub(crate) fn text(
        &self,
        location: &str,
        base: &str,
    ) -> Result<Option<(String, String)>, EngineError> {
        let (bytes, base) = match resolve(location, base) {
            Ok(path) => match self.0.stored_bytes(&path) {
                Ok(b) => (b, format!("{STORED}{path}")),
                Err(e) if e.code == ErrorCode::RES0001 => return Ok(None),
                Err(e) => return Err(e),
            },
            Err(uri) => self.0.web_bytes(&uri)?,
        };
        let text = String::from_utf8(bytes).map_err(|_| {
            EngineError::new(
                ErrorCode::SCHM0001,
                format!("the schema {location} is not UTF-8 text"),
            )
        })?;
        Ok(Some((text, base)))
    }

    /// A stored path or an address, as a URI a schema resolves to.
    fn found(&self, uri: &str) -> Result<Option<NodeHandle>, EngineError> {
        match uri.strip_prefix(STORED) {
            Some(path) => self.stored(path),
            // A document's own base is a plain path in the server.
            None if uri.starts_with('/') => self.stored(uri),
            None => self.0.web(uri).map(Some),
        }
    }
}

impl rng::Resolver for UriSources<'_, '_> {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        self.found(uri).map_err(|e| self.0.remember(e))
    }

    fn resolve_compact(&self, uri: &str) -> Result<Option<String>, String> {
        let base = uri.strip_prefix(STORED).unwrap_or(uri);
        self.text(base, base)
            .map(|t| t.map(|(text, _)| text))
            .map_err(|e| self.0.remember(e))
    }
}

/// A DTD's external subset and external entities through [`Sources`]:
/// stored binary resources, or copies from the web. Nothing is read from
/// the server's file system (invariant 16).
pub(crate) struct DtdSources<'a, 'b> {
    pub(crate) sources: &'b Sources<'a>,
    /// The first location that is not stored, for the report's note.
    pub(crate) missing: RefCell<Option<String>>,
}

impl EntityResolver for DtdSources<'_, '_> {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
        let base = base.unwrap_or("/");
        let found = match resolve(system_id, base) {
            Ok(path) => self.sources.stored_bytes(&path).map(|b| (b, path)),
            Err(uri) => self.sources.web_bytes(&uri),
        };
        match found {
            Ok((bytes, location)) => Ok((Box::new(std::io::Cursor::new(bytes)), location)),
            Err(e) => {
                let kind = if e.code == ErrorCode::RES0001 {
                    self.missing
                        .borrow_mut()
                        .get_or_insert_with(|| resolve(system_id, base).unwrap_or_else(|u| u));
                    std::io::ErrorKind::NotFound
                } else {
                    std::io::ErrorKind::PermissionDenied
                };
                let message = if kind == std::io::ErrorKind::NotFound {
                    e.message
                } else {
                    self.sources.remember(e)
                };
                Err(std::io::Error::new(kind, message))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_in_the_server_and_on_the_web() {
        assert_eq!(
            resolve("l.xsd", "/db/c/d.xml"),
            Ok("/db/c/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("../s/l.xsd", "/db/c/d.xml"),
            Ok("/db/s/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("/other/l.xsd", "/db/c/d.xml"),
            Ok("/other/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("https://example.org/l.xsd", "/db/c/d.xml"),
            Err("https://example.org/l.xsd".to_owned())
        );
        assert_eq!(
            resolve("b.xsd", "https://example.org/s/a.xsd"),
            Err("https://example.org/s/b.xsd".to_owned())
        );
        assert_eq!(
            resolve("/etc/passwd", "https://example.org/s/a.xsd"),
            Err("https://example.org/etc/passwd".to_owned())
        );
        assert_eq!(
            resolve("t.rng", "urdr:/db/s/a.rng"),
            Ok("/db/s/t.rng".to_owned())
        );
        assert_eq!(
            resolve("urdr:/db/s/t.rng", "/x/y"),
            Ok("/db/s/t.rng".to_owned())
        );
        assert_eq!(split("/db/c/l.xsd"), Some(("db", "c/l.xsd")));
        assert_eq!(split("/db"), None);
    }
}
