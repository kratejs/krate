//! `krate mcp` (Go: internal/mcp): an MCP server over stdio, one JSON-RPC
//! 2.0 message per line.
//!
//! The protocol surface matches Go's: initialize (protocol version
//! negotiation), ping, tools/list and tools/call, resources/list,
//! resources/templates/list, prompts/list, completions/complete and the
//! notifications. The tool, resource and prompt catalog is the one Go's
//! server advertises (`catalog.json`), so clients see the same list. The
//! tools ported so far are answered with Go's result shapes; the others
//! return a tool error that names them (see `tools::PORTED`).

mod files;
pub mod install;
mod pages;
mod policy;
mod service;
mod tools;
mod tx;

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

pub use service::Options;

const CATALOG: &str = include_str!("catalog.json");

/// Protocol revisions, oldest first.
const VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// The MCP server of one project.
pub struct Server {
    pub root: PathBuf,
    catalog: Value,
    service: service::Service,
}

/// A JSON-RPC error.
#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        RpcError {
            code,
            message: message.into(),
        }
    }
}

fn negotiate(v: &str) -> &'static str {
    VERSIONS
        .iter()
        .find(|x| **x == v)
        .copied()
        .unwrap_or(VERSIONS[VERSIONS.len() - 1])
}

impl Server {
    /// A server for `root`, loading its config the way `krate mcp` does.
    pub fn new(root: PathBuf) -> Server {
        let dir = root.to_string_lossy().into_owned();
        let load = move || {
            krate_config::cli::load_command(&krate_config::cli::Invocation::from_process(vec![
                "mcp".into(),
                dir.clone(),
            ]))
            .map(|l| l.config)
        };
        let config = load().ok();
        Server::with_options(Options {
            root,
            config,
            reload: Some(Box::new(load)),
            ..Default::default()
        })
    }

    pub fn with_options(opts: Options) -> Server {
        let catalog: Value = serde_json::from_str(CATALOG).unwrap_or_else(|_| json!({}));
        Server {
            root: opts.root.clone(),
            service: service::Service::new(opts),
            catalog,
        }
    }

    /// Serves until stdin closes.
    pub fn serve_stdio(&mut self) -> std::io::Result<()> {
        let stdin = std::io::stdin();
        let mut out = std::io::stdout().lock();
        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(resp) = self.handle_line(&line) {
                out.write_all(resp.as_bytes())?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
        }
        Ok(())
    }

    /// Answers one message (None for a notification).
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(error_response(
                    &Value::Null,
                    PARSE_ERROR,
                    &format!("parse error: {e}"),
                ));
            }
        };
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let notification = id.is_null();
        let Some(method) = msg.get("method").and_then(|m| m.as_str()) else {
            if notification {
                return None;
            }
            return Some(error_response(&id, INVALID_REQUEST, "invalid request"));
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result: Result<Value, RpcError> = match method {
            "initialize" => Ok(self.initialize(&params)),
            "notifications/initialized" | "initialized" => return None,
            "ping" | "shutdown" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.catalog["tools"] })),
            "tools/call" => self.call_tool(&params),
            "resources/list" => Ok(json!({ "resources": self.catalog["resources"] })),
            "resources/templates/list" => {
                Ok(json!({ "resourceTemplates": self.catalog["resourceTemplates"] }))
            }
            "resources/read" => self.service.read_resource(&params),
            "resources/subscribe" | "resources/unsubscribe" => Ok(json!({})),
            "prompts/list" => Ok(json!({ "prompts": self.catalog["prompts"] })),
            "completions/complete" => {
                Ok(json!({ "completion": { "values": [], "total": 0, "hasMore": false } }))
            }
            "logging/setLevel" => Ok(json!({})),
            _ if notification => return None,
            other => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("method not found: {other}"),
            )),
        };
        if notification {
            return None;
        }
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }).to_string(),
            Err(e) => error_response(&id, e.code, &e.message),
        })
    }

    fn initialize(&self, params: &Value) -> Value {
        let v = params
            .get("protocolVersion")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        json!({
            "protocolVersion": negotiate(v),
            "capabilities": {
                "tools": {},
                "resources": { "subscribe": true },
                "prompts": {},
                "completions": {},
                "logging": {},
            },
            "serverInfo": { "name": "krate", "version": env!("CARGO_PKG_VERSION") },
            "instructions": self.catalog["instructions"],
        })
    }

    fn call_tool(&mut self, params: &Value) -> Result<Value, RpcError> {
        let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let known = self.catalog["tools"]
            .as_array()
            .is_some_and(|t| t.iter().any(|x| x["name"] == name))
            || tools::HIDDEN.contains(&name);
        if !known {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown tool: {name}"),
            ));
        }
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        Ok(self.service.call(name, &args).to_json())
    }
}

fn error_response(id: &Value, code: i64, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}

#[cfg(test)]
mod tests;
