//! Serialization 3.1: xml, xhtml, html, text, json and adaptive output methods.
//!
//! Layer: 2. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! Serializing turns query results back into text, like printing turns a
//! document on screen into ink on paper: the *output method* picks the
//! format and the *parameters* ([`Params`]) tune it.
//!
//! [`serialize`] writes a [`Sequence`] as a string with any of the six
//! methods of Serialization 3.1 and all of its parameters, including
//! character maps; [`serialize_to_bytes`] also encodes it. Parameters are
//! set by name ([`Params::set`], as `declare option output:...` and the
//! wire protocol give them) or from a parameter document
//! ([`Params::apply_document`]), the form `fn:serialize` also accepts.
//!
//! [`canonical`] writes a node as Canonical XML 1.1 (with comments), for
//! comparing documents in round-trip tests. [`write_events`] writes parser
//! events back as the markup the author wrote, for returning stored
//! documents (invariant 21).
//!
//! # Choices the specification leaves open
//!
//! - Indentation is two spaces per level. Whitespace is never added inside
//!   an element with non-whitespace text, inside `xml:space="preserve"`, or
//!   inside elements named in `suppress-indentation`; with the HTML and
//!   XHTML methods, not around phrasing elements such as `b` or `span`,
//!   nor inside `pre`, `script`, `style`, `textarea` and `title`.
//! - Characters the output encoding cannot hold are written as hexadecimal
//!   character references (`&#xE9;`) in text and attribute values, as
//!   `\uXXXX` in JSON strings, and are an error (`SERE0008`) in names,
//!   comments and with the text method. The adaptive method raises no
//!   such error (Serialization 3.1, section 10, leaves recovery to the
//!   implementation): it writes the character reference there too.
//! - Without `html-version`, the HTML and XHTML methods write HTML5.
//! - `fully-normalized` is written as NFC.
//!
//! # Where Urdr differs from the specification
//!
//! With [`Params::json_attribute_values`] set, the JSON method writes an
//! attribute node as a string holding its value: `@num="1"` becomes `"1"`.
//! Serialization 3.1 makes this an error (`SENR0001`). Server results use
//! it, because returning attribute values as JSON is the common case for
//! an XML database (maintainer's decision, slice 1 of Phase 1);
//! `fn:serialize` follows the specification.
//!
//! With [`Params::json_nodes`] set to [`JsonNodes::Direct`], the JSON
//! method writes elements and documents as plain JSON objects (decision
//! `xml-to-json`) instead of a string holding their XML:
//! `<entry n="1"><form>dům</form></entry>` becomes
//! `{"entry":{"@n":"1","form":"dům"}}`. Repeated elements become arrays,
//! and mixed content keeps `"#text"` (the whole text) and `"#content"`
//! (the parts in order). Server results use it; `fn:serialize` does not.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod adaptive;
mod canonical;
mod direct;
mod events;
mod json;
mod markup;
mod output;
mod params;

pub use canonical::canonical;
pub use events::{EventWriter, write_events};
pub use params::{
    ElementName, JsonNodes, Method, NormalizationForm, OUTPUT_NAMESPACE, PARAMETER_NAMES, Params,
    URDR_SERIALIZATION_NAMESPACE, is_parameter_document,
};
pub use urdr_xdm::{XdmError, XdmResult};

use urdr_xdm::Sequence;

use crate::markup::Markup;
use crate::output::Out;

/// Serializes a sequence to a string.
///
/// The `encoding` parameter still decides which characters are written
/// as character references; the string itself is not encoded (see
/// [`serialize_to_bytes`]) and has no byte order mark.
///
/// # Errors
/// The serialization errors of Serialization 3.1: `SENR0001` for items the
/// method cannot write (such as a lone attribute with the XML method),
/// `SERE0008` for a character the encoding cannot hold where no reference
/// is possible (not with the adaptive method, which writes a reference
/// there too), `SERE0020` to `SERE0023` for values JSON cannot hold,
/// `SEPM0009` and `SEPM0010` for contradicting parameters, and `SESU0007`
/// and `SESU0013` for an encoding or version Urdr does not support.
pub fn serialize(sequence: &Sequence, params: &Params) -> XdmResult<String> {
    let out = Out::new(params)?;
    write(
        sequence,
        params,
        // The adaptive method recovers from a character its encoding
        // lacks; see `Out::recovering`.
        if matches!(params.method, Method::Adaptive) {
            out.recovering()
        } else {
            out
        },
    )
}

/// Writes `sequence` to `out` with the method of `params`, and gives the
/// text back.
pub(crate) fn write<'p>(
    sequence: &Sequence,
    params: &'p Params,
    mut out: Out<'p>,
) -> XdmResult<String> {
    match params.method {
        Method::Xml | Method::Xhtml | Method::Html => {
            let parts = markup::normalize(sequence, params.item_separator.as_deref())?;
            Markup::new(&mut out, params, params.method).document(&parts, true)?;
        }
        Method::Text => {
            let parts = markup::normalize(sequence, params.item_separator.as_deref())?;
            markup::text(&parts, &mut out)?;
        }
        Method::Json => json::serialize(sequence, params, &mut out)?,
        Method::Adaptive => adaptive::serialize(sequence, params, &mut out)?,
    }
    Ok(out.buf)
}

/// Serializes a sequence and encodes it in the `encoding` parameter's
/// encoding, with a byte order mark when `byte-order-mark` is set.
///
/// # Errors
/// As [`serialize`].
pub fn serialize_to_bytes(sequence: &Sequence, params: &Params) -> XdmResult<Vec<u8>> {
    output::encode(&serialize(sequence, params)?, params)
}
