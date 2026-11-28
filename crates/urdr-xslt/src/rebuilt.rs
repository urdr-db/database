//! `xsl:strip-space` for the documents of a host that holds them as
//! trees (decision `strip-space-read-documents`).
//!
//! Whitespace stripping applies to every source document a stylesheet
//! reads, also with `fn:doc`, `document()` and `fn:collection` (XSLT 3.0,
//! section 4.3). A host that parses its documents when they are asked for
//! applies the rules as it parses ([`parse_source`]). A host whose
//! documents are trees already, such as a database, cannot: for it,
//! [`rebuild_documents`] wraps the documents of a transformation so that
//! each one read is built a second time with the rules. A stylesheet
//! that declares no stripping reads the host's trees as they are.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence, TreeId};
use urdr_xml_parse::ParseOptions;
use urdr_xml_serialize::Params;
use urdr_xq_exec::{AvailableDocuments, DynamicError, Interrupt, Reservation, Span};

use crate::Stylesheet;
use crate::space::{SpaceRules, parse_source};
use crate::transform::{PackageDocuments, TransformOptions, forward_files};

/// Makes the documents of `options` follow the whitespace rules of the
/// stylesheet: each document node `fn:doc`, `document()` or
/// `fn:collection` gives is built again without the whitespace text
/// nodes the rules strip, once for each set of rules that reads it, so
/// that one URI still names one node. The code of a used package reads
/// with the rules of its package ([`TransformOptions::package_documents`],
/// set here unless the host gave its own).
///
/// For a host whose [`TransformOptions::documents`] are built without
/// regard for `xsl:strip-space`. Call it once for a transformation, when
/// `options.interrupt` is set: the copies count toward that memory
/// limit. Rules that strip nothing give the host's own trees.
///
/// A copy is made from the document's serialized form, so it keeps what
/// that keeps: the base and document URIs, but no type annotations and
/// nothing a document type declaration added (ID attributes it declared,
/// unparsed entities). A node that is not a document node (a collection
/// may hold others) is given as it is.
pub fn rebuild_documents(stylesheet: &Stylesheet, options: &mut TransformOptions) {
    let Some(inner) = options.documents.take() else {
        return;
    };
    let all = Arc::new(Rebuilder {
        inner,
        interrupt: options.interrupt.clone(),
        xml11: options.xml11,
        sets: Mutex::default(),
    });
    options.documents = Some(all.with_rules(&Arc::new(SpaceRules::of(stylesheet))));
    if options.package_documents.is_none() {
        options.package_documents = Some(all);
    }
}

/// Whitespace rules and the documents built with them.
type DocumentSet = (Arc<SpaceRules>, Arc<dyn AvailableDocuments>);

/// A host's documents for each set of whitespace rules: one
/// [`Rebuilt`] for each, kept for the transformation, since
/// [`PackageDocuments::with_rules`] is asked again for every run of the
/// generated module (the streaming executor makes many).
struct Rebuilder {
    inner: Arc<dyn AvailableDocuments>,
    interrupt: Interrupt,
    xml11: bool,
    sets: Mutex<Vec<DocumentSet>>,
}

impl std::fmt::Debug for Rebuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rebuilder")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

impl PackageDocuments for Rebuilder {
    fn with_rules(&self, rules: &Arc<SpaceRules>) -> Arc<dyn AvailableDocuments> {
        // Rules that strip nothing leave the host's trees as they are.
        if rules.is_empty() {
            return Arc::clone(&self.inner);
        }
        let mut sets = self.sets.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, set)) = sets.iter().find(|(r, _)| r.same_as(rules)) {
            return Arc::clone(set);
        }
        let set: Arc<dyn AvailableDocuments> = Arc::new(Rebuilt {
            inner: Arc::clone(&self.inner),
            rules: Arc::clone(rules),
            interrupt: self.interrupt.clone(),
            xml11: self.xml11,
            built: Mutex::default(),
        });
        sets.push((Arc::clone(rules), Arc::clone(&set)));
        set
    }
}

