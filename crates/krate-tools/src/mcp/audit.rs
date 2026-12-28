//! Redaction and the audit log (Go's mcp/audit.go and ratelimit.go).

use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._~+/\-=]{8,}").expect("regex"));
static SECRET_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)("(?:api[_-]?key|access[_-]?token|refresh[_-]?token|secret|password|passwd|authorization)"\s*:\s*")([^"]{4,})(")"#)
        .expect("regex")
});

/// One audit line (Go's auditRecord).
#[derive(Serialize, Default)]
pub struct Record {
    pub time: String,
    pub event: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tool: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
    #[serde(rename = "readOnly", skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub apply: bool,
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(rename = "remoteAddr", skip_serializing_if = "String::is_empty")]
    pub remote_addr: String,
    #[serde(rename = "durationMs", skip_serializing_if = "is_zero")]
    pub duration_ms: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

const AUDIT_ARG_KEYS: &[&str] = &[
    "route",
    "path",
    "source",
    "glob",
    "query",
    "task",
    "collection",
    "slug",
    "template",
    "kind",
    "name",
    "dir",
    "apply",
    "format",
    "limit",
    "cursor",
    "id",
    "force",
];

/// Go's auditArgs: the identifying arguments, long strings cut.
pub fn audit_args(args: &Value) -> Option<Value> {
    let m = args.as_object()?;
    let mut out = Map::new();
    for (k, v) in m {
        if !AUDIT_ARG_KEYS.contains(&k.as_str()) {
            continue;
        }
        match v {
            Value::String(s) if s.len() > 200 => {
                let mut cut = 200;
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                out.insert(k.clone(), format!("{}...(truncated)", &s[..cut]).into());
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Go's auditPaths: every path a call names, sorted.
pub fn audit_paths(args: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |v: &Value| {
        if let Some(s) = v.as_str()
            && !s.is_empty()
            && !out.iter().any(|x| x == s)
        {
            out.push(s.to_string());
        }
    };
    for k in ["path", "route", "source"] {
        add(&args[k]);
    }
    for item in args["paths"].as_array().into_iter().flatten() {
        add(item);
    }
    for e in args["edits"].as_array().into_iter().flatten() {
        if e.is_object() {
            for k in ["path", "route", "to", "moveTo"] {
                add(&e[k]);
            }
        }
    }
    if let Some(patch) = args["patch"].as_str() {
        for line in patch.split('\n') {
            let line = line.trim();
            if line.starts_with("+++ ") || line.starts_with("--- ") {
                let mut p = line[4..].trim();
                if let Some(i) = p.find('\t') {
                    p = &p[..i];
                }
                let p = p.strip_prefix("a/").unwrap_or(p);
                let p = p.strip_prefix("b/").unwrap_or(p);
                if p != "/dev/null" {
                    add(&Value::String(p.to_string()));
                }
            }
        }
    }
    out.sort();
    out
}

/// What redaction removes: secret env values and the policy's literals.
#[derive(Default, Clone)]
pub struct Redactor {
    pub secret_values: Vec<String>,
    pub literals: Vec<String>,
}

impl Redactor {
    pub fn new(env: &BTreeMap<String, String>, literals: &[String]) -> Redactor {
        let mut secret_values: Vec<String> = env
            .iter()
            .filter(|(k, v)| v.len() >= 6 && secret_env_key(k))
            .map(|(_, v)| v.clone())
            .collect();
        secret_values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        Redactor {
            secret_values,
            literals: literals.to_vec(),
        }
    }

    /// Go's redact.
    pub fn redact(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let mut text = text.to_string();
        for v in &self.secret_values {
            if v.len() >= 6 {
                text = text.replace(v.as_str(), "[REDACTED]");
            }
        }
        for v in &self.literals {
            if v.len() >= 3 {
                text = text.replace(v.as_str(), "[REDACTED]");
            }
        }
        let text = BEARER.replace_all(&text, "${1}[REDACTED]");
        SECRET_PAIR
            .replace_all(&text, "${1}[REDACTED]${3}")
            .into_owned()
    }

    /// Go's redactValue: sensitive keys blanked, strings redacted.
    pub fn redact_value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.redact(s)),
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| {
                        let x = if sensitive_arg_key(k) {
                            Value::String("[REDACTED]".into())
                        } else {
                            self.redact_value(x)
                        };
                        (k.clone(), x)
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.redact_value(x)).collect()),
            other => other.clone(),
        }
    }
}

