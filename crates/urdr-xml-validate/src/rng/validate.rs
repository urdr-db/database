//! Validating a document against a compiled schema, by derivatives.
//!
//! Each element is read as its start tag, its attributes, the end of its
//! start tag, its children and its end tag; each step turns the pattern
//! into its derivative. When a step leaves nothing allowed, the error is
//! recorded and validation goes on as if the offending part were absent
//! (an element or attribute not allowed is skipped, missing attributes or
//! content are taken as given), so one run reports every problem.

use std::collections::HashMap;

use urdr_xdm::{NodeHandle, NodeKind};

use super::datatype::Context;
use super::pattern::{Id, NOT_ALLOWED, Patterns, is_whitespace};
use super::{Schema, ValidationError};

/// Validates a document or element node against `schema`.
///
/// # Errors
/// Every place where the document breaks the schema, in document order.
pub fn validate(schema: &Schema, node: &NodeHandle) -> Result<(), Vec<ValidationError>> {
    let mut patterns = schema
        .patterns
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut v = Validator {
        p: &mut patterns,
        errors: Vec::new(),
    };
    let element = match node.kind() {
        NodeKind::Document => {
            let mut els = node.children().filter(|c| c.kind() == NodeKind::Element);
            match (els.next(), els.next()) {
                (Some(e), None) => e,
                _ => {
                    return Err(vec![ValidationError {
                        path: "/".into(),
                        message: "the document has no single element".into(),
                    }]);
                }
            }
        }
        NodeKind::Element => node.clone(),
        _ => {
            return Err(vec![ValidationError {
                path: "/".into(),
                message: "only documents and elements can be validated".into(),
            }]);
        }
    };
    let path = format!("/{}", display_name(&element));
    let after = v.element(schema.start, &element, &path);
    if after != NOT_ALLOWED && !v.p.nullable(after) && v.errors.is_empty() {
        v.error(&path, "the document is incomplete".into());
    }
    if v.errors.is_empty() {
        Ok(())
    } else {
        Err(v.errors)
    }
}

/// The name of a node as written: `prefix:local` or `local`.
fn display_name(node: &NodeHandle) -> String {
    node.name()
        .map(|n| match n.prefix() {
            Some(p) if !p.is_empty() => format!("{p}:{}", n.local_name()),
            _ => n.local_name().to_owned(),
        })
        .unwrap_or_default()
}

/// At most ten names, for messages.
fn list(names: &[String]) -> String {
    const SHOWN: usize = 10;
    if names.len() <= SHOWN {
        names.join(", ")
    } else {
        format!(
            "{} and {} more",
            names[..SHOWN].join(", "),
            names.len() - SHOWN
        )
    }
}

struct Validator<'a> {
    p: &'a mut Patterns,
    errors: Vec<ValidationError>,
}

/// A child of an element as RELAX NG sees it: an element, or the text
/// between elements (comments and processing instructions are ignored and
/// do not split text).
enum Item {
    Element(NodeHandle),
    Text(String),
}

fn items(node: &NodeHandle) -> Vec<Item> {
    let mut out = Vec::new();
    for c in node.children() {
        match c.kind() {
            NodeKind::Element => out.push(Item::Element(c)),
            NodeKind::Text => {
                let s = c.string_value();
                match out.last_mut() {
                    Some(Item::Text(t)) => t.push_str(&s),
                    _ => out.push(Item::Text(s)),
                }
            }
            _ => {}
        }
    }
    out
}

fn context(node: &NodeHandle) -> Context {
    let bindings = node.tree().in_scope_namespaces(node.key());
    let default = bindings
        .iter()
        .find(|(p, _)| p.is_empty())
        .map(|(_, u)| u.to_string())
        .unwrap_or_default();
    Context { bindings, default }
}

