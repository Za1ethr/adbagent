use crate::adb::Adb;
use crate::audit::{self, AuditRecord};
use crate::registry;
use crate::rpc_session::RpcSession;
use crate::state;
use crate::{AppError, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct McpServer {
    adb: Adb,
    session: Option<RpcSession>,
}

pub fn serve(adb: &mut Adb) -> Result<i32> {
    let mut server = McpServer {
        adb: adb.clone(),
        session: None,
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let resp = jsonrpc_error(Value::Null, -32700, &format!("parse error: {e}"));
                let _ = writeln!(stdout, "{}", resp);
                let _ = stdout.flush();
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or(json!({}));
        if id.is_null() && method.starts_with("notifications/") {
            continue;
        }
        let response = match method {
            "initialize" => {
                let protocol = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2024-11-05");
                json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {
                        "protocolVersion": protocol,
                        "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                        "serverInfo": {"name": "adbagent", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": SERVER_INSTRUCTIONS
                    }
                })
            }
            "tools/list" => {
                let tools: Vec<Value> = registry::capabilities()
                    .into_iter()
                    .filter_map(|c| {
                        c.mcp.map(|m| {
                            json!({
                                "name": m.name,
                                "description": c.summary,
                                "inputSchema": m.input_schema,
                                "annotations": tool_annotations(c.effect, c.summary)
                            })
                        })
                    })
                    .collect();
                json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools}})
            }
            "tools/call" => match server.tools_call(&params) {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(e) => json!({"jsonrpc": "2.0", "id": id, "result": {
                    "content": [{"type": "text", "text": e.message}],
                    "structuredContent": {"ok": false, "error": {"kind": e.kind, "message": e.message}},
                    "isError": true
                }}),
            },
            "resources/list" => {
                json!({"jsonrpc": "2.0", "id": id, "result": {"resources": resource_list()}})
            }
            "resources/templates/list" => {
                json!({"jsonrpc": "2.0", "id": id, "result": {"resourceTemplates": []}})
            }
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
                match server.read_resource(uri) {
                    Ok(text) => json!({"jsonrpc": "2.0", "id": id, "result": {"contents": [{
                        "uri": uri, "mimeType": "application/json", "text": text
                    }]}}),
                    Err(e) => jsonrpc_error(id, -32602, &e.message),
                }
            }
            "prompts/list" => {
                json!({"jsonrpc": "2.0", "id": id, "result": {"prompts": prompt_list()}})
            }
            "prompts/get" => match prompt_get(&params) {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(e) => jsonrpc_error(id, -32602, &e.message),
            },
            "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            _ => jsonrpc_error(id, -32601, "method not found"),
        };
        let _ = writeln!(stdout, "{}", response);
        let _ = stdout.flush();
    }
    Ok(0)
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

const SERVER_INSTRUCTIONS: &str = "adbagent controls an Android device over adb. Workflow: call adbagent_snapshot to read the screen as compact element refs (eN@fingerprint); pass a ref to adbagent_ui_tap, which refuses stale refs when the screen changed; use adbagent_wait instead of sleeping; take a new snapshot after any action that changes the screen. Write and destructive tools are recorded in an audit log; prefer read tools first and verify the result of each action.";

fn tool_annotations(effect: &str, summary: &str) -> Value {
    json!({
        "title": summary,
        "readOnlyHint": effect == "read",
        "destructiveHint": effect == "destructive",
        "idempotentHint": effect == "read",
        "openWorldHint": false
    })
}

fn resource_list() -> Vec<Value> {
    vec![
        json!({
            "uri": "adbagent://capabilities",
            "name": "capabilities",
            "description": "Machine-readable capability registry (schema 1.0) with probe status",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "adbagent://devices",
            "name": "devices",
            "description": "Current adb devices",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "adbagent://state",
            "name": "state",
            "description": "Saved wireless address and last probe status",
            "mimeType": "application/json"
        }),
    ]
}

