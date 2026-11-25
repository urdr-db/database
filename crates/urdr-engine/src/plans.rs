//! Compiled query plans, known by their text, so that a query sent again
//! is not parsed, analysed and planned again.
//!
//! A short lookup through the server spends about a tenth of its time
//! compiling, and applications send the same few queries over and over,
//! with different external variables. A plan is kept when it depends on
//! nothing but the query's text, language and declared variables, or also
//! on the library modules it imports (decision `module-imports`): then it
//! remembers each module's path and stamp ([`ModulePrint`]), and, if a
//! relative location was resolved against the context document, that
//! document's path. Before such a plan is used again, each module is
//! stamped again as the caller may see it; a module stored again, moved,
//! deleted or no longer readable, or another context document, means the
//! query is compiled again. A plan that imports a schema is compiled each
//! time; its schemas are kept in [`crate::schema_cache`].

use std::collections::HashMap;
use std::sync::Mutex;

use urdr_xq_analyze::OutputDeclarations;
use urdr_xq_plan::Op;
use urdr_xq_syntax::Language;

use crate::query_modules::ModulePrint;

/// Most plans kept; the cache starts again empty when it is full.
const PLANS: usize = 512;

/// Longest query text whose plan is kept, in bytes: a generated query
/// with a large literal is unlikely to come again.
const MAX_QUERY: usize = 16 * 1024;

/// What a plan is compiled from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct PlanKey {
    query: String,
    language: Language,
    /// The variables the host declares (XPath only), sorted.
    variables: Vec<(String, String)>,
}

impl PlanKey {
    /// The key of a query, or `None` if its plan is not kept.
    pub(crate) fn new(
        query: &str,
        language: Language,
        mut variables: Vec<(String, String)>,
    ) -> Option<Self> {
        if query.len() > MAX_QUERY {
            return None;
        }
        variables.sort();
        Some(Self {
            query: query.to_owned(),
            language,
            variables,
        })
    }
}

/// A compiled plan and what it was compiled from besides its text.
#[derive(Debug, Clone)]
pub(crate) struct Planned {
    /// The plan and the serialization parameters the query declares.
    pub(crate) plan: (Op, OutputDeclarations),
    /// The library modules it imports, with their stamps then.
    pub(crate) modules: Vec<ModulePrint>,
    /// The context document's path, if a module location was resolved
    /// against it.
    pub(crate) context: Option<String>,
}

/// The plans compiled so far.
#[derive(Debug, Default)]
pub(crate) struct PlanCache {
    plans: Mutex<HashMap<PlanKey, Planned>>,
}

impl PlanCache {
    /// A copy of the plan compiled for `key`, if there is one. The caller
    /// checks its modules ([`ModulePrint::holds`]) and context before
    /// using it.
    pub(crate) fn get(&self, key: &PlanKey) -> Option<Planned> {
        self.lock().get(key).cloned()
    }

    /// Keeps `plan` for `key`, in place of what was kept for it before.
    pub(crate) fn put(&self, key: PlanKey, plan: Planned) {
        let mut plans = self.lock();
        if plans.len() >= PLANS {
            plans.clear();
        }
        plans.insert(key, plan);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PlanKey, Planned>> {
        // A poisoned lock only means another thread panicked while holding
        // it; the map is still whole.
        self.plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
