use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct McpTool {
    pub name: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Capability {
    pub id: &'static str,
    pub summary: &'static str,
    pub effect: &'static str,
    pub backends: Vec<&'static str>,
    pub args: &'static str,
    pub probe_checks: Vec<&'static str>,
    pub verification: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpTool>,
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn tool(name: &str, properties: Value, required: &[&str]) -> Option<McpTool> {
    Some(McpTool {
        name: name.to_string(),
        input_schema: schema(properties, required),
    })
}

pub fn capabilities() -> Vec<Capability> {
    vec![
        Capability {
            id: "devices",
            summary: "List adb devices and their state",
            effect: "read",
            backends: vec!["adb"],
            args: "",
            probe_checks: vec![],
            verification: "adb devices -l",
            mcp: tool("adbagent_devices", json!({}), &[]),
        },
        Capability {
            id: "doctor",
            summary: "Show adb, device, identity and probe summary",
            effect: "read",
            backends: vec!["adb", "shell", "rpc"],
            args: "--json",
            probe_checks: vec!["shell.uid", "shell.commands"],
            verification: "real device: ok=true with device; exit 1 without",
            mcp: None,
        },
        Capability {
            id: "probe",
            summary: "Run the real capability matrix",
            effect: "read",
            backends: vec!["adb", "shell", "rpc"],
            args: "[--no-write]",
            probe_checks: vec!["shell.uid"],
            verification: "probe output checks array",
            mcp: None,
        },
        Capability {
            id: "shot",
            summary: "Capture a PNG screenshot",
            effect: "read",
            backends: vec!["adb"],
            args: "[--out PATH]",
            probe_checks: vec!["screencap"],
            verification: "PNG magic + dimensions; real device pass",
            mcp: tool("adbagent_shot", json!({"out": {"type": "string"}}), &[]),
        },
        Capability {
            id: "foreground",
            summary: "Read the foreground package and activity",
            effect: "read",
            backends: vec!["shell"],
            args: "",
            probe_checks: vec![],
            verification: "dumpsys activity activities; real device pass",
            mcp: tool("adbagent_foreground", json!({}), &[]),
        },
        Capability {
            id: "snapshot",
            summary: "Compact UI snapshot with stable element refs (eN@fingerprint); take one before ref-based actions",
            effect: "read",
            backends: vec!["shell"],
            args: "",
            probe_checks: vec!["uiautomator.dump"],
            verification: "real device snapshot; ref carries screen fingerprint",
            mcp: tool("adbagent_snapshot", json!({}), &[]),
        },
        Capability {
            id: "ui.dump",
            summary: "Dump parsed UI hierarchy nodes",
            effect: "read",
            backends: vec!["shell"],
            args: "",
            probe_checks: vec!["uiautomator.dump"],
            verification: "uiautomator dump XML parsed by roxmltree",
            mcp: tool("adbagent_ui_dump", json!({}), &[]),
        },
        Capability {
            id: "ui.list",
            summary: "List meaningful UI nodes with filters",
            effect: "read",
            backends: vec!["shell"],
            args: "[--text T|--id ID|--desc D|--clickable|--all]",
            probe_checks: vec!["uiautomator.dump"],
            verification: "real device list; clickable filter",
            mcp: tool(
                "adbagent_ui_list",
                json!({
                    "text": {"type": "string"},
                    "id": {"type": "string"},
                    "desc": {"type": "string"},
                    "clickable": {"type": "boolean"},
                    "all": {"type": "boolean"}
                }),
                &[],
            ),
        },
        Capability {
            id: "ui.tap",
            summary: "Tap a clickable UI node, optionally verify a counter/text change",
            effect: "write",
            backends: vec!["shell"],
            args: "(--text T|--id ID|--desc D) [--wait SECS] [--verify-id ID --verify-text T] [--allow-nonclickable]",
            probe_checks: vec!["uiautomator.dump"],
            verification: "verified by before/after UI assertion in --verify-id",
            mcp: tool(
                "adbagent_ui_tap",
                json!({
                    "text": {"type": "string"},
                    "id": {"type": "string"},
                    "desc": {"type": "string"},
                    "wait": {"type": "number"},
                    "verify_id": {"type": "string"},
                    "verify_text": {"type": "string"},
                    "allow_nonclickable": {"type": "boolean"},
                    "ref": {"type": "string"}
                }),
                &[],
            ),
        },
        Capability {
            id: "input.text",
            summary: "Type ASCII or Unicode text into the focused field",
            effect: "write",
            backends: vec!["shell", "rpc"],
            args: "<text> [--focus-id ID] [--verify-id ID --verify-text T] [--keep-clipboard]",
            probe_checks: vec!["rpc.clipboard_set", "rpc.clipboard_get"],
            verification: "ASCII and Unicode clipboard input verified",
            mcp: tool(
                "adbagent_input_text",
                json!({
                    "text": {"type": "string"},
                    "focus_id": {"type": "string"},
                    "verify_id": {"type": "string"},
                    "verify_text": {"type": "string"},
                    "keep_clipboard": {"type": "boolean"}
                }),
                &["text"],
            ),
        },
        Capability {
            id: "input.key",
            summary: "Send an Android keyevent",
            effect: "write",
            backends: vec!["shell"],
            args: "<key>",
            probe_checks: vec!["shell.commands"],
            verification: "input command present; gesture tested on device",
            mcp: tool("adbagent_input_key", json!({"key": {"type": "string"}}), &["key"]),
        },
        Capability {
            id: "input.swipe",
            summary: "Send a swipe gesture",
            effect: "write",
            backends: vec!["shell"],
            args: "<x1> <y1> <x2> <y2> [--duration-ms N]",
            probe_checks: vec!["shell.commands"],
            verification: "input command present; gesture tested on device",
            mcp: tool("adbagent_input_swipe", json!({"x1": {"type": "integer"}, "y1": {"type": "integer"}, "x2": {"type": "integer"}, "y2": {"type": "integer"}, "duration_ms": {"type": "integer"}}), &["x1", "y1", "x2", "y2"]),
        },
        Capability {
            id: "settings.get",
            summary: "Read one Android setting",
            effect: "read",
            backends: vec!["shell"],
            args: "<namespace> <key>",
            probe_checks: vec!["settings.get"],
            verification: "real device pass",
            mcp: tool("adbagent_settings_get", json!({"namespace": {"type": "string"}, "key": {"type": "string"}}), &["namespace", "key"]),
        },
        Capability {
            id: "settings.put",
            summary: "Write one Android setting and compare before/after",
            effect: "write",
            backends: vec!["shell"],
            args: "<namespace> <key> <value>",
            probe_checks: vec!["settings.write"],
            verification: "uid 2000 blocked by tested ROM: WRITE_SECURE_SETTINGS",
            mcp: tool("adbagent_settings_put", json!({"namespace": {"type": "string"}, "key": {"type": "string"}, "value": {"type": "string"}}), &["namespace", "key", "value"]),
        },
        Capability {
            id: "settings.delete",
            summary: "Delete one Android setting and compare before/after",
            effect: "destructive",
            backends: vec!["shell"],
            args: "<namespace> <key>",
            probe_checks: vec!["settings.write"],
            verification: "uid 2000 blocked by tested ROM: WRITE_SECURE_SETTINGS",
            mcp: tool("adbagent_settings_delete", json!({"namespace": {"type": "string"}, "key": {"type": "string"}}), &["namespace", "key"]),
        },
        Capability {
            id: "wait",
            summary: "Wait until UI text/id/desc, foreground package/activity, or a logcat pattern appears (or disappears)",
            effect: "read",
            backends: vec!["shell"],
            args: "(--text T|--id ID|--desc D|--package P|--activity A|--logcat RE) [--gone] [--timeout SECS] [--interval-ms N]",
            probe_checks: vec!["uiautomator.dump"],
            verification: "real device wait for current foreground; timeout exits 1",
            mcp: tool(
                "adbagent_wait",
                json!({
                    "text": {"type": "string"},
                    "id": {"type": "string"},
                    "desc": {"type": "string"},
                    "package": {"type": "string"},
                    "activity": {"type": "string"},
                    "logcat": {"type": "string"},
                    "gone": {"type": "boolean"},
                    "timeout": {"type": "number"},
                    "interval_ms": {"type": "integer"}
                }),
                &[],
            ),
        },
        Capability {
            id: "logcat",
            summary: "Dump and filter logcat",
            effect: "read",
            backends: vec!["shell"],
            args: "[--lines N] [--grep RE] [--crash] [--clear]",
            probe_checks: vec!["logcat"],
            verification: "real device pass; crash trigger not yet tested",
            mcp: tool("adbagent_logcat", json!({"lines": {"type": "integer"}, "grep": {"type": "string"}, "ignore_case": {"type": "boolean"}, "crash": {"type": "boolean"}, "clear": {"type": "boolean"}}), &[]),
        },
        Capability {
            id: "app.install",
            summary: "Install an APK with streamed and push+pm fallback",
            effect: "write",
            backends: vec!["adb", "shell"],
            args: "<apk> [--no-reinstall]",
            probe_checks: vec!["pm.list"],
            verification: "install verified; push+pm fallback implemented",
            mcp: tool("adbagent_app_install", json!({"apk": {"type": "string"}, "no_reinstall": {"type": "boolean"}, "timeout": {"type": "integer"}}), &["apk"]),
        },
        Capability {
            id: "app.start",
            summary: "Start an app and optionally verify foreground + first screen",
            effect: "write",
            backends: vec!["shell"],
            args: "<pkg[.Activity]> [--verify]",
            probe_checks: vec!["uiautomator.dump"],
            verification: "foreground and first screen verified",
            mcp: tool(
                "adbagent_app_start",
                json!({
                    "component": {"type": "string"},
                    "verify": {"type": "boolean"}
                }),
                &["component"],
            ),
        },
        Capability {
            id: "app.stop",
            summary: "Force-stop an app",
            effect: "write",
            backends: vec!["shell"],
            args: "<package>",
            probe_checks: vec!["shell.commands"],
            verification: "stop verified",
            mcp: tool("adbagent_app_stop", json!({"package": {"type": "string"}}), &["package"]),
        },
        Capability {
            id: "app.clear",
            summary: "Clear an app's data",
            effect: "destructive",
            backends: vec!["shell"],
            args: "<package>",
            probe_checks: vec!["shell.commands"],
            verification: "uid 2000 blocked by tested ROM: CLEAR_APP_USER_DATA",
            mcp: tool("adbagent_app_clear", json!({"package": {"type": "string"}}), &["package"]),
        },
        Capability {
            id: "app.list",
            summary: "List installed packages",
            effect: "read",
            backends: vec!["shell"],
            args: "[--filter TEXT]",
            probe_checks: vec!["pm.list"],
            verification: "real device pass",
            mcp: tool("adbagent_app_list", json!({"filter": {"type": "string"}}), &[]),
        },
        Capability {
            id: "app.grant",
            summary: "Grant a runtime permission and verify state",
            effect: "write",
            backends: vec!["shell"],
            args: "<package> <permission>",
            probe_checks: vec!["shell.commands"],
            verification: "uid 2000 blocked by tested ROM: GRANT_RUNTIME_PERMISSIONS",
            mcp: tool("adbagent_app_grant", json!({"package": {"type": "string"}, "permission": {"type": "string"}}), &["package", "permission"]),
        },
        Capability {
            id: "app.revoke",
            summary: "Revoke a runtime permission and verify state",
            effect: "write",
            backends: vec!["shell"],
            args: "<package> <permission>",
            probe_checks: vec!["shell.commands"],
            verification: "uid 2000 blocked by tested ROM: REVOKE_RUNTIME_PERMISSIONS",
            mcp: tool("adbagent_app_revoke", json!({"package": {"type": "string"}, "permission": {"type": "string"}}), &["package", "permission"]),
        },
        Capability {
            id: "app.perms",
            summary: "Read exact granted state for package permissions",
            effect: "read",
            backends: vec!["shell"],
            args: "<package>",
            probe_checks: vec!["shell.commands"],
            verification: "package permission state parsed exactly",
            mcp: tool("adbagent_app_perms", json!({"package": {"type": "string"}}), &["package"]),
        },
        Capability {
            id: "intent",
            summary: "Send an Intent and parse the target Activity",
            effect: "write",
            backends: vec!["shell"],
            args: "<action> [--data URI] [--component C] [--package P] [--verify]",
            probe_checks: vec!["shell.commands"],
            verification: "explicit component verified; deep link not yet verified",
            mcp: tool("adbagent_intent", json!({"action": {"type": "string"}, "data": {"type": "string"}, "component": {"type": "string"}, "package": {"type": "string"}, "verify": {"type": "boolean"}, "timeout": {"type": "integer"}}), &["action"]),
        },
        Capability {
            id: "push",
            summary: "Push a file and verify SHA-256",
            effect: "write",
            backends: vec!["adb", "shell"],
            args: "<local> <remote>",
            probe_checks: vec!["shell.commands"],
            verification: "real device SHA-256 match",
            mcp: tool("adbagent_push", json!({"local": {"type": "string"}, "remote": {"type": "string"}}), &["local", "remote"]),
        },
        Capability {
            id: "pull",
            summary: "Pull a file and verify SHA-256",
            effect: "read",
            backends: vec!["adb", "shell"],
            args: "<remote> <local>",
            probe_checks: vec!["shell.commands"],
            verification: "real device SHA-256 match",
            mcp: tool("adbagent_pull", json!({"remote": {"type": "string"}, "local": {"type": "string"}}), &["remote", "local"]),
        },
        Capability {
            id: "exec",
            summary: "Run an arbitrary remote shell command",
            effect: "destructive",
            backends: vec!["shell"],
            args: "<command...>",
            probe_checks: vec!["shell.uid", "shell.commands"],
            verification: "real device shell pass",
            mcp: tool("adbagent_exec", json!({"command": {"type": "array", "items": {"type": "string"}}, "timeout": {"type": "integer"}}), &["command"]),
        },
        Capability {
            id: "rpc.list",
            summary: "List app_process RPC methods",
            effect: "read",
            backends: vec!["rpc"],
            args: "",
            probe_checks: vec!["rpc.agent"],
            verification: "real device uid=2000",
            mcp: tool("adbagent_rpc_list", json!({}), &[]),
        },
        Capability {
            id: "rpc.call",
            summary: "Call one app_process RPC method",
            effect: "write",
            backends: vec!["rpc"],
            args: "<method> [key=value...]",
            probe_checks: vec!["rpc.agent"],
            verification: "real device methods; settings blocked",
            mcp: tool("adbagent_rpc_call", json!({"method": {"type": "string"}, "params": {"type": "object"}, "timeout": {"type": "integer"}}), &["method"]),
        },
        Capability {
            id: "rpc.ping",
            summary: "Ping the app_process RPC agent",
            effect: "read",
            backends: vec!["rpc"],
            args: "",
            probe_checks: vec!["rpc.ping"],
            verification: "real device uid=2000 sdk=31",
            mcp: tool("adbagent_rpc_ping", json!({}), &[]),
        },
        Capability {
            id: "rpc.bench",
            summary: "Compare one-shot and persistent RPC latency",
            effect: "read",
            backends: vec!["rpc"],
            args: "[--count N]",
            probe_checks: vec!["rpc.ping"],
            verification: "measured on real device",
            mcp: None,
        },
        Capability {
            id: "capabilities",
            summary: "Return the machine-readable capability registry",
            effect: "read",
            backends: vec!["none"],
            args: "[--probe]",
            probe_checks: vec![],
            verification: "registry schema 1.0; unique ids validated by tests",
            mcp: None,
        },
        Capability {
            id: "mcp",
            summary: "Serve MCP over stdio (initialize, tools/list, tools/call)",
            effect: "read",
            backends: vec!["mcp"],
            args: "",
            probe_checks: vec![],
            verification: "fake client initialize/tools/list/tools/call; real device calls",
            mcp: None,
        },
    ]
}

pub fn capability(id: &str) -> Option<Capability> {
    capabilities().into_iter().find(|c| c.id == id)
}

pub fn mcp_tools() -> Vec<McpTool> {
    capabilities().into_iter().filter_map(|c| c.mcp).collect()
}

pub fn effect_for_id(id: &str) -> &'static str {
    capability(id).map(|c| c.effect).unwrap_or("write")
}

pub fn effect_for_mcp_tool(name: &str) -> &'static str {
    capabilities()
        .into_iter()
        .find(|c| c.mcp.as_ref().map(|m| m.name.as_str()) == Some(name))
        .map(|c| c.effect)
        .unwrap_or("write")
}