fn prompt_list() -> Vec<Value> {
    vec![
        json!({
            "name": "ui_flow",
            "description": "Drive a UI task with snapshot refs, wait, and verification",
            "arguments": []
        }),
        json!({
            "name": "app_verify",
            "description": "Launch an app and verify its first screen",
            "arguments": [{"name": "component", "description": "package/Activity or package", "required": true}]
        }),
        json!({
            "name": "device_diagnose",
            "description": "Report device status and blocked capabilities",
            "arguments": []
        }),
    ]
}

fn prompt_get(params: &Value) -> Result<Value> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::new("mcp", "prompts/get missing name"))?;
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let text = match name {
        "ui_flow" => "1. Call adbagent_snapshot and read the element refs (eN@fingerprint). 2. Act with adbagent_ui_tap using a ref; if the screen changed, take a new snapshot. 3. Use adbagent_wait to wait for text, package, activity, or a logcat pattern. 4. Verify the final state and report evidence.".to_string(),
        "app_verify" => {
            let component = args
                .get("component")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::new("mcp", "app_verify requires component"))?;
            format!("Call adbagent_app_start with component {component:?} and verify=true, then report the foreground component and visible UI nodes.")
        }
        "device_diagnose" => "Call adbagent_devices, adbagent_foreground, and read the adbagent://capabilities resource; summarize online devices and any capabilities whose probe_status is blocked or fail.".to_string(),
        other => return Err(AppError::new("mcp", format!("unknown prompt: {other}"))),
    };
    Ok(json!({
        "description": format!("adbagent prompt {name}"),
        "messages": [{"role": "user", "content": {"type": "text", "text": text}}]
    }))
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn arg_num(args: &Value, key: &str) -> Option<f64> {
    args.get(key).and_then(Value::as_f64)
}

impl McpServer {
    fn read_resource(&mut self, uri: &str) -> Result<String> {
        match uri {
            "adbagent://capabilities" => {
                let st = state::load().unwrap_or_default();
                let caps: Vec<Value> = registry::capabilities()
                    .into_iter()
                    .map(|c| {
                        let status = registry::status(&c, &st.probe_status);
                        let mut v = serde_json::to_value(&c).unwrap();
                        v["probe_status"] = json!(status);
                        v
                    })
                    .collect();
                Ok(serde_json::to_string_pretty(&json!({
                    "schema_version": "1.0",
                    "version": env!("CARGO_PKG_VERSION"),
                    "capabilities": caps
                }))
                .unwrap_or_default())
            }
            "adbagent://devices" => {
                let devs = self.adb.list_devices_reconnect()?;
                Ok(serde_json::to_string_pretty(&json!({"devices": devs})).unwrap_or_default())
            }
            "adbagent://state" => {
                let st = state::load().unwrap_or_default();
                Ok(serde_json::to_string_pretty(&st).unwrap_or_default())
            }
            other => Err(AppError::new("mcp", format!("unknown resource: {other}"))),
        }
    }

