use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
pub struct AuditRecord {
    pub ts: u64,
    pub serial: Option<String>,
    pub operation: String,
    pub args: Value,
    pub effect: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub verified: Option<bool>,
    pub error_kind: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub source: String,
}

pub fn audit_path() -> PathBuf {
    if let Ok(p) = std::env::var("ADBAGENT_AUDIT_LOG") {
        return PathBuf::from(p);
    }
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(".local")
                .join("state")
        });
    base.join("adbagent").join("audit.jsonl")
}

pub fn sha256_hex(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    let digest = h.finalize();
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn hash_arg(text: &str) -> Value {
    json!({
        "sha256": sha256_hex(text),
        "chars": text.chars().count(),
    })
}

fn sensitive_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("password")
        || k.contains("passwd")
        || k.contains("token")
        || k.contains("secret")
        || k.contains("clipboard")
        || k == "text"
        || k == "value"
        || k == "code"
        || k == "command"
}

/// Redact sensitive fields and truncate long values before writing to the audit log.
pub fn sanitize_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if sensitive_key(k) {
                    if let Some(s) = v.as_str() {
                        out.insert(k.clone(), hash_arg(s));
                    } else {
                        out.insert(k.clone(), json!({"redacted": true}));
                    }
                } else {
                    out.insert(k.clone(), sanitize_value(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(sanitize_value).collect()),
        Value::String(s) if s.chars().count() > 200 => {
            let prefix: String = s.chars().take(80).collect();
            Value::String(format!("{prefix}... ({} chars)", s.chars().count()))
        }
        other => other.clone(),
    }
}

pub fn append(record: &AuditRecord) {
    // MCP calls audit the parent tool call; the CLI child it spawns must not
    // produce a second, duplicate record for the same operation.
    if std::env::var("ADBAGENT_AUDIT_DISABLE").as_deref() == Ok("1") {
        return;
    }
    let path = audit_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = match serde_json::to_string(record) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("audit serialize failed: {e}");
            return;
        }
    };
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(mut f) => {
            if let Err(e) = writeln!(f, "{line}") {
                eprintln!("audit write failed: {e}");
            }
        }
        Err(e) => eprintln!("audit open failed ({}): {e}", path.display()),
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_sensitive_and_truncates_long() {
        let v = json!({"text": "secret 中文", "key": "adb_enabled", "long": "x".repeat(300)});
        let s = sanitize_value(&v);
        assert!(s["text"]["sha256"].is_string());
        assert_eq!(s["text"]["chars"], 9);
        assert_eq!(s["key"], "adb_enabled");
        assert!(s["long"].as_str().unwrap().contains("(300 chars)"));
    }
}
