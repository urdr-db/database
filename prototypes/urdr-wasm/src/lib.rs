//! PROTOTYPE ONLY: three calls a browser can make into Urdr's engine,
//! all on in-memory text. Errors come back as `Err(String)`.

use urdr_xdm::Item;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};
use wasm_bindgen::prelude::*;

fn params() -> Params {
    Params { omit_xml_declaration: true, ..Params::default() }
}

/// Runs an XQuery 3.1 query with `xml` (if not empty) as the context item.
/// `now_unix_ms` is the browser's clock: Rust cannot read it on wasm32.
#[wasm_bindgen]
pub fn xquery(query: &str, xml: &str, now_unix_ms: f64, tz_minutes: i32) -> Result<String, String> {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    let module = analyze_query(query, &ctx, &NoModules).map_err(|e| format!("{e:?}"))?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let context_item = if xml.is_empty() {
        None
    } else {
        let t = parse_tree(xml.as_bytes(), ParseOptions::default()).map_err(|e| e.to_string())?;
        Some(Item::Node(t.root_handle()))
    };
    let nanos = (now_unix_ms as i128) * 1_000_000;
    let tz = tz_minutes as i16;
    let now = urdr_xq_functions::builtins::datetime_from_unix_nanos(nanos, tz).ok();
    let dc = DynamicContext {
        context_item,
        current_datetime: now,
        implicit_timezone: tz,
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.to_string())?;
    serialize(&seq, &params()).map_err(|e| e.to_string())
}

/// Runs an XSLT 3.0 stylesheet on `xml`.
#[wasm_bindgen]
pub fn xslt(stylesheet: &str, xml: &str, now_unix_ms: f64) -> Result<String, String> {
    use urdr_xslt::{CompileOptions, SpaceRules, TransformOptions, parse_source, read_stylesheet, transform};
    let s = read_stylesheet(stylesheet.as_bytes(), "urn:browser:main.xsl", &CompileOptions::default())
        .map_err(|e| e.to_string())?;
    let tree = parse_source(xml.as_bytes(), ParseOptions::default(), &SpaceRules::of(&s))
        .map_err(|e| e.to_string())?;
    let now = urdr_xq_functions::builtins::datetime_from_unix_nanos((now_unix_ms as i128) * 1_000_000, 0).ok();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        current_datetime: now,
        ..TransformOptions::default()
    };
    let r = transform(&s, options).map_err(|e| e.to_string())?;
    serialize(&r.principal, &params()).map_err(|e| e.to_string())
}

/// Validates `xml` against an XSD 1.1 schema. Returns "valid" or the errors.
#[wasm_bindgen]
pub fn validate_xsd(schema: &str, xml: &str) -> Result<String, String> {
    use urdr_xml_validate::xsd;
    let sd = parse_tree(schema.as_bytes(), ParseOptions::default()).map_err(|e| e.to_string())?;
    let schema = xsd::load(&[sd.root_handle()]).map_err(|e| format!("{e:?}"))?;
    let doc = parse_tree(xml.as_bytes(), ParseOptions::default()).map_err(|e| e.to_string())?;
    match xsd::validate(&schema, &doc.root_handle()) {
        Ok(_) => Ok("valid".into()),
        Err(errs) => Ok(errs.iter().map(|e| format!("{e:?}")).collect::<Vec<_>>().join("\n")),
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console)]
    fn error(s: &str);
}

/// Sends Rust panics to the browser console.
#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| error(&format!("panic: {info}"))));
}

#[cfg(target_family = "wasm")]
/// The size of the module's linear memory, in bytes.
#[wasm_bindgen]
pub fn memory_bytes() -> f64 {
    core::arch::wasm32::memory_size(0) as f64 * 65536.0
}