/// The documents of `inner`, each built again with `rules`.
struct Rebuilt {
    inner: Arc<dyn AvailableDocuments>,
    rules: Arc<SpaceRules>,
    interrupt: Interrupt,
    xml11: bool,
    /// The copy of each tree read so far, with the memory it counts as.
    /// Every thread of a transformation reads them, so a copy is kept
    /// in the form that crosses threads.
    built: Mutex<HashMap<TreeId, (urdr_xdm::SentNode, Reservation)>>,
}

impl std::fmt::Debug for Rebuilt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rebuilt")
            .field("inner", &self.inner)
            .field("rules", &self.rules)
            .finish_non_exhaustive()
    }
}

impl Rebuilt {
    /// The copy of document node `n`; `n` itself if it is another kind
    /// of node.
    fn node(&self, n: NodeHandle) -> Result<NodeHandle, DynamicError> {
        if n.kind() != NodeKind::Document {
            return Ok(n);
        }
        let id = n.tree().tree_id();
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((copy, _)) = built.get(&id) {
            return Ok(copy.to_local());
        }
        let uri = n
            .tree()
            .document_uri(n.key())
            .or_else(|| n.tree().base_uri(n.key()));
        let failed = |why: &str| {
            DynamicError::w3c(
                "FODC0002",
                format!(
                    "cannot build {} with the stylesheet's whitespace rules: {why}",
                    uri.as_deref().unwrap_or("a document")
                ),
                Span::default(),
            )
        };
        let params = Params {
            version: self.xml11.then(|| "1.1".to_owned()),
            ..Params::default()
        };
        let text =
            urdr_xml_serialize::serialize_to_bytes(&Sequence::one(Item::Node(n.clone())), &params)
                .map_err(|e| failed(e.message()))?;
        // The copy weighs about what its text does, and a node record
        // for each tag: an estimate, as for the trees a query builds.
        let held = self
            .interrupt
            .reserve(text.len().saturating_mul(2), Span::default())?;
        let tree = parse_source(
            &text,
            ParseOptions {
                base_uri: uri.as_deref(),
                xml11: self.xml11,
                ..ParseOptions::default()
            },
            &self.rules,
        )
        .map_err(|e| failed(e.message()))?;
        let copy = tree.root_handle();
        built.insert(id, (copy.to_sent(), held));
        Ok(copy)
    }
}

impl AvailableDocuments for Rebuilt {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        self.node(self.inner.doc(uri)?)
    }

    /// The copy of a document the host has at hand, if the copy was
    /// built before: building one reserves memory and is left to a call
    /// in turn.
    fn doc_at_hand(&self, uri: &str) -> Option<NodeHandle> {
        let n = self.inner.doc_at_hand(uri)?;
        if n.kind() != NodeKind::Document {
            return Some(n);
        }
        let built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        built
            .get(&n.tree().tree_id())
            .map(|(copy, _)| copy.to_local())
    }

    fn doc_available(&self, uri: &str) -> bool {
        self.inner.doc_available(uri)
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        self.inner
            .collection(uri)?
            .into_iter()
            .map(|n| self.node(n))
            .collect()
    }

    fn collection_items(&self, uri: Option<&str>) -> Result<Vec<Item>, DynamicError> {
        self.inner
            .collection_items(uri)?
            .into_iter()
            .map(|i| match i {
                Item::Node(n) => self.node(n).map(Item::Node),
                other => Ok(other),
            })
            .collect()
    }

    /// A copy stands for each document, so there are as many as the
    /// host counts, and a host that can count them may not have read
    /// them.
    fn collection_count(&self, uri: Option<&str>) -> Option<Result<usize, DynamicError>> {
        self.inner.collection_count(uri)
    }

    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        self.inner.uri_collection(uri)
    }

    fn unparsed_text(&self, uri: &str, encoding: Option<&str>) -> Result<String, DynamicError> {
        self.inner.unparsed_text(uri, encoding)
    }

    fn resource_bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        self.inner.resource_bytes(uri)
    }

    forward_files!();
}
