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
