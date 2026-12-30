//! `krate mcp` (Go: internal/mcp): an MCP server over stdio (one JSON-RPC
//! 2.0 message per line) or HTTP.
//!
//! The protocol surface matches Go's: initialize (protocol version
//! negotiation), ping, tools/list and tools/call, resources (list, read,
//! templates, subscribe), prompts (list, get), completions/complete and the
//! notifications. The tool, resource and prompt definitions are Go's
//! (`catalog.json`, dumped from Go's registration); which tools are listed
//! follows the tool profile and the enabled tasks, as in Go.

mod actions;
mod analysis;
mod audit;
mod browser;
mod content;
mod devtools;
mod diag;
mod docfind;
mod docs;
mod files;
mod graph;
mod history;
mod htmlinfo;
pub mod http;
pub mod install;
mod middleware;
mod pages;
mod pagetools;
mod policy;
mod project;
mod projtools;
mod quality;
mod resources;
mod service;
mod symbols;
mod tools;
mod tx;
pub mod verify;

use std::collections::{BTreeMap, HashSet};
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
const INTERNAL_ERROR: i64 = -32603;

type Cancellation = std::sync::Arc<std::sync::atomic::AtomicBool>;

/// The transport reads cancellation while the session is busy in Playwright.
/// A queued call owns its flag. Completed IDs cannot cancel later calls.
#[derive(Clone, Default)]
struct PendingChecks(
    std::sync::Arc<
        std::sync::Mutex<BTreeMap<String, std::sync::Weak<std::sync::atomic::AtomicBool>>>,
    >,
);
impl PendingChecks {
    fn observe(&self, msg: &Value) -> Option<Cancellation> {
        if msg["method"] == "notifications/cancelled" {
            let key = msg["params"]["requestId"].to_string();
            if let Some(flag) = self.0.lock().unwrap().get(&key).and_then(|w| w.upgrade()) {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if msg["method"] != "tools/call"
            || !matches!(
                msg["params"]["name"].as_str(),
                Some("verify_layout" | "verify_recheck" | "page_vision")
            )
        {
            return None;
        }
        let flag = Cancellation::default();
        let mut pending = self.0.lock().unwrap();
        pending.retain(|_, f| f.strong_count() > 0);
        pending.insert(msg["id"].to_string(), std::sync::Arc::downgrade(&flag));
        Some(flag)
    }
}

/// The MCP server of one project.
pub struct Server {
    pub root: PathBuf,
    catalog: Value,
    service: service::Service,
    hidden: HashSet<String>,
    instructions: String,
    subscriptions: HashSet<String>,
    /// Frames (notifications) written before the next response.
    pending: Vec<String>,
    /// Stateless HTTP calls carry no notifications.
    pub suppress_notifications: bool,
    client: String,
    remote: bool,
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

/// Go's negotiateVersion: the highest supported version at or below the
/// requested one; the newest for a blank request.
fn negotiate(v: &str) -> &'static str {
    if v.is_empty() {
        return VERSIONS[VERSIONS.len() - 1];
    }
    let mut chosen = VERSIONS[0];
    for x in VERSIONS {
        if *x <= v {
            chosen = x;
        }
    }
    chosen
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
            reload: Some(std::sync::Arc::new(load)),
            ..Default::default()
        })
    }

    pub fn with_options(opts: Options) -> Server {
        let catalog: Value = serde_json::from_str(CATALOG).unwrap_or_else(|_| json!({}));
        let root = opts.root.clone();
        let service = service::Service::new(opts);
        let (profile, gated) = service.hidden_tools(&catalog);
        let instructions = service.instructions(&catalog, &profile, &gated);
        Server {
            root,
            hidden: profile.into_iter().chain(gated).collect(),
            instructions,
            catalog,
            service,
            subscriptions: HashSet::new(),
            pending: Vec::new(),
            suppress_notifications: false,
            client: "stdio".into(),
            remote: false,
        }
    }

    /// Go's SetClient: who is calling, for the audit log.
    pub fn set_client(&mut self, id: &str, remote: bool) {
        self.client = id.to_string();
        self.remote = remote;
    }

    /// Serves until stdin closes.
    pub fn serve_stdio(&mut self) -> std::io::Result<()> {
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        std::thread::spawn(move || {
            let pending = PendingChecks::default();
            for line in std::io::stdin().lock().lines() {
                let flag = line
                    .as_ref()
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| pending.observe(&v));
                if tx.send((line, flag)).is_err() {
                    break;
                }
            }
        });
        let mut out = std::io::stdout().lock();
        for (line, flag) in rx {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            self.service.verify_cancel = flag.unwrap_or_default();
            let resp = self.handle_line(&line);
            self.service.verify_cancel = Default::default();
            for frame in self.take_notifications() {
                out.write_all(frame.as_bytes())?;
                out.write_all(b"\n")?;
            }
            if let Some(resp) = resp {
                out.write_all(resp.as_bytes())?;
                out.write_all(b"\n")?;
            }
            out.flush()?;
        }
        Ok(())
    }

    /// The notifications queued while handling the last message.
    pub fn take_notifications(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending)
    }

    fn notify(&mut self, method: &str, params: Value) {
        if self.suppress_notifications {
            return;
        }
        let frame = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let text = self.encode(&frame);
        self.pending.push(text);
    }

    /// Serializes one frame and redacts it (Go's writeJSON).
    fn encode(&self, v: &Value) -> String {
        self.service.redact(&v.to_string())
    }

    /// Answers one message (None for a notification).
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(self.error_response(
                    &Value::Null,
                    PARSE_ERROR,
                    &format!("parse error: {e}"),
                ));
            }
        };
        self.handle_value(&msg)
    }

    /// Answers one decoded message (None for a notification).
    pub fn handle_value(&mut self, msg: &Value) -> Option<String> {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let notification = id.is_null();
        let Some(method) = msg.get("method").and_then(|m| m.as_str()) else {
            if notification {
                return None;
            }
            return Some(self.error_response(&id, INVALID_REQUEST, "invalid request"));
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result: Result<Value, RpcError> = match method {
            "initialize" => Ok(self.initialize(&params)),
            "notifications/initialized" | "initialized" => return None,
            "ping" | "shutdown" => Ok(json!({})),
            "tools/list" => Ok(self.list_tools()),
            "tools/call" => self.call_tool(&params),
            "resources/list" => Ok(json!({ "resources": self.catalog["resources"] })),
            "resources/templates/list" => {
                Ok(json!({ "resourceTemplates": self.catalog["resourceTemplates"] }))
            }
            "resources/read" => self.read_resource(&params),
            "resources/subscribe" => self.set_subscription(&params, true),
            "resources/unsubscribe" => self.set_subscription(&params, false),
            "prompts/list" => Ok(self.list_prompts()),
            "prompts/get" => self.get_prompt(&params),
            "completions/complete" => self.complete(&params),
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
            Ok(r) => self.encode(&json!({ "jsonrpc": "2.0", "id": id, "result": r })),
            Err(e) => self.error_response(&id, e.code, &e.message),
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
            "instructions": self.instructions,
        })
    }

    fn list_tools(&self) -> Value {
        let tools: Vec<Value> = self.catalog["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| !self.hidden.contains(t["name"].as_str().unwrap_or("")))
            .map(|t| {
                let mut m = serde_json::Map::new();
                for k in [
                    "name",
                    "description",
                    "inputSchema",
                    "annotations",
                    "outputSchema",
                ] {
                    if let Some(v) = t.get(k) {
                        m.insert(k.into(), v.clone());
                    }
                }
                Value::Object(m)
            })
            .collect();
        json!({ "tools": tools })
    }

    fn list_prompts(&self) -> Value {
        let prompts: Vec<Value> = self.catalog["prompts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let mut m = serde_json::Map::new();
                m.insert("name".into(), p["name"].clone());
                m.insert("description".into(), p["description"].clone());
                let args: Vec<Value> = p["arguments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| {
                        let mut am = serde_json::Map::new();
                        am.insert("name".into(), a["name"].clone());
                        if a["description"].as_str().is_some_and(|d| !d.is_empty()) {
                            am.insert("description".into(), a["description"].clone());
                        }
                        if a["required"] == true {
                            am.insert("required".into(), true.into());
                        }
                        Value::Object(am)
                    })
                    .collect();
                if !args.is_empty() {
                    m.insert("arguments".into(), args.into());
                }
                Value::Object(m)
            })
            .collect();
        json!({ "prompts": prompts })
    }

    /// Go's Prompt.render: required arguments, defaults and `{{name}}`
    /// substitution.
    fn get_prompt(&self, params: &Value) -> Result<Value, RpcError> {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(p) = self.catalog["prompts"]
            .as_array()
            .and_then(|ps| ps.iter().find(|p| p["name"] == name))
        else {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown prompt: {name}"),
            ));
        };
        let args = params
            .get("arguments")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut values: BTreeMap<String, Value> = args.into_iter().collect();
        for a in p["arguments"].as_array().into_iter().flatten() {
            let an = a["name"].as_str().unwrap_or("");
            let empty = values
                .get(an)
                .is_none_or(|v| go_sprint(v).trim().is_empty());
            if empty && a["required"] == true {
                return Err(RpcError::new(
                    INVALID_PARAMS,
                    format!("missing required prompt argument: {an}"),
                ));
            }
            let def = a["default"].as_str().unwrap_or("");
            if empty && !def.is_empty() {
                values.insert(an.to_string(), Value::String(def.to_string()));
            }
        }
        let msgs: Vec<Value> = p["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| {
                let mut m = m.clone();
                if m["content"]["type"] == "text" {
                    let t = m["content"]["text"].as_str().unwrap_or("").to_string();
                    m["content"]["text"] = Value::String(render_template(&t, &values));
                }
                m
            })
            .collect();
        Ok(json!({ "description": p["description"], "messages": msgs }))
    }

    fn read_resource(&mut self, params: &Value) -> Result<Value, RpcError> {
        let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
        let fixed = self.catalog["resources"]
            .as_array()
            .is_some_and(|rs| rs.iter().any(|r| r["uri"] == uri));
        let contents = if fixed {
            self.service.read_resource(uri, None)?
        } else if let Some((tmpl, tparams)) = self.match_template(uri) {
            self.service.read_resource(&tmpl, Some((uri, &tparams)))?
        } else {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown resource: {uri}"),
            ));
        };
        Ok(json!({ "contents": [contents] }))
    }

    fn match_template(&self, uri: &str) -> Option<(String, BTreeMap<String, String>)> {
        self.catalog["resourceTemplates"]
            .as_array()?
            .iter()
            .filter_map(|t| t["uriTemplate"].as_str())
            .find_map(|t| expand_uri_template(t, uri).map(|p| (t.to_string(), p)))
    }

    fn set_subscription(&mut self, params: &Value, on: bool) -> Result<Value, RpcError> {
        let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
        if uri.is_empty() {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "resources/subscribe requires uri",
            ));
        }
        if on {
            self.subscriptions.insert(uri.to_string());
        } else {
            self.subscriptions.remove(uri);
        }
        Ok(json!({}))
    }

    fn complete(&self, params: &Value) -> Result<Value, RpcError> {
        let ty = params["ref"]["type"].as_str().unwrap_or("");
        let ref_name = match ty {
            "ref/resource" | "resource" => params["ref"]["uri"].as_str().unwrap_or(""),
            "ref/prompt" | "prompt" | "ref/tool" | "tool" => {
                params["ref"]["name"].as_str().unwrap_or("")
            }
            _ => {
                return Err(RpcError::new(
                    INVALID_PARAMS,
                    format!("unsupported ref type: {ty}"),
                ));
            }
        };
        let arg = params["argument"]["name"].as_str().unwrap_or("");
        let values = self
            .service
            .complete(ty, ref_name, arg)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "no completion for ref"))?
            .map_err(|e| RpcError::new(INTERNAL_ERROR, format!("completing: {e}")))?;
        Ok(json!({ "completion": { "values": values, "hasMore": false } }))
    }

    fn call_tool(&mut self, params: &Value) -> Result<Value, RpcError> {
        let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let Some(tool) = self.catalog["tools"]
            .as_array()
            .and_then(|t| t.iter().find(|x| x["name"] == name))
            .cloned()
        else {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("unknown tool: {name}"),
            ));
        };
        let args = match params.get("arguments") {
            Some(Value::Object(m)) => Value::Object(m.clone()),
            _ => json!({}),
        };
        let progress = params["_meta"]["progressToken"].clone();
        let started = std::time::Instant::now();
        let mut result = self.service.call(name, &args, &progress);
        let read_only = tool["annotations"]["readOnlyHint"] == true;
        self.service.audit_call(
            name,
            &self.client,
            self.remote,
            read_only,
            &args,
            &result,
            started.elapsed(),
        );
        let events = self.service.take_events();
        if let Some(e) = result.rpc.take() {
            return Err(e);
        }
        for (method, params) in events {
            if method == "notifications/resources/updated" {
                let uri = params["uri"].as_str().unwrap_or("");
                if !self.subscriptions.contains(uri) {
                    continue;
                }
            }
            self.notify(&method, params);
        }
        Ok(result.to_json())
    }

    fn error_response(&self, id: &Value, code: i64, message: &str) -> String {
        self.encode(
            &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
        )
    }
}

