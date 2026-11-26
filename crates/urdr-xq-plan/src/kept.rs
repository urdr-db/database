//! What an evaluator keeps with a declared function.

use std::any::Any;
use std::fmt;
use std::sync::OnceLock;

/// What an evaluator worked out about the body of a
/// [`crate::UserFunction`] the first time it ran it, kept with the plan
/// so that every run of the plan shares it: the evaluator's own form of
/// the body, made once. The plan does not know what it is.
///
/// A copy of a function starts without it, since a rewrite of the plan
/// copies functions and changes their bodies; and it takes no part in
/// comparing two functions.
#[derive(Default)]
pub struct Kept(OnceLock<Box<dyn Any + Send + Sync>>);

impl Kept {
    /// What is kept, made by `make` if nothing is kept yet. `None` if
    /// something of another type is kept: one evaluator keeps one type.
    pub fn get_or_make<T: Any + Send + Sync>(&self, make: impl FnOnce() -> T) -> Option<&T> {
        self.0.get_or_init(|| Box::new(make())).downcast_ref()
    }
}

impl Clone for Kept {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Kept {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.get().is_some() {
            "Kept(..)"
        } else {
            "Kept()"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is kept is made once, a copy starts empty, and two are equal
    /// whatever they keep.
    #[test]
    fn kept_is_made_once_and_not_copied() {
        let kept = Kept::default();
        assert_eq!(kept.get_or_make(|| 1_u32), Some(&1));
        assert_eq!(kept.get_or_make(|| 2_u32), Some(&1));
        assert_eq!(kept.get_or_make(|| "other"), None);
        let copy = kept.clone();
        assert_eq!(copy.get_or_make(|| 3_u32), Some(&3));
        assert_eq!(kept, copy);
    }
}
