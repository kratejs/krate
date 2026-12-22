//! A key-value store in the app's database. A value is stored as the wire
//! frame it came in, so everything the wire carries survives. The Go SDK reads
//! and writes the same table.

use std::sync::Arc;

use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Frame, Payload};
use rusqlite::{Connection, OptionalExtension};

use super::db::Database;
use super::{Args, blocking, encode};
use crate::registry::Registration;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL) WITHOUT ROWID";
const SET: &str = "INSERT INTO kv(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value";
const KEYS: &str = "SELECT key FROM kv WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key";

fn with<T>(db: &Database, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> HostResult<T> {
    db.with(|c| {
        c.prepare_cached(TABLE)?.execute([])?;
        f(c)
    })
}

fn get(db: &Database, mut args: Args) -> HostResult<Payload> {
    let key: String = args.required("key")?;
    args.done()?;
    let data: Option<Vec<u8>> = with(db, |c| {
        c.prepare_cached("SELECT value FROM kv WHERE key = ?1")?
            .query_row([&key], |r| r.get(0))
            .optional()
    })?;
    match data {
        None => Ok(Payload::null()),
        Some(data) => Frame::parse(data.into()).map(|f| f.payload()).map_err(|e| {
            HostError::internal(format!("kv: the stored value for {key:?} is damaged: {e}"))
        }),
    }
}

fn set(db: &Database, mut args: Args) -> HostResult<Payload> {
    let key: String = args.required("key")?;
    let value = args.value("value")?;
    args.done()?;
    let frame = Payload::from_value(&value)
        .map_err(|e| HostError::bad_args(e.to_string()))?
        .into_frame()
        .encode();
    with(db, |c| c.prepare_cached(SET)?.execute((&key, &frame[..])))?;
    Ok(Payload::null())
}

fn delete(db: &Database, mut args: Args) -> HostResult<Payload> {
    let key: String = args.required("key")?;
    args.done()?;
    with(db, |c| {
        c.prepare_cached("DELETE FROM kv WHERE key = ?1")?
            .execute([&key])
    })?;
    Ok(Payload::null())
}

fn keys(db: &Database, mut args: Args) -> HostResult<Payload> {
    let prefix: String = args.optional("prefix")?.unwrap_or_default();
    args.done()?;
    let list: Vec<String> = with(db, |c| {
        c.prepare_cached(KEYS)?
            .query_map([&prefix], |r| r.get(0))?
            .collect()
    })?;
    encode(&list)
}

pub fn area(db: &Arc<Database>) -> Vec<Registration> {
    let on = |id: &'static str, f: fn(&Database, Args) -> HostResult<Payload>| {
        let db = db.clone();
        blocking(id, move |args| f(&db, args))
    };
    vec![
        on("krate/kv.get", get),
        on("krate/kv.set", set),
        on("krate/kv.delete", delete),
        on("krate/kv.keys", keys),
    ]
}
