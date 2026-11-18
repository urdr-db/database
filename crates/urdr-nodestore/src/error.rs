//! Errors of the node store.

use std::fmt;

use urdr_txn::TxnError;
use urdr_xml_parse::XmlError;

/// What went wrong in the node store.
#[derive(Debug)]
pub enum NodeStoreError {
    /// The transaction layer or the storage below failed.
    Txn(TxnError),
    /// The document is not well-formed XML.
    Xml(XmlError),
    /// The event stream does not form a document.
    BadEvents(String),
    /// Stored data does not have the expected shape.
    Corrupt(String),
}

impl fmt::Display for NodeStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Txn(e) => write!(f, "{e}"),
            Self::Xml(e) => write!(f, "{e}"),
            Self::BadEvents(what) => write!(f, "events do not form a document: {what}"),
            Self::Corrupt(what) => write!(f, "corrupt node store: {what}"),
        }
    }
}

impl std::error::Error for NodeStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Txn(e) => Some(e),
            Self::Xml(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TxnError> for NodeStoreError {
    fn from(e: TxnError) -> Self {
        Self::Txn(e)
    }
}

impl From<XmlError> for NodeStoreError {
    fn from(e: XmlError) -> Self {
        Self::Xml(e)
    }
}

impl From<urdr_storage_api::StorageError> for NodeStoreError {
    fn from(e: urdr_storage_api::StorageError) -> Self {
        Self::Txn(TxnError::Storage(e))
    }
}

/// Results of the node store.
pub type Result<T> = std::result::Result<T, NodeStoreError>;

pub(crate) fn corrupt(what: impl Into<String>) -> NodeStoreError {
    NodeStoreError::Corrupt(what.into())
}
