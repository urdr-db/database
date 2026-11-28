//! The functions Urðr Studio calls, as `wasm-bindgen` exports them.
//!
//! The `#[wasm_bindgen]` marker writes the glue that copies text between
//! JavaScript and the module's memory, including `#[unsafe(no_mangle)]`
//! export markers. That generated glue is the only unsafe code in the
//! crate, so the lint is allowed here alone.
#![allow(unsafe_code)]

use wasm_bindgen::prelude::wasm_bindgen;

/// Checks a document against its schemas. `request` and the result are
/// JSON, as [`crate::request_from_json`] and [`crate::result_to_json`]
/// describe.
#[wasm_bindgen]
#[must_use]
pub fn validate(request: &str) -> String {
    match crate::request_from_json(request) {
        Ok(r) => crate::result_to_json(&crate::validate(&r)),
        Err(message) => crate::result_to_json(&Err(crate::Failure {
            code: "REQUEST",
            message: format!("the request is not usable: {message}"),
        })),
    }
}

/// Runs an XSLT stylesheet. `request` and the result are JSON, as
/// [`crate::transform::transform_request_from_json`] and
/// [`crate::transform::transform_result_to_json`] describe.
#[wasm_bindgen]
#[must_use]
pub fn transform(request: &str) -> String {
    use crate::transform::{
        TransformFailure, transform, transform_request_from_json, transform_result_to_json,
    };
    match transform_request_from_json(request) {
        Ok(r) => transform_result_to_json(&transform(&r)),
        Err(message) => transform_result_to_json(&Err(TransformFailure {
            code: "REQUEST".to_owned(),
            message: format!("the request is not usable: {message}"),
            messages: Vec::new(),
            needed: Vec::new(),
        })),
    }
}

/// The outline of a document's schema, for suggestions. `request` is the
/// JSON of [`crate::request_from_json`]; the result is that of
/// [`crate::outline::outline_to_json`].
#[wasm_bindgen]
#[must_use]
pub fn outline(request: &str) -> String {
    use crate::outline::{outline, outline_to_json};
    match crate::request_from_json(request) {
        Ok(r) => outline_to_json(&outline(&r)),
        Err(message) => outline_to_json(&Err(crate::Failure {
            code: "REQUEST",
            message: format!("the request is not usable: {message}"),
        })),
    }
}

fn check_with(
    request: &str,
    check: fn(&crate::static_check::CheckRequest) -> crate::static_check::CheckReport,
) -> String {
    use crate::static_check::{
        CheckProblem, CheckReport, check_report_to_json, check_request_from_json,
    };
    match check_request_from_json(request) {
        Ok(r) => check_report_to_json(&check(&r)),
        Err(message) => check_report_to_json(&CheckReport {
            problems: vec![CheckProblem {
                code: "REQUEST".to_owned(),
                message: format!("the request is not usable: {message}"),
                span: None,
                line: 0,
                column: 0,
                uri: None,
            }],
            needed: Vec::new(),
        }),
    }
}

/// Checks an XQuery module without running it. `request` and the result
/// are JSON, as [`crate::static_check::check_request_from_json`] and
/// [`crate::static_check::check_report_to_json`] describe.
#[wasm_bindgen(js_name = checkXquery)]
#[must_use]
pub fn check_xquery(request: &str) -> String {
    check_with(request, crate::static_check::check_xquery)
}

/// Checks an XPath expression, as [`check_xquery`] does a query.
#[wasm_bindgen(js_name = checkXpath)]
#[must_use]
pub fn check_xpath(request: &str) -> String {
    check_with(request, crate::static_check::check_xpath)
}

/// Checks an XSLT stylesheet without running it, as [`check_xquery`]
/// does a query.
#[wasm_bindgen(js_name = checkXslt)]
#[must_use]
pub fn check_xslt(request: &str) -> String {
    check_with(request, crate::static_check::check_xslt)
}
