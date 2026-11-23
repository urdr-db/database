//! The engine's side of XPath inside schemas (SA-09).
//!
//! Validators in `urdr-xml-validate` (layer 2) cannot call the query
//! engine directly, so they ask for XPath through the
//! [`XPathCompiler`] trait. [`SchemaXPath`] answers it with the engine's
//! own analyzer, planner and evaluator, so assertions, type alternatives
//! and Schematron rules run exactly the XPath that queries run.

use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, QName, Sequence};
use urdr_xml_validate::xpath::{
    CompiledXPath, XPathCompiler, XPathError, XPathLanguage, XPathStaticContext,
};
use urdr_xq_analyze::{ExpandedName, NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{Op, lower_with_base};
use urdr_xq_syntax::{Language, Version};

use crate::{
    AvailableDocuments, DynamicContext, DynamicError, Span, VarName, evaluate_to_sequence,
};

/// Compiles XPath for validators with the query engine. Pass it wherever a
/// validator takes a `&dyn XPathCompiler`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SchemaXPath;

impl XPathCompiler for SchemaXPath {
    fn compile(
        &self,
        expr: &str,
        language: XPathLanguage,
        ctx: &XPathStaticContext,
    ) -> Result<Arc<dyn CompiledXPath>, XPathError> {
        let version = match language {
            XPathLanguage::XPath20 => Version::V1_0,
            XPathLanguage::XPath30 => Version::V3_0,
            // XSD 1.1 asks for XPath 2.0 and lets a processor offer a
            // superset; 3.1 is a superset of 2.0.
            _ => Version::V3_1,
        };
        let mut sc = StaticContext::new(Language::XPath, version);
        sc.namespaces.extend(ctx.namespaces.iter().cloned());
        if let Some(ns) = &ctx.default_element_namespace {
            sc.default_element_namespace.clone_from(ns);
        }
        sc.base_uri.clone_from(&ctx.base_uri);
        sc.variables = ctx
            .variables
            .iter()
            .map(|q| ExpandedName {
                ns: q.namespace().unwrap_or("").to_owned(),
                local: q.local_name().to_owned(),
            })
            .collect();
        let module = analyze_query(expr, &sc, &NoModules)
            .map_err(|e| XPathError::new(e.code(), e.message()))?;
        // Lowering resolves the prefixes only it sees, as in
        // `xs:QName('p:n')`, with the same namespaces.
        let plan = lower_with_base(&module, &ctx.namespaces, ctx.base_uri.as_deref())
            .map_err(|e| error(&DynamicError::from(e)))?;
        Ok(Arc::new(Compiled {
            plan: Arc::new(plan),
        }))
    }
}

/// A compiled expression: the engine's plan.
#[derive(Debug)]
struct Compiled {
    plan: Arc<Op>,
}

impl CompiledXPath for Compiled {
    fn evaluate(
        &self,
        context_item: Option<&Item>,
        variables: &[(QName, Sequence)],
    ) -> Result<Sequence, XPathError> {
        let context = DynamicContext {
            context_item: context_item.cloned(),
            variables: variables
                .iter()
                .map(|(q, v)| {
                    (
                        VarName {
                            namespace: q.namespace().unwrap_or("").into(),
                            local: q.local_name().into(),
                        },
                        v.clone(),
                    )
                })
                .collect(),
            documents: Some(Arc::new(NoDocuments)),
            ..DynamicContext::default()
        };
        evaluate_to_sequence(&self.plan, &context).map_err(|e| error(&e))
    }

    fn evaluate_boolean(
        &self,
        context_item: Option<&Item>,
        variables: &[(QName, Sequence)],
    ) -> Result<bool, XPathError> {
        let value = self.evaluate(context_item, variables)?;
        urdr_xq_functions::builtins::ebv(&value).map_err(|e| XPathError::new(e.code(), e.message()))
    }
}

/// What XPath in a schema may read (XSD 1.1, §3.13.4.1 and §3.12.4): no
/// documents and no collections, and an empty default collection.
#[derive(Debug)]
struct NoDocuments;

impl AvailableDocuments for NoDocuments {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        Err(DynamicError::w3c(
            "FODC0002",
            format!("XPath in a schema cannot read the document {uri}"),
            Span::default(),
        ))
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        match uri {
            None => Ok(Vec::new()),
            Some(uri) => Err(DynamicError::w3c(
                "FODC0002",
                format!("XPath in a schema cannot read the collection {uri}"),
                Span::default(),
            )),
        }
    }

    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        self.collection(uri).map(|_| Vec::new())
    }
}

fn error(e: &DynamicError) -> XPathError {
    let (namespace, local) = e.code_name();
    let code = if namespace == crate::ERR_NAMESPACE {
        local.to_owned()
    } else {
        format!("Q{{{namespace}}}{local}")
    };
    XPathError::new(code, e.message.clone())
}