pub fn status(cap: &Capability, probe_status: &BTreeMap<String, String>) -> String {
    if cap.probe_checks.is_empty() {
        return "unknown".to_string();
    }
    let mut saw_blocked = false;
    let mut all_pass = true;
    for check in &cap.probe_checks {
        match probe_status.get(*check).map(String::as_str) {
            Some("pass") => {}
            Some("blocked") => {
                saw_blocked = true;
                all_pass = false;
            }
            Some("fail") => return "fail".to_string(),
            _ => {
                all_pass = false;
            }
        }
    }
    if all_pass {
        "pass".to_string()
    } else if saw_blocked {
        "blocked".to_string()
    } else {
        "unknown".to_string()
    }
}

pub fn valid_effect(effect: &str) -> bool {
    matches!(effect, "read" | "write" | "destructive")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_effects_valid() {
        let caps = capabilities();
        let mut ids = HashSet::new();
        for c in &caps {
            assert!(ids.insert(c.id), "duplicate capability id: {}", c.id);
            assert!(
                valid_effect(c.effect),
                "invalid effect {} for {}",
                c.effect,
                c.id
            );
            assert!(!c.summary.is_empty());
        }
    }

    #[test]
    fn mcp_tools_have_valid_schemas_and_unique_names() {
        let tools = mcp_tools();
        let mut names = HashSet::new();
        for t in &tools {
            assert!(names.insert(t.name.clone()), "duplicate tool {}", t.name);
            assert_eq!(t.input_schema["type"], "object");
            assert!(t.input_schema["properties"].is_object());
        }
        assert!(tools.len() >= 8);
    }

    #[test]
    fn status_aggregates_checks() {
        let mut map = BTreeMap::new();
        map.insert("a".to_string(), "pass".to_string());
        let cap = Capability {
            id: "x",
            summary: "x",
            effect: "read",
            backends: vec![],
            args: "",
            probe_checks: vec!["a"],
            verification: "",
            mcp: None,
        };
        assert_eq!(status(&cap, &map), "pass");
        map.insert("a".to_string(), "blocked".to_string());
        assert_eq!(status(&cap, &map), "blocked");
        map.remove("a");
        assert_eq!(status(&cap, &map), "unknown");
    }
}
