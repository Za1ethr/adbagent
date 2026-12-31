use crate::adb::{Adb, CmdOutput};
use crate::rpc;
use crate::Result;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub status: String,
    pub detail: String,
}

pub fn classify_failure(output: &str, timed_out: bool) -> &'static str {
    if timed_out {
        return "unknown";
    }
    let lower = output.to_ascii_lowercase();
    if lower.contains("securityexception")
        || lower.contains("permission denial")
        || lower.contains("write_secure_settings")
        || lower.contains("operation not permitted")
        || lower.contains("not found")
        || lower.contains("inaccessible")
        || lower.contains("permission denied")
    {
        return "blocked";
    }
    "fail"
}

fn check(id: &str, status: &str, detail: impl Into<String>) -> Check {
    Check {
        id: id.to_string(),
        status: status.to_string(),
        detail: detail.into(),
    }
}

fn first_line(s: &str) -> String {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn failure_detail(text: &str) -> String {
    text.lines()
        .find(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("securityexception")
                || l.contains("permission denial")
                || l.contains("not found")
                || l.contains("inaccessible")
                || l.contains("permission denied")
        })
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| first_line(text))
}

fn from_failure(id: &str, out: &CmdOutput) -> Check {
    let text = out.combined();
    check(
        id,
        classify_failure(&text, out.timed_out),
        failure_detail(&text),
    )
}

fn run_text(adb: &mut Adb, id: &str, script: &str, timeout: Duration) -> Check {
    match adb.shell(script, timeout) {
        Ok(out) if out.ok() => check(id, "pass", first_line(&out.stdout_string())),
        Ok(out) => from_failure(id, &out),
        Err(e) => check(id, "fail", e.to_string()),
    }
}