pub(super) fn sensitive_arg_key(key: &str) -> bool {
    let k = key.to_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "authorization",
        "credential",
        "apikey",
        "api_key",
        "privatekey",
        "private_key",
        "cookie",
    ]
    .iter()
    .any(|f| k.contains(f))
}

pub(super) fn secret_env_key(key: &str) -> bool {
    let k = key.to_uppercase();
    [
        "SECRET",
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "PRIVATE",
        "CREDENTIAL",
        "AUTHORIZATION",
        "API_KEY",
        "APIKEY",
        "SESSION",
        "COOKIE",
        "SIGNATURE",
        "DSN",
        "CONNECTION",
        "WEBHOOK",
    ]
    .iter()
    .any(|f| k.contains(f))
        || k.ends_with("_KEY")
        || k.ends_with("_TOKEN")
}

/// RFC 3339 with nanoseconds in UTC (Go's time.RFC3339Nano, trailing
/// zeros of the fraction dropped).
pub fn rfc3339_nano_now() -> String {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (y, mo, da) = civil(secs.div_euclid(86400));
    let tod = secs.rem_euclid(86400);
    let mut frac = format!("{:09}", d.subsec_nanos());
    while frac.ends_with('0') {
        frac.pop();
    }
    let frac = if frac.is_empty() {
        String::new()
    } else {
        format!(".{frac}")
    };
    format!(
        "{y:04}-{mo:02}-{da:02}T{:02}:{:02}:{:02}{frac}Z",
        tod / 3600,
        tod % 3600 / 60,
        tod % 60
    )
}

fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Go's rateLimiter: a fixed window per key.
pub struct RateLimiter {
    limit: i64,
    window: Duration,
    buckets: std::collections::HashMap<String, (Instant, i64)>,
}

impl RateLimiter {
    pub fn new(limit: i64, window: Duration) -> Option<RateLimiter> {
        (limit > 0 && !window.is_zero()).then(|| RateLimiter {
            limit,
            window,
            buckets: Default::default(),
        })
    }

    /// Whether the key may make another request, and else how long to wait.
    pub fn allow(&mut self, key: &str) -> (bool, Duration) {
        let now = Instant::now();
        if self.buckets.len() > 4096 {
            let w = self.window;
            self.buckets.retain(|_, (s, _)| now.duration_since(*s) < w);
        }
        match self.buckets.get_mut(key) {
            Some((start, count)) if now.duration_since(*start) < self.window => {
                if *count >= self.limit {
                    return (false, self.window - now.duration_since(*start));
                }
                *count += 1;
                (true, Duration::ZERO)
            }
            _ => {
                self.buckets.insert(key.to_string(), (now, 1));
                (true, Duration::ZERO)
            }
        }
    }
}

/// Go's rateLimitKey: the host of a remote address.
pub fn rate_limit_key(remote: &str) -> String {
    match remote.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
            host.trim_matches(['[', ']']).to_string()
        }
        _ => remote.to_string(),
    }
}

/// The audit log of a project, with the redaction its records get.
#[derive(Clone)]
pub struct Sink {
    pub path: Option<std::path::PathBuf>,
    pub redactor: Redactor,
}

impl Sink {
    /// Go's recordAudit: one JSON line, appended with mode 0600.
    pub fn record(&self, mut rec: Record) {
        let Some(path) = &self.path else {
            return;
        };
        rec.time = rfc3339_nano_now();
        rec.error = self.redactor.redact(&rec.error);
        if let Some(a) = &rec.args {
            rec.args = Some(self.redactor.redact_value(a));
        }
        let Ok(line) = serde_json::to_string(&rec) else {
            return;
        };
        let res = (|| -> std::io::Result<()> {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            let mut o = std::fs::OpenOptions::new();
            o.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut f = o.open(path)?;
            std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes())
        })();
        if let Err(e) = res {
            eprintln!("krate mcp audit: {e}");
        }
    }
}
