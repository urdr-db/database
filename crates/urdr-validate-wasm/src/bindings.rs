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
