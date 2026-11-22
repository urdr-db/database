//! Transactions across HTTP requests (spec/protocol §4e, work package
//! U-06): `POST /v1/databases/{database}/transactions` begins one and
//! answers with its id; requests that carry the id in the
//! `Urdr-Transaction` header are its steps; `POST
//! /v1/transactions/{id}/commit` commits it and `DELETE
//! /v1/transactions/{id}` rolls it back.
//!
//! HTTP has no connection to tie a transaction to, so it lives until it is
//! committed or rolled back, or until it was idle for the engine's
//! transaction timeout. Its id is a random secret that only its user can
//! use: to anyone else it does not exist.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use urdr_engine::{EngineError, ErrorCode, Transaction};

use crate::auth::Caller;
use crate::error::ApiError;
use crate::format::{Format, escape};
use crate::{Api, answer, blocking};

/// The request header that makes a request a step of a transaction.
pub const TRANSACTION_HEADER: &str = "urdr-transaction";

/// Most transactions one user may hold open at once. Beginning another
/// fails with `429` until one ends.
pub const MAX_TRANSACTIONS_PER_USER: usize = 16;

/// An open transaction.
pub(crate) struct Open {
    user: String,
    database: String,
    /// Empty once committed or rolled back. Steps take turns on it.
    txn: Mutex<Option<Transaction>>,
    touched: Mutex<Instant>,
}

impl Open {
    /// Runs `step` with the transaction, one step at a time.
    pub(crate) fn run<T>(
        &self,
        id: &str,
        step: impl FnOnce(&Transaction) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let guard = lock(&self.txn);
        *lock(&self.touched) = Instant::now();
        step(guard.as_ref().ok_or_else(|| not_open(id))?)
    }
}

/// The open transactions, by id.
#[derive(Default)]
pub(crate) struct Txns {
    map: Mutex<HashMap<String, Arc<Open>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is one insert, remove or assignment.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn not_open(id: &str) -> EngineError {
    EngineError::new(
        ErrorCode::TXN0003,
        format!(
            "transaction {id:?} is not open: it was committed or rolled back, it was idle \
             for too long, or it is not yours"
        ),
    )
}

impl Txns {
    /// The transaction a request is a step of: `None` without the
    /// header; `urdr:TXN0003` if the caller has no such open
    /// transaction; `urdr:TXN0002` if the step names another database.
    pub(crate) fn step(
        &self,
        user: &str,
        headers: &HeaderMap,
        database: Option<&str>,
    ) -> Result<Option<(String, Arc<Open>)>, ApiError> {
        let Some(value) = headers.get(TRANSACTION_HEADER) else {
            return Ok(None);
        };
        let id = value
            .to_str()
            .map_err(|_| ApiError::bad_request("Urdr-Transaction is not ASCII"))?
            .trim()
            .to_owned();
        let open = lock(&self.map)
            .get(&id)
            .filter(|o| o.user == user)
            .cloned()
            .ok_or_else(|| not_open(&id))?;
        if let Some(db) = database
            && db != open.database
        {
            return Err(EngineError::new(
                ErrorCode::TXN0002,
                format!(
                    "the transaction is on database {:?}, not {db:?}",
                    open.database
                ),
            )
            .into());
        }
        Ok(Some((id, open)))
    }

    /// Forgets transactions idle for longer than `idle`; returns them,
    /// to be dropped (which rolls them back) off the async threads.
    fn expired(&self, idle: std::time::Duration) -> Vec<Arc<Open>> {
        let mut map = lock(&self.map);
        let old: Vec<String> = map
            .iter()
            .filter(|(_, o)| lock(&o.touched).elapsed() >= idle)
            .map(|(id, _)| id.clone())
            .collect();
        old.iter().filter_map(|id| map.remove(id)).collect()
    }
}

/// `POST /v1/databases/{database}/transactions`: begins a transaction.
/// Answers `201` with its id, as `{"id": "…"}` or
/// `<transaction id="…"/>`.
pub(crate) async fn begin(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Path(database): Path<String>,
) -> Result<Response, ApiError> {
    let format = Format::from_headers(&headers)?;
    let expired = api.txns.expired(api.engine.transaction_timeout());
    let held = lock(&api.txns.map)
        .values()
        .filter(|o| o.user == caller.user)
        .count();
    if held >= MAX_TRANSACTIONS_PER_USER {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "urdr:HTTP0010",
            format!("{held} transactions are open already; commit or roll one back first"),
        ));
    }
    let session = api.engine.session(&caller.user);
    let db = database.clone();
    let txn = blocking(move || {
        drop(expired);
        session.begin(&db)
    })
    .await?;
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| ApiError::internal("no random transaction id"))?;
    let id = URL_SAFE_NO_PAD.encode(raw);
    let open = Arc::new(Open {
        user: caller.user,
        database,
        txn: Mutex::new(Some(txn)),
        touched: Mutex::new(Instant::now()),
    });
    lock(&api.txns.map).insert(id.clone(), open);
    let json = serde_json::json!({ "id": id }).to_string();
    let xml = format!("<transaction id=\"{}\"/>", escape(&id));
    Ok((StatusCode::CREATED, answer(format, json, xml)).into_response())
}

/// `POST /v1/transactions/{id}/commit`: commits; `204`.
pub(crate) async fn commit(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let open = take(&api, &caller.user, &id).ok_or_else(|| ApiError::from(not_open(&id)))?;
    blocking(move || {
        let txn = lock(&open.txn).take().ok_or_else(|| not_open(&id))?;
        txn.commit()
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/transactions/{id}`: rolls back; `204`, also when there is
/// nothing to roll back any more.
pub(crate) async fn rollback(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if let Some(open) = take(&api, &caller.user, &id) {
        blocking(
            move || match lock(&open.txn).take().map(Transaction::rollback) {
                Some(Err(e)) if e.code != ErrorCode::TXN0003 => Err(e),
                _ => Ok(()),
            },
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Removes the caller's transaction `id` from the table.
fn take(api: &Api, user: &str, id: &str) -> Option<Arc<Open>> {
    let mut map = lock(&api.txns.map);
    if map.get(id).is_some_and(|o| o.user == user) {
        map.remove(id)
    } else {
        None
    }
}