/// Go's fmt.Sprint of a JSON value.
fn go_sprint(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "<nil>".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => format!("{f}"),
            _ => n.to_string(),
        },
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(go_sprint).collect::<Vec<_>>().join(" ")
        ),
        Value::Object(m) => format!(
            "map[{}]",
            m.iter()
                .map(|(k, v)| format!("{k}:{}", go_sprint(v)))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    }
}

/// Go's renderTemplateText: `{{name}}` becomes the argument; unknown
/// names stay as written.
fn render_template(text: &str, args: &BTreeMap<String, Value>) -> String {
    if args.is_empty() {
        return text.to_string();
    }
    let mut b = String::new();
    let mut text = text;
    loop {
        let Some(start) = text.find("{{") else {
            b.push_str(text);
            break;
        };
        b.push_str(&text[..start]);
        let rest = &text[start + 2..];
        let Some(end) = rest.find("}}") else {
            b.push_str("{{");
            text = rest;
            continue;
        };
        let key = &rest[..end];
        match args.get(key) {
            Some(v) => b.push_str(&go_sprint(v)),
            None => {
                b.push_str("{{");
                b.push_str(key);
                b.push_str("}}");
            }
        }
        text = &rest[end + 2..];
    }
    b
}

/// Go's expandURITemplate: `{name}` segments, the last taking the rest.
fn expand_uri_template(tmpl: &str, uri: &str) -> Option<BTreeMap<String, String>> {
    let ts: Vec<&str> = tmpl.split('/').collect();
    let us: Vec<&str> = uri.split('/').collect();
    let mut params = BTreeMap::new();
    for (i, seg) in ts.iter().enumerate() {
        if seg.len() >= 2 && seg.starts_with('{') && seg.ends_with('}') {
            let name = &seg[1..seg.len() - 1];
            if i >= us.len() {
                return None;
            }
            if i == ts.len() - 1 {
                params.insert(name.to_string(), decode_uri_segment(&us[i..].join("/")));
                return Some(params);
            }
            params.insert(name.to_string(), decode_uri_segment(us[i]));
            continue;
        }
        if i >= us.len() || *seg != us[i] {
            return None;
        }
    }
    (ts.len() == us.len()).then_some(params)
}

/// Go's decodeURISegment (a `%XX` escape needs a byte after it, as in Go).
fn decode_uri_segment(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(hi), Some(lo)) = (
                (b[i + 1] as char).to_digit(16),
                (b[i + 2] as char).to_digit(16),
            )
        {
            out.push((hi << 4 | lo) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