    fn tools_call(&mut self, params: &Value) -> Result<Value> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::new("mcp", "tools/call missing name"))?;
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        let effect = registry::effect_for_mcp_tool(name);
        let start = Instant::now();
        let result = if name == "adbagent_rpc_ping" {
            if self.session.is_none() {
                self.session = Some(RpcSession::new(&mut self.adb, Duration::from_secs(30))?);
            }
            self.session
                .as_mut()
                .expect("session")
                .call("ping", &[], Duration::from_secs(30))
        } else {
            let cli_args = build_cli_args(name, &args)?;
            let mut cmd = Command::new(
                std::env::current_exe().map_err(|e| AppError::new("mcp", e.to_string()))?,
            );
            cmd.arg("--adb").arg(&self.adb.bin);
            if let Some(host) = &self.adb.host {
                cmd.arg("--host").arg(host);
            }
            if let Some(port) = self.adb.port {
                cmd.arg("--port").arg(port.to_string());
            }
            if let Some(serial) = &self.adb.serial {
                cmd.arg("--serial").arg(serial);
            }
            cmd.env("ADBAGENT_AUDIT_DISABLE", "1");
            cmd.args(&cli_args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let output = cmd
                .output()
                .map_err(|e| AppError::new("mcp", format!("spawn adbagent: {e}")))?;
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            match serde_json::from_str::<Value>(&text) {
                Ok(v) => Ok(v),
                Err(_) => Ok(json!({
                    "ok": false,
                    "error": {
                        "kind": "mcp-child",
                        "message": String::from_utf8_lossy(&output.stderr).trim()
                    },
                    "exit_code": output.status.code()
                })),
            }
        };
        let duration_ms = start.elapsed().as_millis() as u64;
        let (ok, verified, error_kind, text) = match &result {
            Ok(v) => {
                let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(true);
                let verified = v.get("verified").and_then(Value::as_bool);
                let error_kind = v
                    .get("error")
                    .and_then(|e| e.get("kind"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                (
                    ok,
                    verified,
                    error_kind,
                    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()),
                )
            }
            Err(e) => (false, None, Some(e.kind.to_string()), e.message.clone()),
        };
        audit::append(&AuditRecord {
            ts: audit::now_unix(),
            serial: self.adb.serial.clone(),
            operation: format!("mcp.{name}"),
            args: audit::sanitize_value(&args),
            effect: effect.to_string(),
            ok,
            duration_ms,
            verified,
            error_kind,
            dry_run: false,
            source: "mcp".to_string(),
        });
        let mut payload = json!({
            "content": [{"type": "text", "text": text}],
            "isError": !ok
        });
        if let Ok(v) = &result {
            if v.is_object() {
                payload["structuredContent"] = v.clone();
            }
        }
        Ok(payload)
    }
}

fn require_str(args: &Value, key: &str) -> Result<String> {
    arg_str(args, key).ok_or_else(|| AppError::new("mcp", format!("{key} is required")))
}

fn push_opt(out: &mut Vec<String>, args: &Value, key: &str, flag: &str) {
    if let Some(v) = arg_str(args, key) {
        out.push(flag.to_string());
        out.push(v);
    }
}

