//! Compiled query plans, known by their text, so that a query sent again
//! is not parsed, analysed and planned again.
//!
//! A short lookup through the server spends about a tenth of its time
//! compiling, and applications send the same few queries over and over,
//! with different external variables. Only a plan that depends on nothing
//! but the query's text, language and declared variables is kept: one
//! that imports a library module or a schema depends on stored modules
//! and schemas, and on what the user may read of them, so it is compiled
//! each time.

use std::collections::HashMap;
use std::sync::Mutex;

use urdr_xq_analyze::OutputDeclarations;
use urdr_xq_plan::Op;
use urdr_xq_syntax::Language;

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

/// The plans compiled so far.
#[derive(Debug, Default)]
pub(crate) struct PlanCache {
    plans: Mutex<HashMap<PlanKey, (Op, OutputDeclarations)>>,
}

impl PlanCache {
    /// A copy of the plan compiled for `key`, if there is one.
    pub(crate) fn get(&self, key: &PlanKey) -> Option<(Op, OutputDeclarations)> {
        self.lock().get(key).cloned()
    }

    /// Keeps `plan` for `key`.
    pub(crate) fn put(&self, key: PlanKey, plan: (Op, OutputDeclarations)) {
        let mut plans = self.lock();
        if plans.len() >= PLANS {
            plans.clear();
        }
        plans.insert(key, plan);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PlanKey, (Op, OutputDeclarations)>> {
        // A poisoned lock only means another thread panicked while holding
        // it; the map is still whole.
        self.plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
