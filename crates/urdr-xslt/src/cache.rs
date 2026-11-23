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
//! Stylesheets compiled with static parameters are not kept: their
//! compiled form depends on the parameter values as well as the texts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};

use crate::compile::{CompileOptions, ModuleLoader, Stylesheet, read_stylesheet};
use crate::error::Result;
use crate::generate::Entry;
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
    /// The plans made for each entry point (`None`: the default one).
    prepared: Mutex<HashMap<Option<Entry>, Arc<Prepared>>>,
}

impl Compiled {
    /// A stylesheet compiled without the cache, to prepare like a kept
    /// one.
    #[must_use]
    pub fn from_stylesheet(stylesheet: Stylesheet) -> Self {
        Self::new(stylesheet, Vec::new())
    }

    fn new(stylesheet: Stylesheet, modules: Vec<(String, Digest32)>) -> Self {
        Self {
            stylesheet: Arc::new(stylesheet),
            modules,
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
        // Stylesheets with static parameters or used packages are not kept.
        if self.capacity == 0 || !options.static_params.is_empty() || options.packages.is_some() {
            let s = read_stylesheet(text, uri, options)?;
            return Ok(Arc::new(Compiled::new(s, Vec::new())));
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
        {
            return Ok(c);
        }
        let (s, modules) = match options.loader {
            Some(inner) => {
                let recording = Recording {
                    inner,
                    seen: Mutex::new(Vec::new()),
                };
                let s = read_stylesheet(
                    text,
                    uri,
                    &CompileOptions {
                        static_params: HashMap::new(),
                        loader: Some(&recording),
                        packages: None,
                    },
                )?;
                let seen = recording
                    .seen
                    .into_inner()
                    .unwrap_or_else(PoisonError::into_inner);
                (s, seen)
            }
            None => (read_stylesheet(text, uri, options)?, Vec::new()),
        };
        let c = Arc::new(Compiled::new(s, modules));
        let mut entries = self.lock();
        entries.retain(|(k, _)| *k != key);
        entries.push((key, Arc::clone(&c)));
        let excess = entries.len().saturating_sub(self.capacity);
        entries.drain(..excess);
        Ok(c)
    }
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