fn build_cli_args(name: &str, args: &Value) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec!["--json".to_string()];
    match name {
        "adbagent_devices" => out.push("devices".into()),
        "adbagent_foreground" => out.push("foreground".into()),
        "adbagent_shot" => {
            out.push("shot".into());
            push_opt(&mut out, args, "out", "--out");
        }
        "adbagent_ui_dump" => {
            out.push("ui".into());
            out.push("dump".into());
        }
        "adbagent_snapshot" => out.push("snapshot".into()),
        "adbagent_ui_list" => {
            out.push("ui".into());
            out.push("list".into());
            push_opt(&mut out, args, "text", "--text");
            push_opt(&mut out, args, "id", "--id");
            push_opt(&mut out, args, "desc", "--desc");
            if arg_bool(args, "clickable") {
                out.push("--clickable".into());
            }
            if arg_bool(args, "all") {
                out.push("--all".into());
            }
        }
        "adbagent_ui_tap" => {
            out.push("ui".into());
            out.push("tap".into());
            for (key, flag) in [
                ("text", "--text"),
                ("id", "--id"),
                ("desc", "--desc"),
                ("ref", "--ref"),
                ("verify_id", "--verify-id"),
                ("verify_text", "--verify-text"),
            ] {
                push_opt(&mut out, args, key, flag);
            }
            if let Some(v) = arg_num(args, "wait") {
                out.extend(["--wait".into(), v.to_string()]);
            }
            if arg_bool(args, "allow_nonclickable") {
                out.push("--allow-nonclickable".into());
            }
        }
        "adbagent_wait" => {
            out.push("wait".into());
            for (key, flag) in [
                ("text", "--text"),
                ("id", "--id"),
                ("desc", "--desc"),
                ("package", "--package"),
                ("activity", "--activity"),
                ("logcat", "--logcat"),
            ] {
                push_opt(&mut out, args, key, flag);
            }
            if arg_bool(args, "gone") {
                out.push("--gone".into());
            }
            if let Some(v) = arg_num(args, "timeout") {
                out.extend(["--timeout".into(), v.to_string()]);
            }
            if let Some(v) = arg_num(args, "interval_ms") {
                out.extend(["--interval-ms".into(), (v as u64).to_string()]);
            }
        }
        "adbagent_app_start" => {
            out.push("app".into());
            out.push("start".into());
            out.push(require_str(args, "component")?);
            if arg_bool(args, "verify") {
                out.push("--verify".into());
            }
            if let Some(v) = arg_num(args, "timeout") {
                out.extend(["--timeout".into(), (v as u64).to_string()]);
            }
        }
        "adbagent_app_install" => {
            out.push("app".into());
            out.push("install".into());
            out.push(require_str(args, "apk")?);
            if arg_bool(args, "no_reinstall") {
                out.push("--no-reinstall".into());
            }
            if let Some(v) = arg_num(args, "timeout") {
                out.extend(["--timeout".into(), (v as u64).to_string()]);
            }
        }
        "adbagent_app_stop" => {
            out.push("app".into());
            out.push("stop".into());
            out.push(require_str(args, "package")?);
        }
        "adbagent_app_clear" => {
            out.push("app".into());
            out.push("clear".into());
            out.push(require_str(args, "package")?);
        }
        "adbagent_app_list" => {
            out.push("app".into());
            out.push("list".into());
            push_opt(&mut out, args, "filter", "--filter");
        }
        "adbagent_app_grant" | "adbagent_app_revoke" => {
            out.push("app".into());
            out.push(if name == "adbagent_app_grant" {
                "grant".into()
            } else {
                "revoke".into()
            });
            out.push(require_str(args, "package")?);
            out.push(require_str(args, "permission")?);
        }
        "adbagent_app_perms" => {
            out.push("app".into());
            out.push("perms".into());
            out.push(require_str(args, "package")?);
        }
        "adbagent_input_text" => {
            out.push("input".into());
            out.push("text".into());
            out.push(require_str(args, "text")?);
            push_opt(&mut out, args, "focus_id", "--focus-id");
            push_opt(&mut out, args, "verify_id", "--verify-id");
            push_opt(&mut out, args, "verify_text", "--verify-text");
            if arg_bool(args, "keep_clipboard") {
                out.push("--keep-clipboard".into());
            }
        }
        "adbagent_input_key" => {
            out.push("input".into());
            out.push("key".into());
            out.push(require_str(args, "key")?);
        }
        "adbagent_input_swipe" => {
            out.push("input".into());
            out.push("swipe".into());
            for key in ["x1", "y1", "x2", "y2"] {
                let v = arg_num(args, key)
                    .ok_or_else(|| AppError::new("mcp", format!("{key} is required")))?;
                out.push((v as i64).to_string());
            }
            if let Some(v) = arg_num(args, "duration_ms") {
                out.extend(["--duration-ms".into(), (v as u64).to_string()]);
            }
        }
        "adbagent_settings_get" | "adbagent_settings_delete" => {
            out.push("settings".into());
            out.push(if name == "adbagent_settings_get" {
                "get".into()
            } else {
                "delete".into()
            });
            out.push(require_str(args, "namespace")?);
            out.push(require_str(args, "key")?);
        }
        "adbagent_settings_put" => {
            out.push("settings".into());
            out.push("put".into());
            out.push(require_str(args, "namespace")?);
            out.push(require_str(args, "key")?);
            out.push(require_str(args, "value")?);
        }
        "adbagent_logcat" => {
            out.push("logcat".into());
            if let Some(v) = arg_num(args, "lines") {
                out.extend(["--lines".into(), (v as usize).to_string()]);
            }
            push_opt(&mut out, args, "grep", "--grep");
            if arg_bool(args, "ignore_case") {
                out.push("--ignore-case".into());
            }
            if arg_bool(args, "crash") {
                out.push("--crash".into());
            }
            if arg_bool(args, "clear") {
                out.push("--clear".into());
            }
        }
        "adbagent_intent" => {
            out.push("intent".into());
            out.push(require_str(args, "action")?);
            push_opt(&mut out, args, "data", "--data");
            push_opt(&mut out, args, "component", "--component");
            push_opt(&mut out, args, "package", "--package");
            if arg_bool(args, "verify") {
                out.push("--verify".into());
            }
            if let Some(v) = arg_num(args, "timeout") {
                out.extend(["--timeout".into(), (v as u64).to_string()]);
            }
        }
        "adbagent_push" => {
            out.push("push".into());
            out.push(require_str(args, "local")?);
            out.push(require_str(args, "remote")?);
        }
        "adbagent_pull" => {
            out.push("pull".into());
            out.push(require_str(args, "remote")?);
            out.push(require_str(args, "local")?);
        }
        "adbagent_exec" => {
            let cmds: Vec<String> = args
                .get("command")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if cmds.is_empty() {
                return Err(AppError::new("mcp", "command is required"));
            }
            out.push("exec".into());
            if let Some(v) = arg_num(args, "timeout") {
                out.extend(["--timeout".into(), (v as u64).to_string()]);
            }
            out.push("--".into());
            out.extend(cmds);
        }
        "adbagent_rpc_list" => {
            out.push("rpc".into());
            out.push("list".into());
        }
        "adbagent_rpc_ping" => {
            out.push("rpc".into());
            out.push("call".into());
            out.push("ping".into());
        }
        "adbagent_rpc_call" => {
            out.push("rpc".into());
            out.push("call".into());
            if let Some(v) = arg_num(args, "timeout") {
                out.extend(["--timeout".into(), (v as u64).to_string()]);
            }
            out.push(require_str(args, "method")?);
            if let Some(obj) = args.get("params").and_then(Value::as_object) {
                for (key, value) in obj {
                    let text = match value {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    out.push(format!("{key}={text}"));
                }
            }
        }
        other => return Err(AppError::new("mcp", format!("unknown MCP tool: {other}"))),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry;

    #[test]
    fn every_registered_mcp_tool_maps_to_cli_args() {
        let args = json!({
            "out": "/tmp/x.png", "text": "ok", "id": "a:id", "desc": "d",
            "component": "com.example/.Main", "apk": "/tmp/a.apk",
            "package": "com.example", "permission": "android.permission.CAMERA",
            "key": "k", "namespace": "global", "value": "1",
            "local": "/tmp/a", "remote": "/data/local/tmp/a",
            "action": "android.intent.action.VIEW", "command": ["id"],
            "method": "ping", "params": {"x": 1}, "x1": 1, "y1": 2, "x2": 3, "y2": 4
        });
        for tool in registry::mcp_tools() {
            let out = build_cli_args(&tool.name, &args)
                .unwrap_or_else(|e| panic!("{}: {}", tool.name, e.message));
            assert_eq!(out[0], "--json", "{}", tool.name);
            assert!(out.len() >= 2, "{}", tool.name);
        }
    }

    #[test]
    fn wait_tool_builds_flags() {
        let out = build_cli_args(
            "adbagent_wait",
            &json!({"text": "Continue", "gone": true, "timeout": 5, "interval_ms": 200}),
        )
        .unwrap();
        assert_eq!(
            out,
            vec![
                "--json",
                "wait",
                "--text",
                "Continue",
                "--gone",
                "--timeout",
                "5",
                "--interval-ms",
                "200"
            ]
        );
    }

    #[test]
    fn resources_and_prompts_are_declared() {
        let resources = resource_list();
        assert!(resources
            .iter()
            .any(|r| r["uri"] == "adbagent://capabilities"));
        let prompts = prompt_list();
        assert!(prompts.iter().any(|p| p["name"] == "ui_flow"));
        let annotations = tool_annotations("read", "x");
        assert_eq!(annotations["readOnlyHint"], true);
        assert_eq!(
            tool_annotations("destructive", "x")["destructiveHint"],
            true
        );
    }

    #[test]
    fn exec_places_timeout_before_command() {
        let out =
            build_cli_args("adbagent_exec", &json!({"command": ["id"], "timeout": 9})).unwrap();
        assert_eq!(out, vec!["--json", "exec", "--timeout", "9", "--", "id"]);
    }
}
