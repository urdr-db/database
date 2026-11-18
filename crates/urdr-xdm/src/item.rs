//! Items: the members of sequences.

use crate::array::XdmArray;
use crate::atomic::AtomicValue;
use crate::function::FunctionItem;
use crate::map::XdmMap;
use crate::node::NodeHandle;

/// An XDM item.
///
/// XDM treats maps and arrays as kinds of function item; they get their own
/// variants here because the runtime handles them very differently.
///
/// `PartialEq` is representation equality: atomic values by type and value,
/// nodes by identity, function items by identity, maps and arrays by content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// An atomic value.
    Atomic(AtomicValue),
    /// A node.
    Node(NodeHandle),
    /// A function item other than a map or an array.
    Function(FunctionItem),
    /// A map.
    Map(XdmMap),
    /// An array.
    Array(XdmArray),
}

impl Item {
    /// The atomic value, if this item is one.
    pub fn as_atomic(&self) -> Option<&AtomicValue> {
        match self {
            Item::Atomic(a) => Some(a),
            _ => None,
        }
    }

    /// The node, if this item is one.
    pub fn as_node(&self) -> Option<&NodeHandle> {
        match self {
            Item::Node(n) => Some(n),
            _ => None,
        }
    }

    /// Returns `true` for function items, maps and arrays, which XDM all treats as functions.
    pub fn is_function(&self) -> bool {
        matches!(self, Item::Function(_) | Item::Map(_) | Item::Array(_))
    }
}

impl From<AtomicValue> for Item {
    fn from(value: AtomicValue) -> Self {
        Item::Atomic(value)
    }
}

impl From<NodeHandle> for Item {
    fn from(value: NodeHandle) -> Self {
        Item::Node(value)
    }
}

impl From<FunctionItem> for Item {
    fn from(value: FunctionItem) -> Self {
        Item::Function(value)
    }
}

impl From<XdmMap> for Item {
    fn from(value: XdmMap) -> Self {
        Item::Map(value)
    }
}

impl From<XdmArray> for Item {
    fn from(value: XdmArray) -> Self {
        Item::Array(value)
    }
}
