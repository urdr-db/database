//! Compiled stylesheets, kept for the next run (work package X-03,
//! decision `stylesheet-cache`).
//!
//! Reading, checking, generating, analyzing and planning a stylesheet costs
//! far more than running it, so a host that runs the same stylesheet again
//! keeps the compiled form here. A stylesheet is known by its content: the
//! cache key is a SHA-256 digest of its base URI and text, and an entry
//! remembers the digest of every module it imported or included. Each run
//! still reads the principal text and every module through the caller's
//! [`ModuleLoader`], with the caller's permissions, and reuses the compiled
//! form only when every text is unchanged. A stale or unreadable module
//! means the stylesheet is compiled again, which reports the error a
//! fresh compile would.
//!
//! Packages that `xsl:use-package` found count as modules: an entry
//! remembers the versions the package loader offered for each name and
//! the digest of each package it read, and is used again only when the
//! loader still offers the same versions and texts, so the same packages
//! would be chosen.
//!
//! Stylesheets compiled with static parameters are not kept: their
//! compiled form depends on the parameter values as well as the texts.
//! Neither is a stylesheet whose static expressions ran `fn:transform`:
//! what that transformation read is not among the texts compared.
//! Nor is one with a static variable whose value holds a function: the
//! compiled stylesheet keeps the run behind it (`Stylesheet::kept`), and
//! a call into that run reads with the access, and stops by the signal
//! and limits, of the request that compiled it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::compile::{CompileOptions, ModuleLoader, Stylesheet, read_stylesheet};
use crate::error::Result;
use crate::generate::Entry;
use crate::package::PackageLoader;
use crate::static_eval::StaticHost;
use crate::transform::{Prepared, prepare};

/// How many compiled stylesheets [`StylesheetCache::default`] keeps.
pub const DEFAULT_CAPACITY: usize = 64;

type Digest32 = [u8; 32];

fn digest(uri: &str, text: &[u8]) -> Digest32 {
    let mut h = Sha256::new();
    h.update(uri.as_bytes());
    h.update([0]);
    h.update(text);
    h.finalize().into()
}

/// A compiled stylesheet and the entry points made ready to run so far.
#[derive(Debug)]
pub struct Compiled {
    /// The stylesheet, read and checked.
    pub stylesheet: Arc<Stylesheet>,
    /// The modules it imported or included: URI and digest of the text.
    modules: Vec<(String, Digest32)>,
    /// What it asked the package loader, and the answers.
    packages: Vec<PackageRead>,
    /// The plans made for each entry point (`None`: the default one).
    prepared: Mutex<HashMap<Option<Entry>, Arc<Prepared>>>,
}

impl Compiled {
    /// A stylesheet compiled without the cache, to prepare like a kept
    /// one.
    #[must_use]
    pub fn from_stylesheet(stylesheet: Stylesheet) -> Self {
        Self::new(stylesheet, Vec::new(), Vec::new())
    }

    fn new(
        stylesheet: Stylesheet,
        modules: Vec<(String, Digest32)>,
        packages: Vec<PackageRead>,
    ) -> Self {
        Self {
            stylesheet: Arc::new(stylesheet),
            modules,
            packages,
            prepared: Mutex::new(HashMap::new()),
        }
    }

    /// The stylesheet made ready to run from `entry`, prepared once and
    /// then reused.
    ///
    /// # Errors
    /// Static errors found while preparing the stylesheet to run.
    pub fn prepare(&self, entry: Option<&Entry>) -> Result<Arc<Prepared>> {
        let key = entry.cloned();
        if let Some(p) = self.lock().get(&key) {
            return Ok(Arc::clone(p));
        }
        // Prepared outside the lock: two runs may both prepare, and the
        // second result is kept. Both are the same plan.
        let p = Arc::new(prepare(&self.stylesheet, entry)?);
        self.lock().insert(key, Arc::clone(&p));
        Ok(p)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Option<Entry>, Arc<Prepared>>> {
        self.prepared.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Notes that a static expression ran a transformation.
#[derive(Debug)]
struct Watched {
    inner: Arc<dyn urdr_xq_exec::Transformer>,
    called: AtomicBool,
}

impl urdr_xq_exec::Transformer for Watched {
    fn transform(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &urdr_xq_exec::Interrupt,
    ) -> std::result::Result<urdr_xdm::XdmMap, urdr_xq_exec::DynamicError> {
        self.called.store(true, Ordering::Relaxed);
        self.inner.transform(options, base_uri, interrupt)
    }

    fn transform_kept(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &urdr_xq_exec::Interrupt,
    ) -> std::result::Result<
        (urdr_xdm::XdmMap, Vec<urdr_xq_exec::KeptRun>),
        urdr_xq_exec::DynamicError,
    > {
        self.called.store(true, Ordering::Relaxed);
        self.inner.transform_kept(options, base_uri, interrupt)
    }
}

/// Records the modules a compile reads, with the digests of their texts.
struct Recording<'a> {
    inner: &'a dyn ModuleLoader,
    seen: Mutex<Vec<(String, Digest32)>>,
}

impl ModuleLoader for Recording<'_> {
    fn load(&self, uri: &str) -> std::result::Result<Vec<u8>, String> {
        let text = self.inner.load(uri)?;
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((uri.to_owned(), digest(uri, &text)));
        Ok(text)
    }
}

/// One question a compile asked its [`PackageLoader`], and the answer.
#[derive(Debug, PartialEq, Eq)]
enum PackageRead {
    /// The versions offered for a package name.
    Versions(String, Vec<String>),
    /// A package read: name, version, and the digest of its base URI and
    /// text.
    Load(String, String, Digest32),
}

/// Records what a compile asks the package loader.
struct RecordingPackages<'a> {
    inner: &'a dyn PackageLoader,
    seen: Mutex<Vec<PackageRead>>,
}

