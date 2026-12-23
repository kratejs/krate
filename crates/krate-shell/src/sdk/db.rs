//! The app's SQLite database, `app.db` in its data directory. A Go host child
//! opens the same file, so it is in WAL mode with a busy timeout.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use krate_native_proto::HostError;
use krate_native_proto::error::HostResult;
use krate_native_proto::wire::{Payload, Value};
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::limits::Limit;
use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Batch, Connection, ErrorCode, ToSql, TransactionBehavior};
use serde::Serialize;

use super::dirs::{AppDirs, ensure_private};
use super::{Args, blocking, encode};
use crate::registry::Registration;

pub const FILE: &str = "app.db";
const BUSY: Duration = Duration::from_secs(5);

/// Opened by the first statement.
pub struct Database {
    path: PathBuf,
    connection: Mutex<Option<Connection>>,
}

/// A parameter of a statement.
struct Param(Value);

impl ToSql for Param {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match &self.0 {
            Value::Bool(b) => i64::from(*b).into(),
            Value::Int(i) => (*i).into(),
            Value::Float(f) => (*f).into(),
            Value::String(s) => ToSqlOutput::Borrowed(s.as_str().into()),
            Value::Bytes(b) => ToSqlOutput::Borrowed(ValueRef::Blob(b)),
            Value::Date(d) => d.to_string().into(),
            // params() lets nothing else through.
            _ => ToSqlOutput::Borrowed(ValueRef::Null),
        })
    }
}

fn params(v: Value) -> Result<Vec<Param>, String> {
    let items = match v {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) => items,
        other => return Err(format!("expected an array, found {}", other.kind())),
    };
    for v in &items {
        if matches!(
            v,
            Value::Array(_) | Value::Object(_) | Value::Map(_) | Value::Set(_) | Value::UInt(_)
        ) {
            return Err(format!(
                "expected null, boolean, number, string or bytes, found {}",
                v.kind()
            ));
        }
    }
    Ok(items.into_iter().map(Param).collect())
}

fn sql_error(e: &rusqlite::Error) -> HostError {
    let code = match e.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "busy",
        Some(ErrorCode::ConstraintViolation) => "constraint",
        _ => "sql_error",
    };
    HostError::new(code, e.to_string())
}

/// Refuses statements that open or write other files. SQLite itself refuses
/// them too, see [`open`]; this says so before anything ran.
pub fn check_sql(sql: &str) -> HostResult<()> {
    for word in first_words(sql) {
        let word = word.to_ascii_uppercase();
        if ["ATTACH", "DETACH", "VACUUM"].contains(&word.as_str()) {
            return Err(HostError::new(
                "forbidden_sql",
                format!("{word} is not allowed from the UI"),
            ));
        }
    }
    Ok(())
}

/// The first word of every statement, without looking into comments and
/// quotes.
fn first_words(sql: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = sql;
    let mut start = true;
    let after = |s: &'_ str, end: &str| s.find(end).map_or(s.len(), |i| i + end.len());
    while let Some(c) = rest.chars().next() {
        let len = if rest.starts_with("--") {
            after(rest, "\n")
        } else if rest.starts_with("/*") {
            2 + after(&rest[2..], "*/")
        } else if c.is_ascii_whitespace() || c == '\x0b' {
            1
        } else if c == ';' {
            start = true;
            1
        } else {
            let word = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if start && word > 0 {
                out.push(&rest[..word]);
            }
            start = false;
            match c {
                // A doubled quote reads as two strings, which is as good.
                '\'' | '"' | '`' => 1 + after(&rest[1..], &c.to_string()),
                '[' => after(rest, "]"),
                _ => word.max(c.len_utf8()),
            }
        };
        rest = &rest[len..];
    }
    out
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open(path)?;
    c.busy_timeout(BUSY)?;
    c.pragma_update(None, "journal_mode", "WAL")?;
    c.pragma_update(None, "synchronous", "NORMAL")?;
    c.pragma_update(None, "foreign_keys", true)?;
    // No second file: neither ATTACH nor VACUUM INTO works.
    c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    Ok(c)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    pub rows_affected: u64,
    pub last_insert_id: i64,
}

type Row = Vec<(String, Value)>;