impl Validator<'_> {
    fn error(&mut self, path: &str, message: String) {
        self.errors.push(ValidationError {
            path: path.to_owned(),
            message,
        });
    }

    /// The pattern after element `node`, from pattern `p`.
    fn element(&mut self, p: Id, node: &NodeHandle, path: &str) -> Id {
        let name = node.name();
        let (ns, local) = name
            .as_ref()
            .map(|n| (n.namespace().unwrap_or(""), n.local_name()))
            .unwrap_or(("", ""));
        let open = self.p.start_tag_open(p, ns, local);
        if open == NOT_ALLOWED {
            let expected = self.p.expected_elements(p, ns);
            let message = if expected.is_empty() {
                format!("element '{}' is not allowed here", display_name(node))
            } else {
                format!(
                    "element '{}' is not allowed here; expected {}",
                    display_name(node),
                    list(&expected)
                )
            };
            self.error(path, message);
            return p;
        }
        let cx = context(node);
        let mut q = open;
        for a in node.attributes() {
            let Some(n) = a.name() else { continue };
            let value = a.string_value();
            let next =
                self.p
                    .attribute_deriv(q, n.namespace().unwrap_or(""), n.local_name(), &value, &cx);
            if next != NOT_ALLOWED {
                q = next;
                continue;
            }
            let attr_path = format!("{path}/@{n}");
            let any = self
                .p
                .attribute_name_deriv(q, n.namespace().unwrap_or(""), n.local_name());
            if any == NOT_ALLOWED {
                self.error(&attr_path, format!("attribute '{n}' is not allowed here"));
            } else {
                self.error(
                    &attr_path,
                    format!("the value '{value}' of attribute '{n}' is not valid"),
                );
                q = any;
            }
        }
        let closed = self.p.start_tag_close(q);
        q = if closed == NOT_ALLOWED {
            let missing = self.p.expected_attributes(q, "");
            self.error(
                path,
                format!(
                    "element '{}' lacks required attributes: {}",
                    display_name(node),
                    list(&missing)
                ),
            );
            self.p.drop_attributes(q)
        } else {
            closed
        };
        q = self.children(q, node, path, &cx);
        let end = self.p.end_tag(q);
        if end == NOT_ALLOWED {
            let expected = self.p.expected_elements(q, ns);
            let message = if expected.is_empty() {
                format!(
                    "the content of element '{}' is incomplete",
                    display_name(node)
                )
            } else {
                format!(
                    "the content of element '{}' is incomplete; expected {}",
                    display_name(node),
                    list(&expected)
                )
            };
            self.error(path, message);
            self.p.end_tag_anyway(q)
        } else {
            end
        }
    }

    fn children(&mut self, p: Id, node: &NodeHandle, path: &str, cx: &Context) -> Id {
        let items = items(node);
        let has_elements = items.iter().any(|i| matches!(i, Item::Element(_)));
        if !has_elements {
            let text = match items.first() {
                Some(Item::Text(t)) => t.clone(),
                _ => String::new(),
            };
            let d = self.p.text_deriv(p, &text, cx);
            let d = if is_whitespace(&text) {
                self.p.choice(p, d)
            } else {
                d
            };
            if d == NOT_ALLOWED {
                self.text_error(p, path, &text);
                return p;
            }
            return d;
        }
        let mut q = p;
        let mut counts: HashMap<String, usize> = HashMap::new();
        for item in items {
            match item {
                Item::Element(e) => {
                    let n = display_name(&e);
                    let k = counts.entry(n.clone()).or_insert(0);
                    *k += 1;
                    let child_path = format!("{path}/{n}[{k}]");
                    q = self.element(q, &e, &child_path);
                }
                Item::Text(t) if !is_whitespace(&t) => {
                    let d = self.p.text_deriv(q, &t, cx);
                    if d == NOT_ALLOWED {
                        self.text_error(q, path, &t);
                    } else {
                        q = d;
                    }
                }
                Item::Text(_) => {}
            }
        }
        q
    }

    fn text_error(&mut self, _p: Id, path: &str, text: &str) {
        let shown: String = text.trim().chars().take(40).collect();
        self.error(
            path,
            format!("the text '{shown}' is not allowed or not valid here"),
        );
    }
}
