//! Which indexes the collections of a database have, as `ListIndexes`
//! reports them (decision `list-indexes`).

use urdr_security::access::Action;

use crate::fulltext::FullTextSpec;
use crate::resources::{Resources, catalog_error, not_found};
use crate::{EngineError, Session, names};

/// The indexes of one collection, as [`Session::indexes`] gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionIndexes {
    /// The collection's path.
    pub collection: String,
    /// Whether the collection indexes element and attribute values
    /// automatically: its `path_index` setting.
    pub value_index: bool,
    /// Whether a bulk import turned the value index off until it is built
    /// again (decision `bulk-import`).
    pub value_index_deferred: bool,
    /// Its full-text indexes, by name, each with the spec that declares it.
    pub full_text: Vec<(String, FullTextSpec)>,
}

impl Resources {
    pub(crate) fn indexes(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<Vec<CollectionIndexes>, EngineError> {
        names::database(database)?;
        let wanted: Option<Vec<String>> = if collection.is_empty() {
            None
        } else {
            names::path("collection", collection)?;
            self.check(
                user,
                &Action::Read {
                    database,
                    collection,
                },
            )?;
            Some(vec![collection.to_owned()])
        };
        // Every collection the user may read; `collections` answers
        // `urdr:PERM0001` for a database they can see nothing of.
        let names = match wanted {
            Some(one) => one,
            None => self.collections(user, database)?,
        };
        let single = !collection.is_empty();
        self.call(database, move |ctx| {
            Box::pin(async move {
                let snapshot = ctx.db.snapshot();
                let mut out = Vec::with_capacity(names.len());
                for name in names {
                    let found = ctx.catalog.collection(&snapshot, &name).await;
                    let Some(info) = found.map_err(catalog_error)? else {
                        if single {
                            return Err(not_found("collection", &name));
                        }
                        // Dropped since it was listed.
                        continue;
                    };
                    let full_text = ctx
                        .catalog
                        .fulltext_indexes(&snapshot, &name)
                        .await
                        .map_err(catalog_error)?
                        .into_iter()
                        .map(|f| (f.name, FullTextSpec::from_def(&f.def)))
                        .collect();
                    out.push(CollectionIndexes {
                        collection: name,
                        value_index: info.settings.path_index,
                        value_index_deferred: info.values_deferred,
                        full_text,
                    });
                }
                Ok(out)
            })
        })
    }
}

impl Session {
    /// The indexes of `collection` in `database`, or of every collection
    /// in it this user may read when `collection` is empty, in path
    /// order: whether each indexes values, whether a bulk import deferred
    /// that index, and its full-text indexes with their definitions.
    /// Range indexes are not listed. Needs `read` on each collection.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `read` on `collection`, or, for the whole
    /// database, as [`collections`](Self::collections) gives it;
    /// `urdr:RES0001` if the database or the collection does not exist;
    /// `urdr:STOR0001` if the storage failed.
    pub fn indexes(
        &self,
        database: &str,
        collection: &str,
    ) -> Result<Vec<CollectionIndexes>, EngineError> {
        self.engine
            .resources
            .indexes(&self.user, database, collection.trim_matches('/'))
    }
}
