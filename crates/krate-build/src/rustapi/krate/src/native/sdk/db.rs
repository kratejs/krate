//! The SQLite database of the app, which pages use too. The shell runs the
//! statements.
//!
//! Host code that has a database for itself is faster with a crate such as
//! `rusqlite`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::call;
use crate::{Result, Value};

/// What a statement did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    pub rows_affected: u64,
    pub last_insert_id: i64,
}

/// Runs a statement. The parameters are a tuple: `(1, "a")`, or `()`.
pub async fn exec(sql: &str, params: impl Serialize) -> Result<Done> {
    call("krate/db.exec", (sql, params)).await
}

/// The rows of a query, each as a type that has its columns.
pub async fn query<T: DeserializeOwned>(sql: &str, params: impl Serialize) -> Result<Vec<T>> {
    call("krate/db.query", (sql, params)).await
}

/// A statement of a [`transaction`].
#[derive(Debug, Clone, Serialize)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Value>,
}

/// Runs statements together: all of them, or none.
pub async fn transaction(statements: &[Statement]) -> Result<Vec<Done>> {
    call("krate/db.transaction", (statements,)).await
}