pub fn parse_missing_commands(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("MISSING:"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn probe_commands(adb: &mut Adb) -> Check {
    let script = "for c in cmd input pm am settings screencap uiautomator dumpsys logcat run-as; do command -v $c >/dev/null || echo MISSING:$c; done";
    match adb.shell(script, Duration::from_secs(15)) {
        Ok(out) if out.ok() => {
            let missing = parse_missing_commands(&out.combined());
            if missing.is_empty() {
                check("shell.commands", "pass", "all required commands present")
            } else {
                check(
                    "shell.commands",
                    "blocked",
                    format!("missing: {}", missing.join(", ")),
                )
            }
        }
        Ok(out) => from_failure("shell.commands", &out),
        Err(e) => check("shell.commands", "fail", e.to_string()),
    }
}

pub fn probe(adb: &mut Adb, write_probe: bool) -> Result<Vec<Check>> {
    let mut checks = Vec::new();

    let uid = run_text(adb, "shell.uid", "id", Duration::from_secs(15));
    checks.push(uid);

    let selinux = run_text(adb, "shell.selinux", "getenforce", Duration::from_secs(15));
    checks.push(selinux);

    checks.push(probe_commands(adb));

    let app_process = run_text(
        adb,
        "app_process",
        "ls /system/bin/app_process 2>/dev/null || ls /system/bin/app_process64 2>/dev/null",
        Duration::from_secs(15),
    );
    checks.push(app_process);

    for (id, script) in [
        ("pm.list", "pm list packages 2>/dev/null | wc -l"),
        ("dumpsys.list", "dumpsys -l 2>/dev/null | wc -l"),
        ("cmd.list", "cmd -l 2>/dev/null | wc -l"),
    ] {
        match adb.shell(script, Duration::from_secs(20)) {
            Ok(out) if out.ok() => {
                let n: usize = out.stdout_string().trim().parse().unwrap_or(0);
                checks.push(check(
                    id,
                    if n > 0 { "pass" } else { "fail" },
                    format!("{n} entries"),
                ));
            }
            Ok(out) => checks.push(from_failure(id, &out)),
            Err(e) => checks.push(check(id, "fail", e.to_string())),
        }
    }

    match adb.exec_out(&["screencap", "-p"], Duration::from_secs(20)) {
        Ok(out) if out.ok() && out.stdout.starts_with(b"\x89PNG\r\n\x1a\n") => {
            checks.push(check(
                "screencap",
                "pass",
                format!("{} bytes PNG", out.stdout.len()),
            ));
        }
        Ok(out) => {
            let mut c = from_failure("screencap", &out);
            if c.status == "fail" && !out.stdout.is_empty() {
                c.detail = format!("{} bytes, no PNG magic", out.stdout.len());
            }
            checks.push(c);
        }
        Err(e) => checks.push(check("screencap", "fail", e.to_string())),
    }

    let dump_script = "uiautomator dump /data/local/tmp/adbagent_probe.xml >/dev/null 2>&1; rc=$?; if [ $rc -eq 0 ]; then cat /data/local/tmp/adbagent_probe.xml; fi; rm -f /data/local/tmp/adbagent_probe.xml; echo __RC=$rc";
    match adb.shell(dump_script, Duration::from_secs(30)) {
        Ok(out) if out.ok() && out.stdout_string().contains("<hierarchy") => {
            let n = out.stdout_string().matches("<node ").count();
            checks.push(check("uiautomator.dump", "pass", format!("{n} nodes")));
        }
        Ok(out) => {
            let text = out.combined();
            let status = if text.contains("__RC=0") {
                "fail"
            } else {
                classify_failure(&text, out.timed_out)
            };
            checks.push(check("uiautomator.dump", status, first_line(&text)));
        }
        Err(e) => checks.push(check("uiautomator.dump", "fail", e.to_string())),
    }

    let get = run_text(
        adb,
        "settings.get",
        "settings get global adb_enabled",
        Duration::from_secs(15),
    );
    checks.push(get);

    if write_probe {
        let key = format!("adbagent_probe_{}", std::process::id());
        let put_script = format!("settings put global {key} 1");
        match adb.shell(&put_script, Duration::from_secs(15)) {
            Ok(put) if put.ok() => {
                let get_out = adb.shell(
                    &format!("settings get global {key}"),
                    Duration::from_secs(15),
                )?;
                let value = get_out.stdout_string().trim().to_string();
                let del = adb.shell(
                    &format!("settings delete global {key}"),
                    Duration::from_secs(15),
                )?;
                let mut status = if value == "1" { "pass" } else { "fail" };
                let mut detail = format!("put+get+delete, value={value:?}");
                if !del.ok() {
                    status = "fail";
                    detail.push_str(&format!(", delete failed: {}", first_line(&del.combined())));
                }
                checks.push(check("settings.write", status, detail));
            }
            Ok(put) => {
                let _ = adb.shell(
                    &format!("settings delete global {key}"),
                    Duration::from_secs(15),
                );
                checks.push(from_failure("settings.write", &put));
            }
            Err(e) => checks.push(check("settings.write", "fail", e.to_string())),
        }
    } else {
        checks.push(check("settings.write", "unknown", "skipped (--no-write)"));
    }

    let ime = run_text(adb, "ime.list", "ime list -s", Duration::from_secs(15));
    checks.push(ime);

    let logcat = run_text(adb, "logcat", "logcat -d -t 1", Duration::from_secs(20));
    checks.push(logcat);

    // app_process RPC methods. One batch JVM runs the read-only methods so the
    // probe does not pay the app_process startup cost once per method.
    let rpc_methods = [
        "ping",
        "input_methods",
        "running_processes",
        "packages",
        "clipboard_get",
        "clipboard_roundtrip",
        "settings_get",
    ];
    let rpc_params = [("methods".to_string(), rpc_methods.join(","))];
    let mut rpc_result = rpc::call(adb, "batch", &rpc_params, Duration::from_secs(45));
    if let Err(e) = &rpc_result {
        // A dead app_process start can occasionally produce an empty stdout. Retry
        // once so a transient transport hiccup does not mark every RPC check fail.
        if e.message.contains("no JSON") {
            rpc_result = rpc::call(adb, "batch", &rpc_params, Duration::from_secs(45));
        }
    }
    match rpc_result {
        Ok(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {
            checks.push(check(
                "rpc.agent",
                "pass",
                format!(
                    "uid={} batch={} methods",
                    v.get("uid").and_then(Value::as_u64).unwrap_or(0),
                    rpc_methods.len()
                ),
            ));
            checks.push(check(
                "rpc.batch",
                "pass",
                format!("{} methods in one JVM", rpc_methods.len()),
            ));
            for method in rpc_methods {
                let id = match method {
                    "clipboard_roundtrip" => "rpc.clipboard_set".to_string(),
                    _ => format!("rpc.{method}"),
                };
                let result = v.get("results").and_then(|r| r.get(method));
                match result {
                    Some(r) if r.get("ok").and_then(Value::as_bool) != Some(false) => {
                        let detail = match method {
                            "ping" => format!(
                                "sdk={} model={}",
                                r.get("sdk").and_then(Value::as_u64).unwrap_or(0),
                                r.get("model").and_then(Value::as_str).unwrap_or("")
                            ),
                            "input_methods" => format!(
                                "count={} enabled={}",
                                r.get("count").and_then(Value::as_u64).unwrap_or(0),
                                r.get("enabled")
                                    .and_then(Value::as_array)
                                    .map(|a| a.len())
                                    .unwrap_or(0)
                            ),
                            "running_processes" | "packages" => format!(
                                "count={}",
                                r.get("count").and_then(Value::as_u64).unwrap_or(0)
                            ),
                            "clipboard_get" => format!(
                                "has_clip={} via={}",
                                r.get("has_clip").and_then(Value::as_bool).unwrap_or(false),
                                r.get("via").and_then(Value::as_str).unwrap_or("")
                            ),
                            _ => String::new(),
                        };
                        checks.push(check(&id, "pass", detail));
                    }
                    Some(r) => {
                        let detail = r
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("method failed")
                            .to_string();
                        checks.push(check(&id, classify_failure(&detail, false), detail));
                    }
                    None => checks.push(check(&id, "fail", "missing from batch result")),
                }
            }
        }
        Ok(v) => {
            let detail = v.to_string();
            checks.push(check("rpc.agent", "fail", detail.clone()));
            for method in rpc_methods {
                checks.push(check(&format!("rpc.{method}"), "fail", detail.clone()));
            }
        }
        Err(e) => {
            checks.push(check("rpc.agent", "fail", e.to_string()));
            for method in rpc_methods {
                checks.push(check(
                    &format!("rpc.{method}"),
                    "fail",
                    "not run: rpc agent failed",
                ));
            }
        }
    }

    if write_probe {
        let key = format!("adbagent_rpc_probe_{}", std::process::id());
        match rpc::call(
            adb,
            "settings_put",
            &[
                ("namespace".to_string(), "global".to_string()),
                ("key".to_string(), key.clone()),
                ("value".to_string(), "1".to_string()),
            ],
            Duration::from_secs(30),
        ) {
            Ok(v) => {
                let result = v.get("result");
                let blocked = result
                    .and_then(|r| r.get("blocked"))
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                let wrote = result
                    .and_then(|r| r.get("ok"))
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                if blocked {
                    let detail = result
                        .and_then(|r| r.get("error"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("settings_put blocked")
                        .to_string();
                    checks.push(check("rpc.settings_put", "blocked", detail));
                } else if wrote {
                    let cleanup = adb.shell(
                        &format!("settings delete global {key}"),
                        Duration::from_secs(15),
                    );
                    let cleanup_ok = cleanup.as_ref().map(|o| o.ok()).unwrap_or(false);
                    checks.push(check(
                        "rpc.settings_put",
                        "pass",
                        format!("wrote global {key}=1; cleanup={cleanup_ok}"),
                    ));
                } else {
                    checks.push(check("rpc.settings_put", "fail", v.to_string()));
                }
            }
            Err(e) => checks.push(check("rpc.settings_put", "fail", e.to_string())),
        }
    } else {
        checks.push(check("rpc.settings_put", "unknown", "skipped (--no-write)"));
    }

    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_missing_command_list() {
        assert_eq!(
            parse_missing_commands("MISSING:cmd\nMISSING:uiautomator\n"),
            vec!["cmd".to_string(), "uiautomator".to_string()]
        );
        assert!(parse_missing_commands("").is_empty());
    }

    #[test]
    fn classifies_security_exception_as_blocked() {
        assert_eq!(
            classify_failure("java.lang.SecurityException: Permission denial", false),
            "blocked"
        );
    }

    #[test]
    fn classifies_missing_command_as_blocked() {
        assert_eq!(
            classify_failure("/system/bin/sh: uiautomator: not found", false),
            "blocked"
        );
    }

    #[test]
    fn classifies_timeout_as_unknown() {
        assert_eq!(classify_failure("", true), "unknown");
    }

    #[test]
    fn classifies_other_failure_as_fail() {
        assert_eq!(classify_failure("Segmentation fault", false), "fail");
    }
}
