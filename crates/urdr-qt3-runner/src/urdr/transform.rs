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
}
