use crate::adb::{shell_quote, Adb};
use crate::{AppError, Result};
use serde_json::Value;
use std::sync::Mutex;
use std::time::Duration;

const RPC_DEX: &[u8] = include_bytes!("../rpc/rpc.dex");
const REMOTE_DIR: &str = "/data/local/tmp/adbagent";
const REMOTE_DEX: &str = "/data/local/tmp/adbagent/rpc.dex";

static PUSHED: Mutex<Option<String>> = Mutex::new(None);

pub fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    Some(&text[start..=end])
}

/// Push the embedded dex once per serial and return the selected serial.
pub fn ensure_dex(adb: &mut Adb) -> Result<String> {
    let serial = adb.resolve_serial()?;
    let need_push = {
        let guard = PUSHED
            .lock()
            .map_err(|e| AppError::new("rpc", e.to_string()))?;
        guard.as_deref() != Some(serial.as_str())
    };
    if need_push {
        let local = std::env::temp_dir().join(format!("adbagent-rpc-{}.dex", std::process::id()));
        std::fs::write(&local, RPC_DEX)
            .map_err(|e| AppError::new("io", format!("{}: {e}", local.display())))?;

        let mkdir = adb.shell(&format!("mkdir -p {REMOTE_DIR}"), Duration::from_secs(10));
        let push = adb.run(
            &[
                "-s",
                &serial,
                "push",
                local.to_str().unwrap_or(""),
                REMOTE_DEX,
            ],
            Duration::from_secs(30),
        );
        let _ = std::fs::remove_file(&local);
        if let Ok(out) = mkdir {
            if !out.ok() {
                return Err(AppError::new(
                    "rpc",
                    format!("mkdir failed: {}", out.combined().trim()),
                ));
            }
        }
        let push = push?;
        if !push.ok() {
            return Err(AppError::new(
                "rpc",
                format!("dex push failed: {}", push.combined().trim()),
            ));
        }
        let mut guard = PUSHED
            .lock()
            .map_err(|e| AppError::new("rpc", e.to_string()))?;
        *guard = Some(serial.clone());
    }
    Ok(serial)
}

pub fn remote_dex() -> &'static str {
    REMOTE_DEX
}

/// Run one method in a fresh app_process JVM and return the agent's JSON object.
pub fn call(
    adb: &mut Adb,
    method: &str,
    params: &[(String, String)],
    timeout: Duration,
) -> Result<Value> {
    ensure_dex(adb)?;

    let mut script = format!(
        "CLASSPATH={} app_process /system/bin com.adbagent.rpc.Main {}",
        shell_quote(REMOTE_DEX),
        shell_quote(method)
    );
    for (k, v) in params {
        script.push_str(&format!(" {}", shell_quote(&format!("{k}={v}"))));
    }
    let out = adb.shell(&script, timeout)?;
    if out.timed_out {
        return Err(AppError::new("rpc", "app_process RPC timed out"));
    }
    let stdout = out.stdout_string();
    let json_text = extract_json_object(&stdout).ok_or_else(|| {
        AppError::new(
            "rpc",
            format!(
                "agent produced no JSON (exit {}): {}",
                out.code,
                first_nonempty(&out.combined())
            ),
        )
    })?;
    let value: Value = serde_json::from_str(json_text)
        .map_err(|e| AppError::new("rpc", format!("invalid agent JSON: {e}")))?;
    if out.code != 0 && value.get("ok").and_then(Value::as_bool) != Some(false) {
        return Err(AppError::new(
            "rpc",
            format!("agent exited {} without an error object", out.code),
        ));
    }
    Ok(value)
}

pub fn dex_size() -> usize {
    RPC_DEX.len()
}

fn first_nonempty(text: &str) -> String {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_noisy_stdout() {
        let raw = "WARNING: linker: something\n{\"ok\":true,\"uid\":2000}\n";
        assert_eq!(extract_json_object(raw), Some("{\"ok\":true,\"uid\":2000}"));
        assert_eq!(extract_json_object("no json here"), None);
    }
}
