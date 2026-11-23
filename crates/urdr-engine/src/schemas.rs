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
//! is fetched.

use std::cell::RefCell;
use std::path::Path;

use urdr_security::schema_sites::SchemaSites;
use urdr_xdm::NodeHandle;
use urdr_xml_parse::uri::{has_scheme, resolve_reference};
use urdr_xml_parse::{ParseOptions, TreeBuilder, parse_tree};
use urdr_xml_validate::xsd::SchemaResolver;

use crate::error::{EngineError, ErrorCode};
use crate::fetch::Fetcher;
use crate::resources::Resources;
use crate::schema_store::{SchemaSiteList, SchemaStore};

/// Schemas on the web: the sites, the downloader and the kept copies.
#[derive(Debug)]
pub(crate) struct Web {
    pub(crate) fetcher: Fetcher,
    pub(crate) store: SchemaStore,
    /// Held while the list of added sites changes, so two changes at
    /// once do not lose one.
    pub(crate) editing: std::sync::Mutex<()>,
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
}

impl<'a> Sources<'a> {
    pub(crate) fn new(resources: &'a Resources, web: &'a Web, user: &'a str) -> Self {
        Self {
            resources,
            web,
            user,
            used: RefCell::default(),
            failure: RefCell::default(),
        }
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
        let Some((database, doc_path)) = split(path) else {
            return Err(EngineError::new(
                ErrorCode::RES0001,
                format!("{path} names no document"),
            ));
        };
        let doc = self.resources.document(self.user, database, doc_path)?;
        let mut builder = TreeBuilder::new().with_document_uri(Some(base));
        for e in doc.events() {
            builder
                .event(e)
                .map_err(|e| EngineError::new(ErrorCode::DOC0001, e.message().to_owned()))?;
        }
        let tree = builder
            .finish()
            .map_err(|e| EngineError::new(ErrorCode::DOC0001, e.message().to_owned()))?;
        self.used.borrow_mut().push(path.to_owned());
        Ok(tree.root_handle())
    }

    /// The bytes of the schema at `url` and the address they came from:
    /// the server's copy, downloaded first if it has none.
    ///
    /// # Errors
    /// `urdr:PERM0001` for an address that is not `https:` on a listed
    /// site, or that leads inside the server's network; `urdr:SCHM0001`
    /// if the download fails or passes a limit.
    pub(crate) fn web_bytes(&self, url: &str) -> Result<(Vec<u8>, String), EngineError> {
        let (bytes, source) = self.web.store.get(&self.web.fetcher, url)?;
        self.used.borrow_mut().push(source.clone());
        Ok((bytes, source))
    }

    /// The schema at `url` as a tree whose base URI is the address it
    /// came from, so its own relative references resolve there.
    pub(crate) fn web(&self, url: &str) -> Result<NodeHandle, EngineError> {
        let (bytes, source) = self.web_bytes(url)?;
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
        Ok(tree.root_handle())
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
    fn remember(&self, e: EngineError) -> String {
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
        assert_eq!(split("/db/c/l.xsd"), Some(("db", "c/l.xsd")));
        assert_eq!(split("/db"), None);
    }
}