/// Runs every statement of `sql`. The parameters go to the statements in
/// order. Returns the rows of the last one.
fn run(c: &Connection, sql: &str, params: &[Param]) -> rusqlite::Result<(Done, Vec<Row>)> {
    let before = c.total_changes();
    let mut batch = Batch::new(c, sql);
    let (mut used, mut rows) = (0, Vec::new());
    while let Some(mut statement) = batch.next()? {
        rows.clear();
        let n = statement.parameter_count();
        for i in 0..n {
            let p = params
                .get(used + i)
                .ok_or(rusqlite::Error::InvalidParameterCount(
                    params.len(),
                    used + n,
                ))?;
            statement.raw_bind_parameter(i + 1, p)?;
        }
        used += n;
        let names: Vec<String> = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut found = statement.raw_query();
        while let Some(row) = found.next()? {
            let values = names.iter().enumerate().map(|(i, name)| {
                let v = match row.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(i) => Value::Int(i),
                    ValueRef::Real(f) if f.is_finite() => Value::Float(f),
                    ValueRef::Real(_) => Value::Null,
                    ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                    ValueRef::Blob(b) => Value::Bytes(Bytes::copy_from_slice(b)),
                };
                Ok((name.clone(), v))
            });
            rows.push(values.collect::<rusqlite::Result<Row>>()?);
        }
    }
    if used < params.len() {
        return Err(rusqlite::Error::InvalidParameterCount(params.len(), used));
    }
    let done = Done {
        rows_affected: c.total_changes() - before,
        last_insert_id: c.last_insert_rowid(),
    };
    Ok((done, rows))
}

impl Database {
    pub fn new(path: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            path: path.into(),
            connection: Mutex::default(),
        })
    }

    pub fn of_app(dirs: &AppDirs) -> Arc<Self> {
        Self::new(dirs.data.join(FILE))
    }

    /// Runs `f` with the connection. Blocks.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> HostResult<T> {
        let mut slot = self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            if let Some(dir) = self.path.parent() {
                ensure_private(&dir.to_path_buf())?;
            }
            *slot = Some(open(&self.path).map_err(|e| sql_error(&e))?);
        }
        let c = slot
            .as_mut()
            .ok_or_else(|| HostError::internal("no database"))?;
        f(c).map_err(|e| sql_error(&e))
    }

    fn statement(&self, mut args: Args) -> HostResult<(Done, Vec<Row>)> {
        let sql: String = args.required("sql")?;
        let given = args.optional::<Raw>("params")?.map_or(Value::Null, |r| r.0);
        args.done()?;
        let given = params(given).map_err(HostError::bad_args)?;
        check_sql(&sql)?;
        self.with(|c| run(c, &sql, &given))
    }

    fn transaction(&self, mut args: Args) -> HostResult<Vec<Done>> {
        let Value::Array(list) = args.value("statements")? else {
            return Err(HostError::bad_args("statements must be an array"));
        };
        args.done()?;
        let mut statements = Vec::new();
        for s in list {
            let sql = s
                .get("sql")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            check_sql(&sql)?;
            let given = s.get("params").cloned().unwrap_or(Value::Null);
            statements.push((sql, params(given).map_err(HostError::bad_args)?));
        }
        let mut failed = None;
        let done = self.with(|c| {
            // Dropped without a commit, it rolls back.
            let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut out = Vec::new();
            for (i, (sql, given)) in statements.iter().enumerate() {
                out.push(run(&tx, sql, given).inspect_err(|_| failed = Some(i))?.0);
            }
            tx.commit()?;
            Ok(out)
        });
        done.map_err(|mut e| {
            if let Some(i) = failed {
                e.message = format!("statement {i}: {}", e.message);
            }
            e
        })
    }
}

/// Keeps a value as it came, blobs included.
struct Raw(Value);

impl<'de> serde::Deserialize<'de> for Raw {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Value;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of values")
            }
            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E>(self, b: bool) -> Result<Value, E> {
                Ok(Value::Bool(b))
            }
            fn visit_i64<E>(self, i: i64) -> Result<Value, E> {
                Ok(Value::Int(i))
            }
            fn visit_f64<E>(self, f: f64) -> Result<Value, E> {
                Ok(Value::Float(f))
            }
            fn visit_str<E>(self, s: &str) -> Result<Value, E> {
                Ok(Value::String(s.into()))
            }
            fn visit_byte_buf<E>(self, b: Vec<u8>) -> Result<Value, E> {
                Ok(Value::Bytes(b.into()))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
                let mut out = Vec::new();
                while let Some(Raw(v)) = a.next_element()? {
                    out.push(v);
                }
                Ok(Value::Array(out))
            }
        }
        d.deserialize_any(V).map(Raw)
    }
}

pub fn area(db: &Arc<Database>) -> Vec<Registration> {
    let on = |id: &'static str, f: fn(&Database, Args) -> HostResult<Payload>| {
        let db = db.clone();
        blocking(id, move |args| f(&db, args))
    };
    vec![
        on("krate/db.exec", |db, args| encode(&db.statement(args)?.0)),
        on("krate/db.query", |db, args| {
            let rows = db.statement(args)?.1;
            let rows = rows.into_iter().map(Value::Object).collect();
            Payload::from_value(&Value::Array(rows)).map_err(HostError::internal)
        }),
        on("krate/db.transaction", |db, args| {
            encode(&db.transaction(args)?)
        }),
    ]
}
