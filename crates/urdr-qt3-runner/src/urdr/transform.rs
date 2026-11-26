//! `fn:transform` for QT3 tests: the Urdr XSLT processor (`urdr-xslt`),
//! reading stylesheets and documents from the suite as the test's own
//! queries do. Urdr's engine offers `fn:transform` the same way over
//! stored documents, so the runner claims the `fn-transform-XSLT` and
//! `fn-transform-XSLT30` features.

use std::sync::Arc;

use urdr_xdm::XdmMap;
use urdr_xq_exec::{AvailableDocuments, DynamicError, Interrupt, Transformer};
use urdr_xslt::{ModuleLoader, Prepared, TransformHost};

use super::available::Available;

/// Runs `fn:transform` over what one test can read.
#[derive(Debug)]
pub(crate) struct SuiteTransformer {
    /// The test's documents, collections and resources.
    pub(crate) available: Arc<Available>,
    /// The packages the test offers, as name, version and file: those
    /// `xsl:use-package` and the `package-name` option find.
    pub(crate) packages: Vec<(String, String, std::path::PathBuf)>,
}

/// The packages of a [`SuiteTransformer`].
struct Packages<'a>(&'a [(String, String, std::path::PathBuf)]);

impl urdr_xslt::PackageLoader for Packages<'_> {
    fn versions(&self, name: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(n, _, _)| n == name)
            .map(|(_, v, _)| v.clone())
            .collect()
    }

    fn load(&self, name: &str, version: &str) -> Result<(String, Vec<u8>), String> {
        let (_, _, file) = self
            .0
            .iter()
            .find(|(n, v, _)| n == name && v == version)
            .ok_or_else(|| format!("no package {name} {version}"))?;
        let text =
            std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        Ok((super::available::file_uri(file), text))
    }
}

impl ModuleLoader for SuiteTransformer {
    /// A stylesheet module, from inside the suite only.
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        // An environment source named by its URI, or a suite file.
        let path = self
            .available
            .files
            .get(uri)
            .cloned()
            .or_else(|| self.available.suite_file(uri))
            .ok_or_else(|| format!("{uri} is not a file of the test suite"))?;
        std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
    }
}

impl TransformHost for SuiteTransformer {
    fn documents(
        &self,
        _prepared: &Prepared,
        _base: &str,
    ) -> Result<Option<Arc<dyn AvailableDocuments>>, DynamicError> {
        Ok(Some(
            Arc::clone(&self.available) as Arc<dyn AvailableDocuments>
        ))
    }

    fn static_transformer(&self) -> Option<Arc<dyn Transformer>> {
        // The static expressions of a stylesheet that `fn:transform`
        // runs call it over the suite's files, not the test's sources.
        Some(Arc::new(SuiteTransformer {
            available: Arc::new(Available {
                root: self.available.root.clone(),
                ..Available::default()
            }),
            packages: self.packages.clone(),
        }))
    }

    fn packages(&self, _base: &str) -> Option<Box<dyn urdr_xslt::PackageLoader + '_>> {
        (!self.packages.is_empty())
            .then(|| Box::new(Packages(&self.packages)) as Box<dyn urdr_xslt::PackageLoader + '_>)
    }
}

impl Transformer for SuiteTransformer {
    fn transform(
        &self,
        options: &XdmMap,
        base_uri: Option<&str>,
        interrupt: &Interrupt,
    ) -> Result<XdmMap, DynamicError> {
        urdr_xslt::call_transform(options, base_uri, self, interrupt)
    }

    fn transform_kept(
        &self,
        options: &XdmMap,
        base_uri: Option<&str>,
        interrupt: &Interrupt,
    ) -> Result<(XdmMap, Vec<urdr_xq_exec::KeptRun>), DynamicError> {
        urdr_xslt::call_transform_kept(options, base_uri, self, interrupt)
    }
}
