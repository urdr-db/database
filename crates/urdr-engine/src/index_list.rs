//! Which indexes the collections of a database have, as `ListIndexes`
//! reports them (decision `list-indexes`).

use urdr_index::{KeyField, NameTest, NodeTest, Step, StepAxis};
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
    /// Its declared range indexes, by name.
    pub range: Vec<RangeIndexInfo>,
}

/// A declared range index, in the terms [`Session::create_index`] takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeIndexInfo {
    /// Its name within the collection.
    pub name: String,
    /// The target path, such as `//entry` or `/TEI//Q{http://www.tei-c.org/ns/1.0}date`.
    /// Names in no namespace are written bare, names in a namespace as
    /// `Q{uri}local`, so the text declares the same index again.
    pub target: String,
    /// The key fields, most significant first.
    pub fields: Vec<KeyField>,
}

/// Writes a range index target as a path that `create_index` reads back.
pub(crate) fn target_text(steps: &[Step]) -> String {
    let mut out = String::new();
    for step in steps {
        out.push_str(match step.axis {
            StepAxis::Child => "/",
            StepAxis::Descendant => "//",
        });
        if step.kind == NodeTest::Attribute {
            out.push('@');
        }
        out.push_str(&name_text(&step.name));
    }
    out
}

fn name_text(name: &NameTest) -> String {
    match (&name.uri, &name.local) {
        (None, None) => "*".to_owned(),
        (None, Some(local)) => format!("*:{local}"),
        (Some(uri), None) if uri.is_empty() => "Q{}*".to_owned(),
        (Some(uri), None) => format!("Q{{{uri}}}*"),
        (Some(uri), Some(local)) if uri.is_empty() => local.clone(),
        (Some(uri), Some(local)) => format!("Q{{{uri}}}{local}"),
    }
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
                    let range = ctx
                        .catalog
                        .indexes(&snapshot, &name)
                        .await
                        .map_err(catalog_error)?
                        .into_iter()
                        .map(|i| RangeIndexInfo {
                            name: i.name,
                            target: target_text(&i.def.target),
                            fields: i.def.fields,
                        })
                        .collect();
                    out.push(CollectionIndexes {
                        collection: name,
                        value_index: info.settings.path_index,
                        // A collection whose index was turned off keeps a
                        // mark until the next build drops its entries; it
                        // has no index to wait for.
                        value_index_deferred: info.settings.path_index && info.values_deferred,
                        full_text,
                        range,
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
    /// that index, its full-text indexes with their definitions, and its
    /// range indexes with theirs. Needs `read` on each collection.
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
