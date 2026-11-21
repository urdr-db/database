//! The Urdr XSLT processor under test.
//!
//! Until the template engine exists (X-02), the processor only compiles:
//! a stylesheet with a static error fails with its code, and one that
//! compiles is "not supported" yet. That measures X-01: every stylesheet
//! in the suite either compiles or fails with its expected static error.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use urdr_xslt::compile::{CompileOptions, FileLoader};
use urdr_xslt::static_eval::{self, StaticScope};
use urdr_xslt::tree::Pos;
use urdr_xslt::xpath::{NameContext, XPathText, resolve_names, resolve_qname};

use crate::run::{Execution, QueryValue};

use super::catalog::{XsltAssertion, XsltParam};
use super::run::{TARGET_FEATURES, XsltProcessor, XsltRequest, XsltRun};

/// Runs test cases on `urdr-xslt`.
#[derive(Debug, Default)]
pub struct UrdrXsltProcessor;

impl UrdrXsltProcessor {
    /// A new processor.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

fn file_uri(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

/// Evaluates a static parameter's value from the catalog.
fn static_param(p: &XsltParam) -> Result<((String, String), urdr_xdm::Sequence), String> {
    let ctx = NameContext {
        namespaces: Arc::new(p.namespaces.clone()),
        default_element_namespace: String::new(),
    };
    let name = p
        .name
        .as_deref()
        .ok_or("a static parameter without a name")?;
    let qname = resolve_qname(name, &ctx, None).map_err(|e| e.to_string())?;
    let mut x = XPathText::default();
    let mut e = x
        .expr(&p.select, Pos::default())
        .map_err(|e| e.0.to_string())?;
    resolve_names(&mut e, &ctx).map_err(|e| e.0.to_string())?;
    let v = static_eval::evaluate(e, &ctx, &StaticScope::default(), None)
        .map_err(|e| e.0.to_string())?;
    Ok(((qname.uri, qname.local), v))
}

impl XsltProcessor for UrdrXsltProcessor {
    fn name(&self) -> String {
        "urdr".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => TARGET_FEATURES.contains(&value),
            _ => true,
        }
    }

    fn transform(&mut self, request: &XsltRequest<'_>) -> XsltRun {
        let unsupported = |why: &str| XsltRun::of(Execution::Unsupported(why.to_owned()));
        let test = &request.test_case.test;
        if !test.packages.is_empty() || request.environment.is_some_and(|e| !e.packages.is_empty())
        {
            return unsupported("packages are not supported yet (X-04)");
        }
        let stylesheets = test
            .stylesheets
            .iter()
            .chain(request.environment.iter().flat_map(|e| &e.stylesheets));
        let Some(principal) = stylesheets.clone().find(|s| s.is_principal()) else {
            return unsupported(
                "no principal stylesheet (embedded stylesheets are not supported yet)",
            );
        };
        let text = match std::fs::read(&principal.file) {
            Ok(t) => t,
            Err(e) => {
                return XsltRun::of(Execution::Unsupported(format!(
                    "cannot read {}: {e}",
                    principal.file.display()
                )));
            }
        };
        let mut static_params = HashMap::new();
        let env_params = request.environment.iter().flat_map(|e| &e.params);
        for p in env_params.chain(&test.params).filter(|p| p.is_static) {
            match static_param(p) {
                Ok((k, v)) => {
                    static_params.insert(k, v);
                }
                Err(e) => return unsupported(&format!("cannot evaluate a static parameter: {e}")),
            }
        }
        let options = CompileOptions {
            static_params,
            loader: Some(&FileLoader),
        };
        match urdr_xslt::read_stylesheet(&text, &file_uri(&principal.file), &options) {
            Ok(_) => unsupported("the stylesheet compiles; running it needs X-02"),
            Err(e) => XsltRun::of(Execution::Error {
                code: format!("err:{}", e.code()),
                message: e.to_string(),
            }),
        }
    }

    fn check(
        &mut self,
        _value: &dyn QueryValue,
        _assertion: &XsltAssertion,
    ) -> Result<bool, String> {
        Err("results are not produced yet".into())
    }
}