impl RecordingPackages<'_> {
    fn record(&self, read: PackageRead) {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(read);
    }
}

impl PackageLoader for RecordingPackages<'_> {
    fn versions(&self, name: &str) -> Vec<String> {
        let versions = self.inner.versions(name);
        self.record(PackageRead::Versions(name.to_owned(), versions.clone()));
        versions
    }

    fn load(&self, name: &str, version: &str) -> std::result::Result<(String, Vec<u8>), String> {
        let (uri, text) = self.inner.load(name, version)?;
        self.record(PackageRead::Load(
            name.to_owned(),
            version.to_owned(),
            digest(&uri, &text),
        ));
        Ok((uri, text))
    }
}

/// Compiled stylesheets by content, the least recently used dropped first.
#[derive(Debug)]
pub struct StylesheetCache {
    capacity: usize,
    /// Least recently used first.
    entries: Mutex<Vec<(Digest32, Arc<Compiled>)>>,
}

impl Default for StylesheetCache {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl StylesheetCache {
    /// A cache that keeps up to `capacity` compiled stylesheets; 0 keeps
    /// none.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(Vec::new()),
        }
    }

    /// How many compiled stylesheets are kept now.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no compiled stylesheet is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops every compiled stylesheet.
    pub fn clear(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(Digest32, Arc<Compiled>)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The compiled stylesheet whose principal module at `uri` has the
    /// text `text`: the kept one when it and every module it read are
    /// unchanged, read through `options.loader` now, and otherwise a new
    /// compile, which is kept.
    ///
    /// # Errors
    /// The first static error of the stylesheet, as [`read_stylesheet`].
    pub fn compile(
        &self,
        text: &[u8],
        uri: &str,
        options: &CompileOptions<'_>,
    ) -> Result<Arc<Compiled>> {
        // Stylesheets with static parameters are not kept.
        if self.capacity == 0 || !options.static_params.is_empty() {
            let s = read_stylesheet(text, uri, options)?;
            return Ok(Arc::new(Compiled::new(s, Vec::new(), Vec::new())));
        }
        let key = digest(uri, text);
        let found = {
            let mut entries = self.lock();
            entries.iter().position(|(k, _)| *k == key).map(|i| {
                // Most recently used goes last.
                let e = entries.remove(i);
                let c = Arc::clone(&e.1);
                entries.push(e);
                c
            })
        };
        if let Some(c) = found
            && unchanged(&c.modules, options.loader)
            && packages_unchanged(&c.packages, options.packages)
        {
            return Ok(c);
        }
        let modules = options.loader.map(|inner| Recording {
            inner,
            seen: Mutex::new(Vec::new()),
        });
        let packages = options.packages.map(|inner| RecordingPackages {
            inner,
            seen: Mutex::new(Vec::new()),
        });
        // What a transformation run by a static expression reads is not
        // among the modules compared above, so a stylesheet that ran one
        // is compiled each time.
        let watched = options.static_host.transformer.as_ref().map(|inner| {
            Arc::new(Watched {
                inner: Arc::clone(inner),
                called: AtomicBool::new(false),
            })
        });
        let s = read_stylesheet(
            text,
            uri,
            &CompileOptions {
                static_params: HashMap::new(),
                loader: modules.as_ref().map(|r| r as &dyn ModuleLoader),
                packages: packages.as_ref().map(|r| r as &dyn PackageLoader),
                streamability: options.streamability,
                xml11: options.xml11,
                ignore_disable_output_escaping: options.ignore_disable_output_escaping,
                static_host: StaticHost {
                    transformer: watched
                        .clone()
                        .map(|w| w as Arc<dyn urdr_xq_exec::Transformer>),
                    interrupt: options.static_host.interrupt.clone(),
                },
            },
        )?;
        let modules = modules.map_or_else(Vec::new, |r| {
            r.seen.into_inner().unwrap_or_else(PoisonError::into_inner)
        });
        let packages = packages.map_or_else(Vec::new, |r| {
            r.seen.into_inner().unwrap_or_else(PoisonError::into_inner)
        });
        // The runs a stylesheet keeps are those of this compilation: with
        // the access of its caller and that caller's stop signal. Another
        // request must not call into them.
        let keeps_runs = !s.kept.is_empty();
        let c = Arc::new(Compiled::new(s, modules, packages));
        if keeps_runs || watched.is_some_and(|w| w.called.load(Ordering::Relaxed)) {
            return Ok(c);
        }
        let mut entries = self.lock();
        entries.retain(|(k, _)| *k != key);
        entries.push((key, Arc::clone(&c)));
        let excess = entries.len().saturating_sub(self.capacity);
        entries.drain(..excess);
        Ok(c)
    }
}

