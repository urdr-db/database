//! `fn:analyze-string` (Functions and Operators 3.1, section 5.6.6): the
//! input split into the parts a regular expression matches and the parts
//! between, as an XML tree.
//!
//! `analyze-string("2026-11-21", "(\d+)-(\d+)")` gives
//!
//! ```xml
//! <analyze-string-result xmlns="http://www.w3.org/2005/xpath-functions">
//!   <match><group nr="1">2026</group>-<group nr="2">11</group></match>
//!   <non-match>-21</non-match>
//! </analyze-string-result>
//! ```
//!
//! (without the indentation). Groups nest as their parentheses do in the
//! pattern; a group that took no part in a match has no element.

use std::sync::Arc;

use urdr_xdm::{Item, QName, Sequence, XdmError, XdmResult};
use urdr_xml_parse::TreeBuilder;
use urdr_xsd_regex::{Match, Regex};

use super::{FN_NAMESPACE, required_string, string_or_empty};

pub(super) fn analyze_string(args: &[Sequence]) -> XdmResult<Sequence> {
    analyze(args, false)
}

/// `urdr:analyze-string($input, $pattern, $flags)`: `fn:analyze-string`
/// with zero-length matches allowed, as in XPath 4.0 and XSLT 3.0's
/// `xsl:analyze-string` (decision `analyze-string-zero-length`). A
/// zero-length match is an empty `fn:match` element; one that would start
/// where the previous match ended is not reported.
pub(super) fn analyze_string_zero_length(args: &[Sequence]) -> XdmResult<Sequence> {
    analyze(args, true)
}

fn analyze(args: &[Sequence], zero_length: bool) -> XdmResult<Sequence> {
    let input = string_or_empty(&args[0])?;
    let pattern = required_string(&args[1])?;
    let flags = match args.get(2) {
        Some(f) => required_string(f)?,
        None => Arc::from(""),
    };
    let re = super::strings::compiled(&pattern, &flags)
        .map_err(|e| XdmError::new(e.code(), e.message()))?;
    if !zero_length
        && re
            .is_match("")
            .map_err(|e| XdmError::new(e.code(), e.message()))?
    {
        return Err(XdmError::new(
            "FORX0003",
            "the regular expression matches the empty string",
        ));
    }
    let matches = re
        .matches(&input)
        .map_err(|e| XdmError::new(e.code(), e.message()))?;
    let mut w = Writer {
        tree: TreeBuilder::fragment(),
        input: &input,
        re: &re,
    };
    w.start("analyze-string-result", true)?;
    let mut last = 0;
    let mut previous: Option<usize> = None;
    for m in &matches {
        let Some((start, end)) = m.groups.first().copied().flatten() else {
            continue;
        };
        if start == end && previous == Some(start) {
            continue;
        }
        previous = Some(end);
        if start > last {
            w.start("non-match", false)?;
            w.text(last, start);
            w.end()?;
        }
        w.start("match", false)?;
        w.groups(m, 0, start, end)?;
        w.end()?;
        last = end;
    }
    if last < input.len() {
        w.start("non-match", false)?;
        w.text(last, input.len());
        w.end()?;
    }
    w.end()?;
    let tree = w.tree.finish().map_err(|e| build_error(&e))?;
    Ok(Sequence::one(Item::Node(tree.root_handle())))
}

struct Writer<'a> {
    tree: TreeBuilder,
    input: &'a str,
    re: &'a Regex,
}

impl Writer<'_> {
    fn start(&mut self, local: &str, root: bool) -> XdmResult<()> {
        let namespaces = if root {
            vec![(Arc::from(""), Arc::from(FN_NAMESPACE))]
        } else {
            Vec::new()
        };
        self.tree
            .start_element(QName::new(Some(FN_NAMESPACE), None, local), namespaces)
            .map_err(|e| build_error(&e))
    }

    fn end(&mut self) -> XdmResult<()> {
        self.tree.end().map_err(|e| build_error(&e))
    }

    fn text(&mut self, from: usize, to: usize) {
        if from < to {
            self.tree.text(&self.input[from..to]);
        }
    }

    /// Writes `from..to` of a match, with the groups whose parent is
    /// `parent` as `fn:group` elements, each holding its own groups.
    fn groups(&mut self, m: &Match, parent: usize, from: usize, to: usize) -> XdmResult<()> {
        let mut at = from;
        for (nr, range) in m.groups.iter().enumerate().skip(1) {
            if self.re.parent_group(nr) != Some(parent) {
                continue;
            }
            let Some((start, end)) = *range else {
                continue;
            };
            // A group repeated by a quantifier reports its last iteration,
            // which lies after the text already written.
            if start < at || end > to {
                continue;
            }
            self.text(at, start);
            self.start("group", false)?;
            self.tree
                .attribute(QName::local("nr"), &nr.to_string())
                .map_err(|e| build_error(&e))?;
            self.groups(m, nr, start, end)?;
            self.end()?;
            at = end;
        }
        self.text(at, to);
        Ok(())
    }
}

fn build_error(e: &urdr_xml_parse::XmlError) -> XdmError {
    XdmError::new("FOER0000", format!("cannot build the result: {e}"))
}