/// Whether `loader` still answers every question the compile asked as it
/// did then.
fn packages_unchanged(reads: &[PackageRead], loader: Option<&dyn PackageLoader>) -> bool {
    reads.iter().all(|read| match (read, loader) {
        (PackageRead::Versions(name, versions), Some(l)) => l.versions(name) == *versions,
        (PackageRead::Load(name, version, d), Some(l)) => l
            .load(name, version)
            .is_ok_and(|(uri, text)| digest(&uri, &text) == *d),
        (_, None) => false,
    })
}

/// Whether every module still reads, through `loader`, as it did.
fn unchanged(modules: &[(String, Digest32)], loader: Option<&dyn ModuleLoader>) -> bool {
    modules.iter().all(|(uri, d)| {
        loader
            .and_then(|l| l.load(uri).ok())
            .is_some_and(|text| digest(uri, &text) == *d)
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Modules in memory; `None` cannot be read.
    struct Mem(Mutex<HashMap<String, Option<String>>>);

    impl Mem {
        fn new(modules: &[(&str, &str)]) -> Self {
            Self(Mutex::new(
                modules
                    .iter()
                    .map(|(u, t)| ((*u).to_owned(), Some((*t).to_owned())))
                    .collect(),
            ))
        }

        fn set(&self, uri: &str, text: Option<&str>) {
            self.0
                .lock()
                .unwrap()
                .insert(uri.to_owned(), text.map(str::to_owned));
        }
    }

    impl ModuleLoader for Mem {
        fn load(&self, uri: &str) -> std::result::Result<Vec<u8>, String> {
            match self.0.lock().unwrap().get(uri) {
                Some(Some(t)) => Ok(t.clone().into_bytes()),
                _ => Err(format!("{uri} cannot be read")),
            }
        }
    }

    const MAIN: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
        <xsl:include href="inc.xsl"/></xsl:stylesheet>"#;

    fn inc(name: &str) -> String {
        format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                <xsl:template name="{name}"/></xsl:stylesheet>"#
        )
    }

    fn options(loader: &Mem) -> CompileOptions<'_> {
        CompileOptions {
            loader: Some(loader),
            ..CompileOptions::default()
        }
    }

    #[test]
    fn the_same_texts_reuse_the_compiled_stylesheet() {
        let mem = Mem::new(&[("file:///s/inc.xsl", &inc("a"))]);
        let cache = StylesheetCache::default();
        let one = cache
            .compile(MAIN.as_bytes(), "file:///s/main.xsl", &options(&mem))
            .unwrap();
        let two = cache
            .compile(MAIN.as_bytes(), "file:///s/main.xsl", &options(&mem))
            .unwrap();
        assert!(Arc::ptr_eq(&one, &two));
        assert!(Arc::ptr_eq(
            &one.prepare(None).unwrap(),
            &two.prepare(None).unwrap()
        ));
        // Another base URI is another stylesheet: its includes resolve
        // elsewhere.
        mem.set("file:///t/inc.xsl", Some(&inc("a")));
        let other = cache
            .compile(MAIN.as_bytes(), "file:///t/main.xsl", &options(&mem))
            .unwrap();
        assert!(!Arc::ptr_eq(&one, &other));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn a_changed_or_unreadable_module_compiles_again() {
        let mem = Mem::new(&[("file:///s/inc.xsl", &inc("a"))]);
        let cache = StylesheetCache::default();
        let compile = || cache.compile(MAIN.as_bytes(), "file:///s/main.xsl", &options(&mem));
        let one = compile().unwrap();
        mem.set("file:///s/inc.xsl", Some(&inc("b")));
        let two = compile().unwrap();
        assert!(!Arc::ptr_eq(&one, &two));
        assert!(Arc::ptr_eq(&two, &compile().unwrap()));
        mem.set("file:///s/inc.xsl", None);
        assert_eq!(compile().unwrap_err().code(), "XTSE0165");
        // A loader-less caller cannot use what another caller loaded.
        mem.set("file:///s/inc.xsl", Some(&inc("b")));
        let none = cache.compile(
            MAIN.as_bytes(),
            "file:///s/main.xsl",
            &CompileOptions::default(),
        );
        assert!(none.is_err());
    }

    /// Packages in memory, by name: version and text.
    struct Packages(Mutex<Vec<(String, String, String)>>);

    impl PackageLoader for Packages {
        fn versions(&self, name: &str) -> Vec<String> {
            let all = self.0.lock().unwrap();
            all.iter()
                .filter(|(n, _, _)| n == name)
                .map(|(_, v, _)| v.clone())
                .collect()
        }

        fn load(
            &self,
            name: &str,
            version: &str,
        ) -> std::result::Result<(String, Vec<u8>), String> {
            let all = self.0.lock().unwrap();
            all.iter()
                .find(|(n, v, _)| n == name && v == version)
                .map(|(_, v, t)| (format!("file:///p/{v}.xsl"), t.clone().into_bytes()))
                .ok_or_else(|| format!("no package {name} {version}"))
        }
    }

    fn package(version: &str, template: &str) -> (String, String, String) {
        let text = format!(
            r#"<xsl:package name="urn:p" package-version="{version}" version="3.0"
                   xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:template name="{template}" visibility="public"/></xsl:package>"#
        );
        ("urn:p".to_owned(), version.to_owned(), text)
    }

    #[test]
    fn a_kept_stylesheet_notices_changed_packages() {
        const USES: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
            <xsl:use-package name="urn:p" package-version="*"/></xsl:stylesheet>"#;
        let mem = Mem::new(&[]);
        let packages = Packages(Mutex::new(vec![package("1.0", "a")]));
        let cache = StylesheetCache::default();
        let compile = || {
            cache.compile(
                USES.as_bytes(),
                "file:///s/main.xsl",
                &CompileOptions {
                    loader: Some(&mem),
                    packages: Some(&packages),
                    ..CompileOptions::default()
                },
            )
        };
        let one = compile().unwrap();
        assert!(Arc::ptr_eq(&one, &compile().unwrap()));
        // A changed package text compiles again.
        *packages.0.lock().unwrap() = vec![package("1.0", "b")];
        let two = compile().unwrap();
        assert!(!Arc::ptr_eq(&one, &two));
        // So does a new version, which would now be chosen.
        packages.0.lock().unwrap().push(package("2.0", "c"));
        let three = compile().unwrap();
        assert!(!Arc::ptr_eq(&two, &three));
        assert!(Arc::ptr_eq(&three, &compile().unwrap()));
        // And a package that is gone fails as a fresh compile would.
        packages.0.lock().unwrap().clear();
        assert_eq!(compile().unwrap_err().code(), "XTSE3000");
    }

    #[test]
    fn the_least_recently_used_stylesheet_goes_first() {
        let mem = Mem::new(&[]);
        let cache = StylesheetCache::new(2);
        let text = |n: usize| {
            format!(
                r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                    <xsl:template name="t{n}"/></xsl:stylesheet>"#
            )
        };
        let compile = |n: usize| {
            cache
                .compile(text(n).as_bytes(), "file:///s/main.xsl", &options(&mem))
                .unwrap()
        };
        let one = compile(1);
        compile(2);
        assert!(Arc::ptr_eq(&one, &compile(1)));
        compile(3);
        assert_eq!(cache.len(), 2);
        // 2 was used least recently, so it went; 1 stays.
        assert!(Arc::ptr_eq(&one, &compile(1)));
        cache.clear();
        assert!(cache.is_empty());
        assert!(!Arc::ptr_eq(&one, &compile(1)));
        // Capacity 0 keeps nothing.
        let none = StylesheetCache::new(0);
        none.compile(text(1).as_bytes(), "file:///s/a.xsl", &options(&mem))
            .unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn static_parameters_are_not_kept() {
        let mem = Mem::new(&[]);
        let cache = StylesheetCache::default();
        let text = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
            <xsl:param name="p" static="yes" select="1"/></xsl:stylesheet>"#;
        let mut o = options(&mem);
        o.static_params.insert(
            (String::new(), "p".to_owned()),
            urdr_xdm::Sequence::one(urdr_xdm::Item::Atomic(urdr_xdm::AtomicValue::string("2"))),
        );
        cache
            .compile(text.as_bytes(), "file:///s/a.xsl", &o)
            .unwrap();
        assert!(cache.is_empty());
    }

    #[test]
    fn the_cache_can_be_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<StylesheetCache>();
    }
}
