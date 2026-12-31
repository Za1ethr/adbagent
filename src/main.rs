use adbagent::adb::{shell_quote, Adb, CmdOutput};
use adbagent::audit::{self, AuditRecord};
use adbagent::probe;
use adbagent::rpc;
use adbagent::rpc_session;
use adbagent::state;
use adbagent::ui::{
    clickable_ancestor, extract_xml, filter_nodes, find_node_index, parse_nodes, resolve_ref,
    snapshot_entries, snapshot_fingerprint, UiQuery,
};
use adbagent::{mcp, registry, AppError, Result};
use clap::{Parser, Subcommand};
use regex::RegexBuilder;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "adbagent",
    version,
    about = "General ADB + AI capability layer"
)]
struct Cli {
    /// Path to the adb binary
    #[arg(long, global = true, env = "ADBAGENT_ADB")]
    adb: Option<String>,
    /// adb server host (-H)
    #[arg(long, global = true, env = "ADBAGENT_HOST")]
    host: Option<String>,
    /// adb server port (-P)
    #[arg(long, global = true, env = "ADBAGENT_PORT")]
    port: Option<u16>,
    /// Device serial (-s); defaults to the only online device
    #[arg(long, short = 's', global = true, env = "ADBAGENT_SERIAL")]
    serial: Option<String>,
    /// Structured JSON output
    #[arg(long, global = true)]
    json: bool,
    /// Print the planned operation without touching the device
    #[arg(long, global = true)]
    dry_run: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show adb, device, and identity status
    Doctor,
    /// List adb devices
    Devices,
    /// Pair with Android wireless debugging
    Pair { addr: String, code: String },
    /// Connect to a wireless debugging port
    Connect { addr: String },
    /// Disconnect one address, or all transports
    Disconnect { addr: Option<String> },
    /// Probe what this device/ROM actually permits
    Probe {
        /// Skip the settings-write probe
        #[arg(long)]
        no_write: bool,
    },
    /// Run a remote shell command
    Exec {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// Show the foreground package/activity
    Foreground,
    /// Capture a PNG screenshot
    Shot {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Send an Intent and optionally verify the resulting screen
    Intent {
        action: String,
        #[arg(long)]
        data: Option<String>,
        #[arg(long)]
        component: Option<String>,
        #[arg(long)]
        package: Option<String>,
        #[arg(long)]
        verify: bool,
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Send input events / text
    Input {
        #[command(subcommand)]
        cmd: InputCmd,
    },
    /// Run the app_process RPC agent
    Rpc {
        #[command(subcommand)]
        cmd: RpcCmd,
    },
    /// Push a file and verify SHA-256
    Push { local: String, remote: String },
    /// Pull a file and verify SHA-256
    Pull { remote: String, local: String },
    /// Inspect and act on the UI tree
    Ui {
        #[command(subcommand)]
        cmd: UiCmd,
    },
    /// Compact UI snapshot with element refs (eN@fingerprint)
    Snapshot,
    /// Read or write Android settings
    Settings {
        #[command(subcommand)]
        cmd: SettingsCmd,
    },
    /// Dump or filter logcat
    Logcat {
        #[arg(long, default_value_t = 200)]
        lines: usize,
        #[arg(long)]
        grep: Option<String>,
        #[arg(long)]
        ignore_case: bool,
        #[arg(long)]
        crash: bool,
        #[arg(long)]
        clear: bool,
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Wait until a condition holds (UI text/id/desc, foreground, or logcat)
    Wait {
        #[arg(long)]
        text: Option<String>,
        #[arg(long = "id")]
        resource_id: Option<String>,
        #[arg(long)]
        desc: Option<String>,
        #[arg(long)]
        package: Option<String>,
        #[arg(long)]
        activity: Option<String>,
        /// Wait for logcat lines written after the wait starts
        #[arg(long)]
        logcat: Option<String>,
        /// Match when the condition is absent instead of present
        #[arg(long)]
        gone: bool,
        /// Seconds to keep polling
        #[arg(long, default_value_t = 30.0)]
        timeout: f64,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
    },
    /// Install and control apps
    App {
        #[command(subcommand)]
        cmd: AppCmd,
    },
    /// Return the machine-readable capability registry
    Capabilities {
        /// Refresh statuses by running the real probe
        #[arg(long)]
        probe: bool,
    },
    /// Serve MCP JSON-RPC 2.0 over stdio
    Mcp,
}

#[derive(Subcommand)]
enum UiCmd {
    /// Dump parsed UI hierarchy nodes
    Dump,
    /// List meaningful UI nodes
    List {
        #[arg(long)]
        text: Option<String>,
        #[arg(long = "id")]
        resource_id: Option<String>,
        #[arg(long)]
        desc: Option<String>,
        #[arg(long)]
        clickable: bool,
        /// Include empty container nodes
        #[arg(long)]
        all: bool,
    },
    /// Tap a node by text, resource id, or content description
    Tap {
        #[arg(long)]
        text: Option<String>,
        #[arg(long = "id")]
        resource_id: Option<String>,
        #[arg(long)]
        desc: Option<String>,
        /// Seconds to wait for the node
        #[arg(long, default_value_t = 0.0)]
        wait: f64,
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
        /// Tap a snapshot ref (eN@fingerprint); refuses if the screen changed
        #[arg(long = "ref")]
        node_ref: Option<String>,
        /// Tap a non-clickable match anyway (reported as unverified)
        #[arg(long)]
        allow_nonclickable: bool,
        /// After tapping, poll this resource-id for a text change/expected value
        #[arg(long)]
        verify_id: Option<String>,
        /// Expected text for --verify-id (default: any change)
        #[arg(long)]
        verify_text: Option<String>,
        /// Seconds to poll the verification node after tapping
        #[arg(long, default_value_t = 3.0)]
        verify_wait: f64,
    },
}

#[derive(Subcommand)]
enum InputCmd {
    /// Type text into the focused field (ASCII via input, Unicode via clipboard paste)
    Text {
        text: String,
        /// auto | input | clipboard
        #[arg(long, default_value = "auto")]
        method: String,
        /// Tap this resource-id first to focus the field
        #[arg(long)]
        focus_id: Option<String>,
        /// After typing, poll this resource-id and require exact text
        #[arg(long)]
        verify_id: Option<String>,
        #[arg(long)]
        verify_text: Option<String>,
        #[arg(long, default_value_t = 3.0)]
        verify_wait: f64,
        /// Keep the pasted text in the clipboard instead of restoring the old value
        #[arg(long)]
        keep_clipboard: bool,
    },
    /// Send a keyevent
    Key { key: String },
    /// Send a swipe gesture
    Swipe {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        #[arg(long, default_value_t = 300)]
        duration_ms: u32,
    },
}

#[derive(Subcommand)]
enum RpcCmd {
    /// List RPC methods and the agent's uid
    List,
    /// Call one RPC method with key=value parameters
    Call {
        method: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        params: Vec<String>,
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Measure one-shot vs persistent-session ping latency
    Bench {
        #[arg(long, default_value_t = 10)]
        count: usize,
        #[arg(long, default_value = "ping")]
        method: String,
    },
}

#[derive(Subcommand)]
enum SettingsCmd {
    Get {
        namespace: String,
        key: String,
    },
    Put {
        namespace: String,
        key: String,
        value: String,
    },
    Delete {
        namespace: String,
        key: String,
    },
}

#[derive(Subcommand)]
enum AppCmd {
    Install {
        apk: String,
        #[arg(long)]
        no_reinstall: bool,
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    Start {
        /// package/Activity, or just a package to resolve its launcher
        component: String,
        #[arg(long)]
        verify: bool,
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    Stop {
        package: String,
    },
    Clear {
        package: String,
    },
    List {
        #[arg(long)]
        filter: Option<String>,
    },
    Grant {
        package: String,
        permission: String,
    },
    Revoke {
        package: String,
        permission: String,
    },
    Perms {
        package: String,
    },
}

fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": false,
                        "error": { "kind": e.kind, "message": e.message }
                    }))
                    .unwrap()
                );
            } else {
                eprintln!("error: {e}");
            }
            std::process::exit(1);
        }
    }
}

fn cmd_cap_id(cmd: &Cmd) -> &'static str {
    match cmd {
        Cmd::Doctor => "doctor",
        Cmd::Devices => "devices",
        Cmd::Pair { .. } => "pair",
        Cmd::Connect { .. } => "connect",
        Cmd::Disconnect { .. } => "disconnect",
        Cmd::Probe { .. } => "probe",
        Cmd::Exec { .. } => "exec",
        Cmd::Foreground => "foreground",
        Cmd::Shot { .. } => "shot",
        Cmd::Intent { .. } => "intent",
        Cmd::Input { cmd } => match cmd {
            InputCmd::Text { .. } => "input.text",
            InputCmd::Key { .. } => "input.key",
            InputCmd::Swipe { .. } => "input.swipe",
        },
        Cmd::Rpc { cmd } => match cmd {
            RpcCmd::List => "rpc.list",
            RpcCmd::Call { .. } => "rpc.call",
            RpcCmd::Bench { .. } => "rpc.bench",
        },
        Cmd::Push { .. } => "push",
        Cmd::Pull { .. } => "pull",
        Cmd::Ui { cmd } => match cmd {
            UiCmd::Dump => "ui.dump",
            UiCmd::List { .. } => "ui.list",
            UiCmd::Tap { .. } => "ui.tap",
        },
        Cmd::Snapshot => "snapshot",
        Cmd::Settings { cmd } => match cmd {
            SettingsCmd::Get { .. } => "settings.get",
            SettingsCmd::Put { .. } => "settings.put",
            SettingsCmd::Delete { .. } => "settings.delete",
        },
        Cmd::Logcat { .. } => "logcat",
        Cmd::Wait { .. } => "wait",
        Cmd::App { cmd } => match cmd {
            AppCmd::Install { .. } => "app.install",
            AppCmd::Start { .. } => "app.start",
            AppCmd::Stop { .. } => "app.stop",
            AppCmd::Clear { .. } => "app.clear",
            AppCmd::List { .. } => "app.list",
            AppCmd::Grant { .. } => "app.grant",
            AppCmd::Revoke { .. } => "app.revoke",
            AppCmd::Perms { .. } => "app.perms",
        },
        Cmd::Capabilities { .. } => "capabilities",
        Cmd::Mcp => "mcp",
    }
}

fn cmd_audit_args(cmd: &Cmd) -> Value {
    match cmd {
        Cmd::Pair { addr, code } => json!({"addr": addr, "code": code}),
        Cmd::Connect { addr } => json!({"addr": addr}),
        Cmd::Disconnect { addr } => json!({"addr": addr}),
        Cmd::Exec { command, .. } => json!({"command": command.join(" ")}),
        Cmd::Shot { out, .. } => json!({"out": out.as_ref().map(|p| p.display().to_string())}),
        Cmd::Intent {
            action,
            data,
            component,
            package,
            ..
        } => json!({
            "action": action, "data": data, "component": component, "package": package
        }),
        Cmd::Input { cmd } => match cmd {
            InputCmd::Text {
                text,
                method,
                focus_id,
                verify_id,
                verify_text,
                ..
            } => json!({
                "text": text, "method": method, "focus_id": focus_id,
                "verify_id": verify_id, "verify_text": verify_text
            }),
            InputCmd::Key { key } => json!({"key": key}),
            InputCmd::Swipe {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => json!({
                "x1": x1, "y1": y1, "x2": x2, "y2": y2, "duration_ms": duration_ms
            }),
        },
        Cmd::Rpc { cmd } => match cmd {
            RpcCmd::List => json!({}),
            RpcCmd::Call { method, params, .. } => {
                // RPC parameters may carry clipboard text, setting values, etc.
                // Keep only parameter names and hashes in the audit log.
                let redacted: Vec<Value> = params
                    .iter()
                    .map(|raw| match raw.split_once('=') {
                        Some((key, value)) => json!({
                            "key": key,
                            "hash": audit::hash_arg(value),
                        }),
                        None => json!({"raw": audit::hash_arg(raw)}),
                    })
                    .collect();
                json!({"method": method, "params": redacted})
            }
            RpcCmd::Bench { count, method } => json!({"count": count, "method": method}),
        },
        Cmd::Push { local, remote } => json!({"local": local, "remote": remote}),
        Cmd::Pull { remote, local } => json!({"remote": remote, "local": local}),
        Cmd::Ui { cmd } => match cmd {
            UiCmd::Dump => json!({}),
            UiCmd::List {
                text,
                resource_id,
                desc,
                clickable,
                all,
            } => json!({
                "text": text, "id": resource_id, "desc": desc,
                "clickable": clickable, "all": all
            }),
            UiCmd::Tap {
                text,
                resource_id,
                desc,
                wait,
                node_ref,
                verify_id,
                verify_text,
                allow_nonclickable,
                ..
            } => json!({
                "text": text, "id": resource_id, "desc": desc, "wait": wait,
                "ref": node_ref,
                "verify_id": verify_id, "verify_text": verify_text,
                "allow_nonclickable": allow_nonclickable
            }),
        },
        Cmd::Settings { cmd } => match cmd {
            SettingsCmd::Get { namespace, key } => json!({"namespace": namespace, "key": key}),
            SettingsCmd::Put {
                namespace,
                key,
                value,
            } => json!({
                "namespace": namespace, "key": key, "value": value
            }),
            SettingsCmd::Delete { namespace, key } => json!({"namespace": namespace, "key": key}),
        },
        Cmd::Logcat {
            lines,
            grep,
            crash,
            clear,
            ..
        } => json!({
            "lines": lines, "grep": grep, "crash": crash, "clear": clear
        }),
        Cmd::Wait {
            text,
            resource_id,
            desc,
            package,
            activity,
            logcat,
            gone,
            timeout,
            interval_ms,
        } => json!({
            "text": text, "id": resource_id, "desc": desc,
            "package": package, "activity": activity, "logcat": logcat,
            "gone": gone, "timeout": timeout, "interval_ms": interval_ms
        }),
        Cmd::App { cmd } => match cmd {
            AppCmd::Install {
                apk, no_reinstall, ..
            } => json!({"apk": apk, "no_reinstall": no_reinstall}),
            AppCmd::Start {
                component, verify, ..
            } => json!({"component": component, "verify": verify}),
            AppCmd::Stop { package } | AppCmd::Clear { package } => json!({"package": package}),
            AppCmd::List { filter } => json!({"filter": filter}),
            AppCmd::Grant {
                package,
                permission,
            }
            | AppCmd::Revoke {
                package,
                permission,
            } => json!({
                "package": package, "permission": permission
            }),
            AppCmd::Perms { package } => json!({"package": package}),
        },
        _ => json!({}),
    }
}

fn dry_run_plan(cmd: &Cmd) -> Result<Value> {
    let id = cmd_cap_id(cmd);
    let supported = matches!(
        cmd,
        Cmd::Settings {
            cmd: SettingsCmd::Put { .. } | SettingsCmd::Delete { .. }
        } | Cmd::App {
            cmd: AppCmd::Install { .. }
                | AppCmd::Clear { .. }
                | AppCmd::Stop { .. }
                | AppCmd::Grant { .. }
                | AppCmd::Revoke { .. }
        } | Cmd::Ui {
            cmd: UiCmd::Tap { .. }
        } | Cmd::Input {
            cmd: InputCmd::Text { .. } | InputCmd::Key { .. } | InputCmd::Swipe { .. }
        } | Cmd::Exec { .. }
            | Cmd::Intent { .. }
            | Cmd::Push { .. }
            | Cmd::Pull { .. }
    );
    if !supported {
        return Err(AppError::new(
            "dry-run",
            format!(
                "dry-run not supported for {id}; supported: settings put/delete, app install/clear/stop/grant/revoke, ui tap, input text/key/swipe, exec, intent, push/pull"
            ),
        ));
    }
    Ok(json!({
        "ok": true,
        "dry_run": true,
        "operation": id,
        "effect": registry::effect_for_id(id),
        "would_execute": cmd_audit_args(cmd),
    }))
}

fn run(cli: Cli) -> Result<i32> {
    let json = cli.json;
    let id = cmd_cap_id(&cli.cmd).to_string();
    let effect = registry::effect_for_id(&id).to_string();
    let args = audit::sanitize_value(&cmd_audit_args(&cli.cmd));
    let serial = cli
        .serial
        .clone()
        .or_else(|| state::load().ok().and_then(|s| s.last_address));
    let start = Instant::now();

    if cli.dry_run {
        let plan = dry_run_plan(&cli.cmd)?;
        if json {
            print_json(&plan);
        } else {
            println!("dry-run: {}", serde_json::to_string(&plan).unwrap());
        }
        audit::append(&AuditRecord {
            ts: audit::now_unix(),
            serial,
            operation: id,
            args,
            effect,
            ok: true,
            duration_ms: start.elapsed().as_millis() as u64,
            verified: None,
            error_kind: None,
            dry_run: true,
            source: "cli".to_string(),
        });
        return Ok(0);
    }

    if let Ok(mut guard) = LAST_RESULT.lock() {
        *guard = None;
    }
    let result = run_inner(cli);
    let duration_ms = start.elapsed().as_millis() as u64;
    let verified = LAST_RESULT.lock().ok().and_then(|g| {
        g.as_ref()
            .and_then(|v| v.get("verified"))
            .and_then(Value::as_bool)
    });
    let (ok, error_kind) = match &result {
        Ok(code) => (*code == 0, None),
        Err(e) => (false, Some(e.kind.to_string())),
    };
    audit::append(&AuditRecord {
        ts: audit::now_unix(),
        serial,
        operation: id,
        args,
        effect,
        ok,
        duration_ms,
        verified,
        error_kind,
        dry_run: false,
        source: "cli".to_string(),
    });
    result
}

fn run_inner(cli: Cli) -> Result<i32> {
    let json = cli.json;
    let bin = cli
        .adb
        .or_else(|| std::env::var("ADBAGENT_ADB").ok())
        .unwrap_or_else(|| "adb".to_string());
    let mut adb = Adb::new(bin, cli.host, cli.port, cli.serial);
    match cli.cmd {
        Cmd::Doctor => cmd_doctor(&mut adb, json),
        Cmd::Devices => cmd_devices(&mut adb, json),
        Cmd::Pair { addr, code } => cmd_pair(&adb, &addr, &code, json),
        Cmd::Connect { addr } => cmd_connect(&adb, &addr, json),
        Cmd::Disconnect { addr } => cmd_disconnect(&adb, addr.as_deref(), json),
        Cmd::Probe { no_write } => cmd_probe(&mut adb, !no_write, json),
        Cmd::Exec { command, timeout } => cmd_exec(&mut adb, &command, timeout, json),
        Cmd::Foreground => cmd_foreground(&mut adb, json),
        Cmd::Shot { out, timeout } => cmd_shot(&mut adb, out, timeout, json),
        Cmd::Intent {
            action,
            data,
            component,
            package,
            verify,
            timeout,
        } => cmd_intent(
            &mut adb,
            &action,
            data.as_deref(),
            component.as_deref(),
            package.as_deref(),
            verify,
            timeout,
            json,
        ),
        Cmd::Input { cmd } => cmd_input(&mut adb, cmd, json),
        Cmd::Rpc { cmd } => cmd_rpc(&mut adb, cmd, json),
        Cmd::Push { local, remote } => cmd_push(&mut adb, &local, &remote, json),
        Cmd::Pull { remote, local } => cmd_pull(&mut adb, &remote, &local, json),
        Cmd::Ui { cmd } => cmd_ui(&mut adb, cmd, json),
        Cmd::Snapshot => cmd_snapshot(&mut adb, json),
        Cmd::Settings { cmd } => cmd_settings(&mut adb, cmd, json),
        Cmd::Logcat {
            lines,
            grep,
            ignore_case,
            crash,
            clear,
            timeout,
        } => cmd_logcat(
            &mut adb,
            lines,
            grep,
            ignore_case,
            crash,
            clear,
            timeout,
            json,
        ),
        Cmd::Wait {
            text,
            resource_id,
            desc,
            package,
            activity,
            logcat,
            gone,
            timeout,
            interval_ms,
        } => cmd_wait(
            &mut adb,
            text,
            resource_id,
            desc,
            package,
            activity,
            logcat,
            gone,
            timeout,
            interval_ms,
            json,
        ),
        Cmd::App { cmd } => cmd_app(&mut adb, cmd, json),
        Cmd::Capabilities { probe } => cmd_capabilities(&mut adb, probe, json),
        Cmd::Mcp => mcp::serve(&mut adb),
    }
}

static LAST_RESULT: Mutex<Option<Value>> = Mutex::new(None);

fn print_json(v: &Value) {
    if let Ok(mut guard) = LAST_RESULT.lock() {
        *guard = Some(v.clone());
    }
    println!("{}", serde_json::to_string_pretty(v).unwrap());
}

fn first_line(s: &str) -> String {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn classify(out: &CmdOutput) -> &'static str {
    if out.timed_out {
        "unknown"
    } else {
        let text = out.combined().to_ascii_lowercase();
        if text.contains("securityexception")
            || text.contains("permission denial")
            || text.contains("write_secure_settings")
            || text.contains("operation not permitted")
            || text.contains("permission denied")
        {
            "blocked"
        } else {
            "fail"
        }
    }
}

fn shell_err(out: &CmdOutput) -> AppError {
    let kind = classify(out);
    let msg = if out.timed_out {
        "remote command timed out".to_string()
    } else {
        let text = out.combined();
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
            .unwrap_or_else(|| first_line(&text))
    };
    AppError::new(kind, msg)
}

fn cmd_devices(adb: &mut Adb, json: bool) -> Result<i32> {
    let devs = adb.list_devices_reconnect()?;
    if json {
        print_json(&json!({ "ok": true, "devices": devs }));
    } else if devs.is_empty() {
        println!("no devices");
    } else {
        for d in &devs {
            println!("{}\t{}", d.serial, d.state);
        }
    }
    Ok(0)
}

fn cmd_doctor(adb: &mut Adb, json: bool) -> Result<i32> {
    let version = adb.run(&["version"], Duration::from_secs(10))?;
    let version_line = first_line(&version.stdout_string());
    let mut devs = adb.list_devices()?;
    let saved = state::load().ok();
    let saved_addr = saved.as_ref().and_then(|s| s.last_address.clone());

    let mut selected: Option<String> = None;
    let mut device_error: Option<String> = None;
    match adb.resolve_serial() {
        Ok(serial) => selected = Some(serial),
        Err(e) => device_error = Some(e.message),
    }
    if selected.is_some() {
        devs = adb.list_devices()?;
    }

    let mut identity = Value::Null;
    let mut probe_checks: Vec<probe::Check> = Vec::new();
    let mut probe_error: Option<String> = None;
    if selected.is_some() {
        let script = "getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; getprop ro.build.type; getprop ro.debuggable; id";
        if let Ok(out) = adb.shell(script, Duration::from_secs(15)) {
            let lines: Vec<String> = out
                .stdout_string()
                .lines()
                .map(|s| s.trim().to_string())
                .collect();
            identity = json!({
                "model": lines.first().cloned().unwrap_or_default(),
                "release": lines.get(1).cloned().unwrap_or_default(),
                "sdk": lines.get(2).cloned().unwrap_or_default(),
                "build_type": lines.get(3).cloned().unwrap_or_default(),
                "debuggable": lines.get(4).cloned().unwrap_or_default(),
                "id": lines.get(5).cloned().unwrap_or_default(),
            });
        }
        match probe::probe(adb, false) {
            Ok(checks) => {
                save_probe_status(&checks);
                probe_checks = checks;
            }
            Err(e) => probe_error = Some(e.message),
        }
    }

    let pass = probe_checks.iter().filter(|c| c.status == "pass").count();
    let blocked = probe_checks
        .iter()
        .filter(|c| c.status == "blocked")
        .count();
    let unknown = probe_checks
        .iter()
        .filter(|c| c.status == "unknown")
        .count();
    let failed = probe_checks.iter().filter(|c| c.status == "fail").count();
    let ok = selected.is_some() && probe_error.is_none() && failed == 0;
    let value = json!({
        "ok": ok,
        "adb": { "path": adb.bin, "version": version_line },
        "server": { "host": adb.host, "port": adb.port },
        "devices": devs,
        "selected": selected,
        "identity": identity,
        "state_file": state::state_path(),
        "last_address": saved_addr,
        "device_error": device_error,
        "probe_error": probe_error,
        "probe": {
            "pass": pass, "blocked": blocked, "unknown": unknown, "fail": failed,
            "checks": probe_checks,
        }
    });
    if json {
        print_json(&value);
    } else {
        println!("adb: {version_line}");
        println!("devices: {}", devs.len());
        if let Some(s) = &selected {
            println!("selected: {s}");
            if identity != Value::Null {
                println!(
                    "identity: {} Android {} (SDK {}) build={} debuggable={}",
                    identity["model"].as_str().unwrap_or(""),
                    identity["release"].as_str().unwrap_or(""),
                    identity["sdk"].as_str().unwrap_or(""),
                    identity["build_type"].as_str().unwrap_or(""),
                    identity["debuggable"].as_str().unwrap_or("")
                );
            }
            println!("probe: pass={pass} blocked={blocked} unknown={unknown} fail={failed}");
            for c in &probe_checks {
                if c.status != "pass" {
                    println!("  {:<22} {:<8} {}", c.id, c.status, c.detail);
                }
            }
        } else {
            println!("selected: none");
            if let Some(e) = &device_error {
                println!("device: {e}");
            }
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_pair(adb: &Adb, addr: &str, code: &str, json: bool) -> Result<i32> {
    let out = adb.run(&["pair", addr, code], Duration::from_secs(60))?;
    let text = out.combined();
    let ok = out.ok() && text.to_ascii_lowercase().contains("successfully paired");
    if json {
        print_json(&json!({ "ok": ok, "address": addr, "output": text.trim() }));
    } else {
        print!("{text}");
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_connect(adb: &Adb, addr: &str, json: bool) -> Result<i32> {
    let out = adb.run(&["connect", addr], Duration::from_secs(30))?;
    let text = out.combined();
    let lower = text.to_ascii_lowercase();
    let ok = out.ok()
        && (lower.contains("connected to") || lower.contains("already connected"))
        && !lower.contains("failed")
        && !lower.contains("unable");
    let connected = ok;
    let mut saved = false;
    let mut save_error: Option<String> = None;
    if connected {
        let mut st = state::load().unwrap_or_default();
        st.last_address = Some(addr.to_string());
        match state::save(&st) {
            Ok(()) => saved = true,
            Err(e) => save_error = Some(e.message),
        }
    }
    let ok = connected && saved;
    if json {
        print_json(&json!({
            "ok": ok, "address": addr, "output": text.trim(),
            "saved": saved, "save_error": save_error,
        }));
    } else {
        print!("{text}");
        if let Some(e) = &save_error {
            eprintln!("state save failed: {e}");
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_disconnect(adb: &Adb, addr: Option<&str>, json: bool) -> Result<i32> {
    let args: Vec<&str> = match addr {
        Some(a) => vec!["disconnect", a],
        None => vec!["disconnect"],
    };
    let out = adb.run(&args, Duration::from_secs(20))?;
    let mut ok = out.ok();
    let mut state_cleared = false;
    let mut save_error: Option<String> = None;
    if ok {
        let mut st = state::load().unwrap_or_default();
        let should_clear = match addr {
            None => true,
            Some(a) => st.last_address.as_deref() == Some(a),
        };
        if should_clear && st.last_address.is_some() {
            st.last_address = None;
            match state::save(&st) {
                Ok(()) => state_cleared = true,
                Err(e) => {
                    save_error = Some(e.message);
                    ok = false;
                }
            }
        }
    }
    if json {
        print_json(&json!({
            "ok": ok, "address": addr, "output": out.combined().trim(),
            "state_cleared": state_cleared, "save_error": save_error,
        }));
    } else {
        print!("{}", out.combined());
        if let Some(e) = &save_error {
            eprintln!("state save failed: {e}");
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn save_probe_status(checks: &[probe::Check]) {
    let mut st = state::load().unwrap_or_default();
    for c in checks {
        // `doctor` runs a read-only probe: its "unknown / skipped" entries must
        // not erase a real blocked/pass status saved by a full probe.
        if c.status == "unknown" && st.probe_status.contains_key(&c.id) {
            continue;
        }
        st.probe_status.insert(c.id.clone(), c.status.clone());
    }
    let _ = state::save(&st);
}

fn cmd_capabilities(adb: &mut Adb, refresh: bool, json: bool) -> Result<i32> {
    if refresh {
        let checks = probe::probe(adb, true)?;
        save_probe_status(&checks);
    }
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
    let out = json!({
        "schema_version": "1.0",
        "version": env!("CARGO_PKG_VERSION"),
        "capabilities": caps,
    });
    if json {
        print_json(&out);
    } else {
        for c in &caps {
            println!(
                "{}\t{}\t{}",
                c["id"].as_str().unwrap_or(""),
                c["effect"].as_str().unwrap_or(""),
                c["probe_status"].as_str().unwrap_or("")
            );
        }
    }
    Ok(0)
}

fn cmd_probe(adb: &mut Adb, write_probe: bool, json: bool) -> Result<i32> {
    let serial = adb.resolve_serial()?;
    let checks = probe::probe(adb, write_probe)?;
    save_probe_status(&checks);
    let failed = checks.iter().filter(|c| c.status == "fail").count();
    let ok = failed == 0;
    if json {
        print_json(&json!({ "ok": ok, "serial": serial, "checks": checks }));
    } else {
        println!("device: {serial}");
        for c in &checks {
            println!("{:<22} {:<8} {}", c.id, c.status, c.detail);
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_exec(adb: &mut Adb, command: &[String], timeout: u64, json: bool) -> Result<i32> {
    let script = command.join(" ");
    let out = adb.shell(&script, Duration::from_secs(timeout))?;
    let code = if out.timed_out { 124 } else { out.code };
    if json {
        print_json(&json!({
            "ok": out.ok(),
            "exit_code": code,
            "timed_out": out.timed_out,
            "stdout": out.stdout_string(),
            "stderr": out.stderr_string(),
        }));
    } else {
        use std::io::Write;
        std::io::stdout().write_all(&out.stdout).ok();
        std::io::stderr().write_all(&out.stderr).ok();
    }
    Ok(code)
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

#[derive(Debug, Clone, Serialize)]
struct ForegroundInfo {
    package: String,
    activity: String,
    component: String,
    raw: String,
}

fn get_foreground(adb: &mut Adb) -> Result<ForegroundInfo> {
    let out = adb.shell(
        "dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity' | head -3",
        Duration::from_secs(15),
    )?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    let text = out.stdout_string();
    let re = regex::Regex::new(r"([A-Za-z0-9_.]+)/([A-Za-z0-9_.$]+)").unwrap();
    let caps = text
        .lines()
        .find_map(|l| re.captures(l))
        .ok_or_else(|| AppError::new("foreground", "could not parse the resumed activity"))?;
    let package = caps[1].to_string();
    let activity = caps[2].to_string();
    let component = format!("{package}/{activity}");
    Ok(ForegroundInfo {
        package,
        activity,
        component,
        raw: text.trim().to_string(),
    })
}

fn cmd_foreground(adb: &mut Adb, json: bool) -> Result<i32> {
    let fg = get_foreground(adb)?;
    if json {
        print_json(&json!({
            "ok": true, "package": fg.package, "activity": fg.activity,
            "component": fg.component, "raw": fg.raw,
        }));
    } else {
        println!("{}", fg.component);
    }
    Ok(0)
}

fn sha256_file(path: &std::path::Path) -> Result<String> {
    let bytes =
        std::fs::read(path).map_err(|e| AppError::new("io", format!("{}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    Ok(s)
}

fn remote_sha256(adb: &mut Adb, remote: &str) -> Result<String> {
    let out = adb.shell(
        &format!("sha256sum {}", shell_quote(remote)),
        Duration::from_secs(30),
    )?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    out.stdout_string()
        .split_whitespace()
        .next()
        .filter(|s| s.len() == 64)
        .map(|s| s.to_string())
        .ok_or_else(|| AppError::new("hash", "remote sha256sum returned no digest"))
}

type AmStartFields = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn am_start_fields(text: &str) -> AmStartFields {
    let field = |name: &str| -> Option<String> {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim().to_string()))
    };
    (
        field("Status:"),
        field("LaunchState:"),
        field("Activity:"),
        field("TotalTime:"),
        field("WaitTime:"),
    )
}

fn verify_timeout() -> Duration {
    let ms = std::env::var("ADBAGENT_VERIFY_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(6000);
    Duration::from_millis(ms.max(50))
}

fn full_activity(package: &str, activity: &str) -> String {
    if activity.starts_with('.') {
        format!("{package}{activity}")
    } else {
        activity.to_string()
    }
}

fn activity_matches(fg: &ForegroundInfo, expected: &str) -> bool {
    let expected_full = match expected.split_once('/') {
        Some((pkg, act)) => full_activity(pkg, act),
        None => full_activity(&fg.package, expected),
    };
    full_activity(&fg.package, &fg.activity) == expected_full
}

#[derive(Debug, Clone, Serialize)]
struct VerifyResult {
    verified: bool,
    reason: String,
    ui_texts: Vec<String>,
    foreground: Option<ForegroundInfo>,
    expected_package: Option<String>,
    expected_activity: Option<String>,
}

fn verify_screen(
    adb: &mut Adb,
    expected_package: Option<&str>,
    expected_activity: Option<&str>,
    before: Option<&ForegroundInfo>,
) -> VerifyResult {
    let deadline = Instant::now() + verify_timeout();
    let mut last_reason: String;
    let mut last_fg: Option<ForegroundInfo> = None;
    let mut last_texts: Vec<String> = Vec::new();

    loop {
        match get_foreground(adb) {
            Ok(fg) => {
                last_fg = Some(fg.clone());
                let package_ok = expected_package.map(|p| p == fg.package).unwrap_or(true);
                let activity_ok = expected_activity
                    .map(|a| activity_matches(&fg, a))
                    .unwrap_or(true);
                let changed_ok = if expected_package.is_none() && expected_activity.is_none() {
                    before.map(|b| b.component != fg.component).unwrap_or(false)
                } else {
                    true
                };

                if package_ok && activity_ok && changed_ok {
                    match dump_ui(adb) {
                        Ok(nodes) => {
                            let texts: Vec<String> = nodes
                                .iter()
                                .filter(|n| !n.text.trim().is_empty())
                                .map(|n| n.text.clone())
                                .take(30)
                                .collect();
                            last_texts = texts.clone();
                            if !texts.is_empty() {
                                return VerifyResult {
                                    verified: true,
                                    reason: "foreground and first screen text verified".to_string(),
                                    ui_texts: texts,
                                    foreground: Some(fg),
                                    expected_package: expected_package.map(str::to_string),
                                    expected_activity: expected_activity.map(str::to_string),
                                };
                            }
                            last_reason = "foreground matched but UI text is empty".to_string();
                        }
                        Err(e) => {
                            last_reason = format!("UI dump failed: {}", e.message);
                        }
                    }
                } else {
                    last_reason = format!(
                        "foreground mismatch: got {} (expected package={:?}, activity={:?})",
                        fg.component, expected_package, expected_activity
                    );
                }
            }
            Err(e) => {
                last_reason = format!("foreground read failed: {}", e.message);
            }
        }

        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }

    VerifyResult {
        verified: false,
        reason: last_reason,
        ui_texts: last_texts,
        foreground: last_fg,
        expected_package: expected_package.map(str::to_string),
        expected_activity: expected_activity.map(str::to_string),
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_intent(
    adb: &mut Adb,
    action: &str,
    data: Option<&str>,
    component: Option<&str>,
    package: Option<&str>,
    verify: bool,
    timeout: u64,
    json: bool,
) -> Result<i32> {
    let before = if verify {
        get_foreground(adb).ok()
    } else {
        None
    };
    let mut script = format!("am start -W -a {}", shell_quote(action));
    if let Some(d) = data {
        script.push_str(&format!(" -d {}", shell_quote(d)));
    }
    if let Some(c) = component {
        script.push_str(&format!(" -n {}", shell_quote(c)));
    }
    if let Some(p) = package {
        script.push_str(&format!(" -p {}", shell_quote(p)));
    }
    let out = adb.shell(&script, Duration::from_secs(timeout))?;
    let text = out.combined();
    let mut ok = out.ok() && !text.contains("Error:") && !text.contains("Exception");
    let (status, launch_state, activity, total_time, wait_time) = am_start_fields(&text);

    let mut expected_package = package.map(str::to_string);
    let mut expected_activity = None;
    if let Some(c) = component {
        if let Some((pkg, act)) = c.split_once('/') {
            if expected_package.is_none() {
                expected_package = Some(pkg.to_string());
            }
            if !act.is_empty() {
                expected_activity = Some(act.to_string());
            }
        }
    }

    let verify_result = if verify && ok {
        let vr = verify_screen(
            adb,
            expected_package.as_deref(),
            expected_activity.as_deref(),
            before.as_ref(),
        );
        ok = ok && vr.verified;
        Some(vr)
    } else {
        None
    };
    let ui_texts = verify_result
        .as_ref()
        .map(|v| v.ui_texts.clone())
        .unwrap_or_default();

    if json {
        print_json(&json!({
            "ok": ok, "action": action, "data": data, "component": component, "package": package,
            "status": status, "launch_state": launch_state, "activity": activity,
            "total_time": total_time, "wait_time": wait_time,
            "verified": verify_result.as_ref().map(|v| v.verified),
            "verify": verify_result,
            "ui_texts": ui_texts, "output": text.trim(),
        }));
    } else {
        print!("{text}");
        for t in &ui_texts {
            println!("ui: {t}");
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn tap_resource_id(adb: &mut Adb, id: &str) -> Result<(i32, i32)> {
    let nodes = dump_ui(adb)?;
    let q = UiQuery {
        resource_id: Some(id.to_string()),
        ..Default::default()
    };
    let idx = find_node_index(&nodes, &q)
        .ok_or_else(|| AppError::new("not-found", format!("resource-id not found: {id}")))?;
    let target = if nodes[idx].clickable {
        &nodes[idx]
    } else {
        clickable_ancestor(&nodes, idx)
            .ok_or_else(|| AppError::new("not-clickable", format!("node is not clickable: {id}")))?
    };
    let rect = target
        .bounds
        .clone()
        .ok_or_else(|| AppError::new("ui", "focus node has no bounds"))?;
    let (x, y) = rect.center();
    let out = adb.shell(&format!("input tap {x} {y}"), Duration::from_secs(15))?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    Ok((x, y))
}

fn node_text_by_id(adb: &mut Adb, id: &str) -> Result<Option<String>> {
    let nodes = dump_ui(adb)?;
    Ok(nodes
        .iter()
        .find(|n| n.resource_id == id)
        .map(|n| n.text.clone()))
}

fn cmd_input(adb: &mut Adb, cmd: InputCmd, json: bool) -> Result<i32> {
    match cmd {
        InputCmd::Text {
            text,
            method,
            focus_id,
            verify_id,
            verify_text,
            verify_wait,
            keep_clipboard,
        } => {
            if text.is_empty() {
                return Err(AppError::new("args", "text is empty"));
            }
            let method = method.to_ascii_lowercase();
            if !matches!(method.as_str(), "auto" | "input" | "clipboard") {
                return Err(AppError::new(
                    "args",
                    "--method must be auto, input, or clipboard",
                ));
            }
            let ascii_ok = text.is_ascii() && !text.contains('\n') && !text.contains('\r');
            let chosen = match method.as_str() {
                "input" => {
                    if !ascii_ok {
                        return Err(AppError::new(
                            "args",
                            "input method only supports single-line ASCII; use --method clipboard",
                        ));
                    }
                    "input"
                }
                "clipboard" => "clipboard",
                _ => {
                    if ascii_ok {
                        "input"
                    } else {
                        "clipboard"
                    }
                }
            };

            let mut before = None;
            let mut focus_tapped = None;
            if let Some(fid) = &focus_id {
                let (x, y) = tap_resource_id(adb, fid)?;
                focus_tapped = Some(json!({"id": fid, "x": x, "y": y}));
                std::thread::sleep(Duration::from_millis(250));
            }
            if let Some(vid) = &verify_id {
                before = node_text_by_id(adb, vid)?;
            }

            let mut warnings: Vec<String> = Vec::new();
            let mut clipboard_restored: Option<bool> = None;
            if chosen == "input" {
                let escaped = text.replace(' ', "%s");
                let out = adb.shell(
                    &format!("input text {}", shell_quote(&escaped)),
                    Duration::from_secs(15),
                )?;
                if !out.ok() {
                    return Err(shell_err(&out));
                }
            } else {
                // Save the old clipboard before replacing it with the input text.
                let original = rpc::call(adb, "clipboard_get", &[], Duration::from_secs(30))
                    .ok()
                    .and_then(|v| v.get("result").cloned());
                let original_present = original
                    .as_ref()
                    .and_then(|r| r.get("has_clip"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let original_text = original
                    .as_ref()
                    .and_then(|r| r.get("text"))
                    .and_then(Value::as_str)
                    .map(str::to_string);

                let rpc_value = rpc::call(
                    adb,
                    "clipboard_set",
                    &[("text".to_string(), text.clone())],
                    Duration::from_secs(30),
                )?;
                let set = rpc_value
                    .get("result")
                    .and_then(|r| r.get("set"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !set {
                    return Err(AppError::new(
                        "rpc",
                        format!("clipboard_set failed: {rpc_value}"),
                    ));
                }
                let out = adb.shell("input keyevent 279", Duration::from_secs(15))?;
                if !out.ok() {
                    return Err(shell_err(&out));
                }

                if !keep_clipboard {
                    match (original_present, original_text) {
                        (true, Some(old)) => {
                            match rpc::call(
                                adb,
                                "clipboard_set",
                                &[("text".to_string(), old)],
                                Duration::from_secs(30),
                            ) {
                                Ok(v)
                                    if v.get("result")
                                        .and_then(|r| r.get("set"))
                                        .and_then(Value::as_bool)
                                        == Some(true) =>
                                {
                                    clipboard_restored = Some(true);
                                }
                                Ok(v) => {
                                    clipboard_restored = Some(false);
                                    warnings.push(format!("clipboard restore failed: {v}"));
                                }
                                Err(e) => {
                                    clipboard_restored = Some(false);
                                    warnings
                                        .push(format!("clipboard restore failed: {}", e.message));
                                }
                            }
                        }
                        _ => {
                            clipboard_restored = Some(false);
                            warnings.push(
                                "original clipboard was empty; pasted text remains".to_string(),
                            );
                        }
                    }
                }
            }

            let mut verified = None;
            let mut after = None;
            if let Some(vid) = &verify_id {
                let deadline = Instant::now() + Duration::from_secs_f64(verify_wait.max(0.0));
                let mut ok_verify = false;
                loop {
                    if let Ok(Some(after_text)) = node_text_by_id(adb, vid) {
                        let expected_ok = match &verify_text {
                            Some(expected) => after_text == *expected,
                            None => before.as_ref().map(|b| &after_text != b).unwrap_or(false),
                        };
                        if expected_ok {
                            after = Some(after_text);
                            ok_verify = true;
                            break;
                        }
                        after = Some(after_text);
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                verified = Some(ok_verify);
                if !ok_verify {
                    warnings.push(format!(
                        "text verification failed: expected {:?}, got {:?}",
                        verify_text, after
                    ));
                }
            }
            let ok = verified.unwrap_or(true);
            let warning = if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("; "))
            };
            if json {
                print_json(&json!({
                    "ok": ok, "method": if chosen == "input" { "input-text" } else { "clipboard-paste" },
                    "text": text, "focus_id": focus_id, "focus_tapped": focus_tapped,
                    "verify_id": verify_id, "verify_text": verify_text,
                    "before": before, "after": after,
                    "verified": verified, "effect_checked": verified.is_some(),
                    "keep_clipboard": keep_clipboard,
                    "clipboard_restored": clipboard_restored,
                    "warning": warning,
                }));
            } else {
                println!("typed with {} ({} chars)", chosen, text.chars().count());
                if let Some(w) = &warning {
                    eprintln!("warning: {w}");
                }
            }
            Ok(if ok { 0 } else { 1 })
        }
        InputCmd::Key { key } => {
            let out = adb.shell(
                &format!("input keyevent {}", shell_quote(&key)),
                Duration::from_secs(15),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            if json {
                print_json(&json!({"ok": true, "key": key}));
            } else {
                println!("sent keyevent {key}");
            }
            Ok(0)
        }
        InputCmd::Swipe {
            x1,
            y1,
            x2,
            y2,
            duration_ms,
        } => {
            let out = adb.shell(
                &format!("input swipe {x1} {y1} {x2} {y2} {duration_ms}"),
                Duration::from_secs(20),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            if json {
                print_json(&json!({
                    "ok": true, "x1": x1, "y1": y1, "x2": x2, "y2": y2,
                    "duration_ms": duration_ms,
                }));
            } else {
                println!("swiped ({x1},{y1}) -> ({x2},{y2}) in {duration_ms}ms");
            }
            Ok(0)
        }
    }
}

fn cmd_rpc(adb: &mut Adb, cmd: RpcCmd, json: bool) -> Result<i32> {
    match cmd {
        RpcCmd::List => {
            let value = rpc::call(adb, "list", &[], Duration::from_secs(30))?;
            let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let out = json!({
                "ok": ok,
                "uid": value.get("uid"),
                "methods": value.get("methods"),
                "dex_bytes": rpc::dex_size(),
            });
            if json {
                print_json(&out);
            } else {
                println!(
                    "uid: {}",
                    value.get("uid").and_then(Value::as_u64).unwrap_or(0)
                );
                let methods = value
                    .get("methods")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                println!("methods: {methods}");
                println!("dex_bytes: {}", rpc::dex_size());
            }
            Ok(if ok { 0 } else { 1 })
        }
        RpcCmd::Call {
            method,
            params,
            timeout,
        } => {
            let mut parsed: Vec<(String, String)> = Vec::new();
            for raw in params {
                let Some((k, v)) = raw.split_once('=') else {
                    return Err(AppError::new(
                        "args",
                        format!("parameter must be key=value: {raw}"),
                    ));
                };
                if k.is_empty() {
                    return Err(AppError::new("args", "parameter key is empty"));
                }
                parsed.push((k.to_string(), v.to_string()));
            }
            let value = rpc::call(adb, &method, &parsed, Duration::from_secs(timeout))?;
            let agent_ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let error_text = value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let result_blocked = value
                .get("result")
                .and_then(|r| r.get("blocked"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let batch_blocked = value
                .get("results")
                .and_then(Value::as_object)
                .map(|m| {
                    m.values().any(|r| {
                        r.get("blocked").and_then(Value::as_bool) == Some(true)
                            || r.get("ok").and_then(Value::as_bool) == Some(false)
                    })
                })
                .unwrap_or(false);
            let blocked = result_blocked
                || batch_blocked
                || error_text.contains("SecurityException")
                || error_text.contains("Permission denial");
            let ok = agent_ok && !blocked;
            let mut out = json!({
                "ok": ok,
                "method": method,
                "uid": value.get("uid"),
                "result": value.get("result"),
                "results": value.get("results"),
                "error": value.get("error"),
                "blocked": blocked,
            });
            // Some RPC methods (ping, list) report fields at the top level of the
            // agent response instead of under "result". Keep those fields so
            // `rpc call ping` exposes sdk/model/release like the MCP tool does.
            if let (Some(obj), Some(extra)) = (out.as_object_mut(), value.as_object()) {
                for (k, v) in extra {
                    if !matches!(
                        k.as_str(),
                        "ok" | "method" | "uid" | "result" | "results" | "error"
                    ) {
                        obj.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
            }
            if json {
                print_json(&out);
            } else {
                println!(
                    "method: {method}\nuid: {}\nok: {ok}\nblocked: {blocked}",
                    value.get("uid").and_then(Value::as_u64).unwrap_or(0)
                );
                if let Some(r) = value.get("result") {
                    if !r.is_null() {
                        println!("result: {r}");
                    }
                }
                if let Some(r) = value.get("results") {
                    if !r.is_null() {
                        println!("results: {r}");
                    }
                }
                if let Some(e) = value.get("error").and_then(Value::as_str) {
                    println!("error: {e}");
                }
                if let Some(obj) = out.as_object() {
                    for (k, v) in obj {
                        if matches!(
                            k.as_str(),
                            "ok" | "method" | "uid" | "result" | "results" | "error" | "blocked"
                        ) {
                            continue;
                        }
                        println!("{k}: {v}");
                    }
                }
            }
            Ok(if ok { 0 } else { 1 })
        }
        RpcCmd::Bench { count, method } => {
            let n = count.clamp(1, 100);
            let one_start = Instant::now();
            for _ in 0..n {
                rpc::call(adb, &method, &[], Duration::from_secs(30))?;
            }
            let one_ms = one_start.elapsed().as_millis() as u64;
            let mut session = rpc_session::RpcSession::new(adb, Duration::from_secs(30))?;
            let sess_start = Instant::now();
            for _ in 0..n {
                session.call(&method, &[], Duration::from_secs(30))?;
            }
            let session_ms = sess_start.elapsed().as_millis() as u64;
            let out = json!({
                "ok": true,
                "method": method,
                "count": n,
                "one_shot_ms": one_ms,
                "session_ms": session_ms,
                "one_shot_avg_ms": one_ms / n as u64,
                "session_avg_ms": session_ms / n as u64,
                "speedup": if session_ms > 0 { (one_ms as f64 / session_ms as f64 * 100.0).round() / 100.0 } else { 0.0 },
            });
            if json {
                print_json(&out);
            } else {
                println!(
                    "{n} x {method}: one-shot={one_ms}ms ({}ms avg), session={session_ms}ms ({}ms avg), speedup={}x",
                    one_ms / n as u64, session_ms / n as u64,
                    out["speedup"]
                );
            }
            Ok(0)
        }
    }
}

fn cmd_push(adb: &mut Adb, local: &str, remote: &str, json: bool) -> Result<i32> {
    let local_path = std::path::Path::new(local);
    if !local_path.is_file() {
        return Err(AppError::new(
            "io",
            format!("local file not found: {local}"),
        ));
    }
    let local_hash = sha256_file(local_path)?;
    let serial = adb.resolve_serial()?;
    let out = adb.run(
        &["-s", &serial, "push", local, remote],
        Duration::from_secs(120),
    )?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    let remote_hash = remote_sha256(adb, remote)?;
    let ok = local_hash == remote_hash;
    if json {
        print_json(&json!({
            "ok": ok, "local": local, "remote": remote,
            "local_sha256": local_hash, "remote_sha256": remote_hash,
            "output": out.combined().trim(),
        }));
    } else {
        println!("{local_hash}  {remote_hash}  match={ok}");
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_pull(adb: &mut Adb, remote: &str, local: &str, json: bool) -> Result<i32> {
    let remote_hash = remote_sha256(adb, remote)?;
    let local_path = std::path::Path::new(local);
    if let Some(parent) = local_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::new("io", format!("{}: {e}", parent.display())))?;
        }
    }
    let serial = adb.resolve_serial()?;
    let out = adb.run(
        &["-s", &serial, "pull", remote, local],
        Duration::from_secs(120),
    )?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    let local_hash = sha256_file(local_path)?;
    let ok = local_hash == remote_hash;
    if json {
        print_json(&json!({
            "ok": ok, "remote": remote, "local": local,
            "remote_sha256": remote_hash, "local_sha256": local_hash,
            "output": out.combined().trim(),
        }));
    } else {
        println!("{remote_hash}  {local_hash}  match={ok}");
    }
    Ok(if ok { 0 } else { 1 })
}

fn cmd_shot(adb: &mut Adb, out: Option<PathBuf>, timeout: u64, json: bool) -> Result<i32> {
    let res = adb.exec_out(&["screencap", "-p"], Duration::from_secs(timeout))?;
    if !res.ok() {
        return Err(shell_err(&res));
    }
    if !res.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(AppError::new(
            "screencap",
            "screencap did not return PNG data",
        ));
    }
    let path = out.unwrap_or_else(|| {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        PathBuf::from(format!("adbagent-shot-{secs}.png"))
    });
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::new("io", format!("{}: {e}", parent.display())))?;
        }
    }
    std::fs::write(&path, &res.stdout)
        .map_err(|e| AppError::new("io", format!("{}: {e}", path.display())))?;
    let size = png_size(&res.stdout);
    if json {
        print_json(&json!({
            "ok": true,
            "path": path.display().to_string(),
            "bytes": res.stdout.len(),
            "width": size.map(|s| s.0),
            "height": size.map(|s| s.1),
        }));
    } else {
        println!(
            "{} ({} bytes, {}x{})",
            path.display(),
            res.stdout.len(),
            size.map(|s| s.0).unwrap_or(0),
            size.map(|s| s.1).unwrap_or(0)
        );
    }
    Ok(0)
}

fn dump_ui(adb: &mut Adb) -> Result<Vec<adbagent::ui::UiNode>> {
    let path = format!("/data/local/tmp/adbagent_ui_{}.xml", std::process::id());
    let script = format!(
        "uiautomator dump {p} >/dev/null 2>&1; rc=$?; if [ $rc -eq 0 ]; then cat {p}; fi; rm -f {p}; echo __RC=$rc",
        p = path
    );
    let mut last_err: Option<AppError> = None;
    for attempt in 0..2 {
        let out = adb.shell(&script, Duration::from_secs(30))?;
        if !out.ok() {
            last_err = Some(shell_err(&out));
        } else {
            let text = out.stdout_string();
            if text.contains("<hierarchy") {
                return parse_nodes(extract_xml(&text));
            }
            last_err = Some(AppError::new(
                "ui",
                format!(
                    "uiautomator dump produced no hierarchy: {}",
                    first_line(&out.combined())
                ),
            ));
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    Err(last_err.unwrap_or_else(|| AppError::new("ui", "uiautomator dump failed")))
}

fn cmd_snapshot(adb: &mut Adb, json: bool) -> Result<i32> {
    let nodes = dump_ui(adb)?;
    let mut entries = snapshot_entries(&nodes);
    let fp = snapshot_fingerprint(&entries);
    let mut width = 0i32;
    let mut height = 0i32;
    for n in &nodes {
        if let Some(b) = &n.bounds {
            width = width.max(b.right);
            height = height.max(b.bottom);
        }
    }
    for e in &mut entries {
        e.ref_name = format!("{}@{}", e.ref_name, fp);
    }
    if json {
        print_json(&json!({
            "ok": true, "fingerprint": fp, "count": entries.len(),
            "screen": {"width": width, "height": height},
            "nodes": entries
        }));
    } else {
        println!("screen {width}x{height} fingerprint {fp}");
        for e in &entries {
            let label = if !e.text.is_empty() {
                e.text.clone()
            } else if !e.content_desc.is_empty() {
                e.content_desc.clone()
            } else {
                e.resource_id.clone()
            };
            let center = e
                .bounds
                .as_ref()
                .map(|b| {
                    let (x, y) = b.center();
                    format!("{x},{y}")
                })
                .unwrap_or_default();
            println!(
                "{}\t{}\t{:?}\tclickable={}\tcenter={}",
                e.ref_name, e.class, label, e.clickable, center
            );
        }
    }
    Ok(0)
}

fn cmd_ui(adb: &mut Adb, cmd: UiCmd, json: bool) -> Result<i32> {
    match cmd {
        UiCmd::Dump => {
            let nodes = dump_ui(adb)?;
            if json {
                print_json(&json!({ "ok": true, "count": nodes.len(), "nodes": nodes }));
            } else {
                for n in &nodes {
                    println!("{}", serde_json::to_string(n).unwrap());
                }
            }
            Ok(0)
        }
        UiCmd::List {
            text,
            resource_id,
            desc,
            clickable,
            all,
        } => {
            let nodes = dump_ui(adb)?;
            let q = UiQuery {
                text,
                resource_id,
                content_desc: desc,
                clickable_only: clickable,
            };
            let out = if all {
                nodes
                    .into_iter()
                    .filter(|n| {
                        (q.text.as_ref().map(|t| &n.text == t).unwrap_or(true))
                            && (q
                                .resource_id
                                .as_ref()
                                .map(|t| &n.resource_id == t)
                                .unwrap_or(true))
                            && (q
                                .content_desc
                                .as_ref()
                                .map(|t| &n.content_desc == t)
                                .unwrap_or(true))
                            && (!q.clickable_only || n.clickable)
                    })
                    .collect::<Vec<_>>()
            } else {
                filter_nodes(&nodes, &q)
            };
            if json {
                print_json(&json!({ "ok": true, "count": out.len(), "nodes": out }));
            } else {
                for n in &out {
                    let b = n
                        .bounds
                        .as_ref()
                        .map(|r| format!("[{},{}][{},{}]", r.left, r.top, r.right, r.bottom))
                        .unwrap_or_default();
                    println!("{}\t{}\t{}\t{}", n.text, n.resource_id, n.content_desc, b);
                }
            }
            Ok(0)
        }
        UiCmd::Tap {
            text,
            resource_id,
            desc,
            wait,
            interval_ms,
            node_ref,
            allow_nonclickable,
            verify_id,
            verify_text,
            verify_wait,
        } => {
            if text.is_none() && resource_id.is_none() && desc.is_none() && node_ref.is_none() {
                return Err(AppError::new(
                    "args",
                    "ui tap needs --text, --id, --desc, or --ref",
                ));
            }
            if verify_text.is_some() && verify_id.is_none() {
                return Err(AppError::new("args", "--verify-text requires --verify-id"));
            }
            let q = UiQuery {
                text,
                resource_id,
                content_desc: desc,
                clickable_only: false,
            };
            let deadline = Instant::now() + Duration::from_secs_f64(wait.max(0.0));
            let interval = Duration::from_millis(interval_ms.max(50));
            loop {
                let nodes = dump_ui(adb)?;
                let matched_idx = if let Some(r) = &node_ref {
                    let entries = snapshot_entries(&nodes);
                    let fp = snapshot_fingerprint(&entries);
                    Some(resolve_ref(&entries, &fp, r)?)
                } else {
                    find_node_index(&nodes, &q)
                };
                if let Some(idx) = matched_idx {
                    let matched = &nodes[idx];
                    let target = if matched.clickable {
                        matched
                    } else if let Some(parent) = clickable_ancestor(&nodes, idx) {
                        parent
                    } else if allow_nonclickable {
                        matched
                    } else {
                        return Err(AppError::new(
                            "not-clickable",
                            format!(
                                "matched node {:?} is not clickable and has no clickable ancestor; use --allow-nonclickable to override",
                                matched.text
                            ),
                        ));
                    };
                    let via_parent = !std::ptr::eq(target, matched);
                    let before = if let Some(vid) = &verify_id {
                        let node =
                            nodes
                                .iter()
                                .find(|n| &n.resource_id == vid)
                                .ok_or_else(|| {
                                    AppError::new(
                                        "verify",
                                        format!("verification node not found before tap: {vid}"),
                                    )
                                })?;
                        Some(node.text.clone())
                    } else {
                        None
                    };
                    let rect = target
                        .bounds
                        .clone()
                        .ok_or_else(|| AppError::new("ui", "target node has no bounds"))?;
                    let (x, y) = rect.center();
                    let out = adb.shell(&format!("input tap {x} {y}"), Duration::from_secs(15))?;
                    if !out.ok() {
                        return Err(shell_err(&out));
                    }

                    let mut verified = false;
                    let mut effect_checked = false;
                    let mut after: Option<String> = None;
                    let mut warning: Option<String> = None;
                    if !target.clickable {
                        warning = Some(
                            "target is not clickable; tapped anyway (--allow-nonclickable)"
                                .to_string(),
                        );
                    }
                    if let Some(vid) = &verify_id {
                        effect_checked = true;
                        let vdeadline =
                            Instant::now() + Duration::from_secs_f64(verify_wait.max(0.0));
                        loop {
                            if let Ok(after_nodes) = dump_ui(adb) {
                                if let Some(node) =
                                    after_nodes.iter().find(|n| &n.resource_id == vid)
                                {
                                    after = Some(node.text.clone());
                                    let matched_expected = match &verify_text {
                                        Some(expected) => node.text == *expected,
                                        None => before
                                            .as_ref()
                                            .map(|b| &node.text != b)
                                            .unwrap_or(false),
                                    };
                                    if matched_expected {
                                        verified = true;
                                        break;
                                    }
                                }
                            }
                            if Instant::now() >= vdeadline {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        if !verified {
                            warning = Some(format!(
                                "post-tap verification failed: expected {:?}, got {:?}",
                                verify_text, after
                            ));
                        }
                    }

                    let ok = if verify_id.is_some() { verified } else { true };
                    if json {
                        print_json(&json!({
                            "ok": ok, "action": "tap", "x": x, "y": y,
                            "ref": node_ref,
                            "target": target, "matched": matched, "via_parent": via_parent,
                            "waited": wait > 0.0,
                            "verified": verified, "effect_checked": effect_checked,
                            "before": before, "after": after,
                            "allow_nonclickable": allow_nonclickable,
                            "warning": warning,
                        }));
                    } else {
                        println!("tapped ({x},{y}) {}", target.text);
                        if let Some(w) = &warning {
                            eprintln!("warning: {w}");
                        }
                    }
                    return Ok(if ok { 0 } else { 1 });
                }
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(
                    interval.min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(AppError::new(
                "not-found",
                "no UI node matched the query before the timeout",
            ))
        }
    }
}

fn valid_namespace(ns: &str) -> bool {
    matches!(ns, "global" | "system" | "secure")
}

fn settings_get_raw(adb: &mut Adb, ns: &str, key: &str) -> Result<String> {
    let out = adb.shell(
        &format!("settings get {} {}", shell_quote(ns), shell_quote(key)),
        Duration::from_secs(15),
    )?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    Ok(out.stdout_string().trim().to_string())
}

fn cmd_settings(adb: &mut Adb, cmd: SettingsCmd, json: bool) -> Result<i32> {
    match cmd {
        SettingsCmd::Get { namespace, key } => {
            if !valid_namespace(&namespace) {
                return Err(AppError::new(
                    "args",
                    "namespace must be global, system, or secure",
                ));
            }
            let value = settings_get_raw(adb, &namespace, &key)?;
            if json {
                print_json(
                    &json!({ "ok": true, "namespace": namespace, "key": key, "value": value }),
                );
            } else {
                println!("{value}");
            }
            Ok(0)
        }
        SettingsCmd::Put {
            namespace,
            key,
            value,
        } => {
            if !valid_namespace(&namespace) {
                return Err(AppError::new(
                    "args",
                    "namespace must be global, system, or secure",
                ));
            }
            let before = settings_get_raw(adb, &namespace, &key).unwrap_or_default();
            let out = adb.shell(
                &format!(
                    "settings put {} {} {}",
                    shell_quote(&namespace),
                    shell_quote(&key),
                    shell_quote(&value)
                ),
                Duration::from_secs(15),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            let after = settings_get_raw(adb, &namespace, &key)?;
            let ok = after == value;
            if json {
                print_json(&json!({
                    "ok": ok, "namespace": namespace, "key": key,
                    "before": before, "after": after, "requested": value,
                }));
            } else {
                println!("{before} -> {after} (requested {value})");
            }
            Ok(if ok { 0 } else { 1 })
        }
        SettingsCmd::Delete { namespace, key } => {
            if !valid_namespace(&namespace) {
                return Err(AppError::new(
                    "args",
                    "namespace must be global, system, or secure",
                ));
            }
            let before = settings_get_raw(adb, &namespace, &key).unwrap_or_default();
            let out = adb.shell(
                &format!(
                    "settings delete {} {}",
                    shell_quote(&namespace),
                    shell_quote(&key)
                ),
                Duration::from_secs(15),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            let after = settings_get_raw(adb, &namespace, &key)?;
            if json {
                print_json(&json!({
                    "ok": true, "namespace": namespace, "key": key,
                    "before": before, "after": after,
                }));
            } else {
                println!("{before} -> {after}");
            }
            Ok(0)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_logcat(
    adb: &mut Adb,
    lines: usize,
    grep: Option<String>,
    ignore_case: bool,
    crash: bool,
    clear: bool,
    timeout: u64,
    json: bool,
) -> Result<i32> {
    if clear {
        let out = adb.shell("logcat -c", Duration::from_secs(15))?;
        if !out.ok() {
            return Err(shell_err(&out));
        }
    }
    let n = lines.clamp(1, 5000);
    let out = adb.shell(&format!("logcat -d -t {n}"), Duration::from_secs(timeout))?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    let re = match &grep {
        Some(p) => Some(
            RegexBuilder::new(p)
                .case_insensitive(ignore_case)
                .build()
                .map_err(|e| AppError::new("args", format!("invalid --grep regex: {e}")))?,
        ),
        None => None,
    };
    let crash_re =
        RegexBuilder::new(r"FATAL EXCEPTION|AndroidRuntime|Fatal signal|ANR in|am_crash")
            .case_insensitive(true)
            .build()
            .ok();
    let all: Vec<String> = out.stdout_string().lines().map(|s| s.to_string()).collect();
    let filtered: Vec<String> = all
        .into_iter()
        .filter(|l| re.as_ref().map(|r| r.is_match(l)).unwrap_or(true))
        .filter(|l| !crash || crash_re.as_ref().map(|r| r.is_match(l)).unwrap_or(true))
        .collect();
    if json {
        print_json(&json!({ "ok": true, "count": filtered.len(), "lines": filtered }));
    } else {
        for l in &filtered {
            println!("{l}");
        }
    }
    Ok(0)
}

/// Capture a device-side logcat cutoff so `wait --logcat` ignores old
/// entries. Android's logcat accepts epoch seconds (with optional fraction)
/// for `-T`; fall back to whole seconds for older shells.
fn logcat_cutoff(adb: &mut Adb) -> Option<String> {
    for command in ["date +%s.%N", "date +%s"] {
        let Ok(out) = adb.shell(command, Duration::from_secs(5)) else {
            continue;
        };
        if !out.ok() {
            continue;
        }
        let text = out.stdout_string();
        let stamp = text.trim();
        if !stamp.is_empty()
            && stamp.chars().all(|c| c.is_ascii_digit() || c == '.')
            && stamp.chars().any(|c| c.is_ascii_digit())
        {
            return Some(stamp.to_string());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn cmd_wait(
    adb: &mut Adb,
    text: Option<String>,
    resource_id: Option<String>,
    desc: Option<String>,
    package: Option<String>,
    activity: Option<String>,
    logcat: Option<String>,
    gone: bool,
    timeout: f64,
    interval_ms: u64,
    json: bool,
) -> Result<i32> {
    let has_ui = text.is_some() || resource_id.is_some() || desc.is_some();
    if !has_ui && package.is_none() && activity.is_none() && logcat.is_none() {
        return Err(AppError::new(
            "args",
            "wait needs at least one of --text, --id, --desc, --package, --activity, --logcat",
        ));
    }
    let logcat_re = match &logcat {
        Some(p) => Some(
            RegexBuilder::new(p)
                .case_insensitive(true)
                .build()
                .map_err(|e| AppError::new("args", format!("invalid --logcat regex: {e}")))?,
        ),
        None => None,
    };
    let logcat_since = if logcat_re.is_some() && !gone {
        logcat_cutoff(adb)
    } else {
        None
    };
    let interval = Duration::from_millis(interval_ms.max(100));
    let start = Instant::now();
    let deadline = start + Duration::from_secs_f64(timeout.max(0.0));
    let mut polls: u32 = 0;
    let mut last_detail = String::new();
    let mut conditions: Vec<Value>;

    loop {
        polls += 1;
        conditions = Vec::new();
        let mut matched = true;

        if has_ui {
            let q = UiQuery {
                text: text.clone(),
                resource_id: resource_id.clone(),
                content_desc: desc.clone(),
                clickable_only: false,
            };
            match dump_ui(adb) {
                Ok(nodes) => {
                    let hits = filter_nodes(&nodes, &q);
                    let hit = !hits.is_empty();
                    let ok = if gone { !hit } else { hit };
                    if !ok {
                        matched = false;
                    }
                    last_detail = format!("ui matches={}", hits.len());
                    conditions.push(json!({
                        "kind": "ui", "matched": hit, "count": hits.len()
                    }));
                }
                Err(e) => {
                    matched = false;
                    last_detail = format!("ui dump failed: {}", e.message);
                    conditions.push(json!({"kind": "ui", "error": e.message}));
                }
            }
        }

        if package.is_some() || activity.is_some() {
            match get_foreground(adb) {
                Ok(fg) => {
                    let pkg_ok = package.as_ref().map(|p| p == &fg.package).unwrap_or(true);
                    let act_ok = activity
                        .as_ref()
                        .map(|a| activity_matches(&fg, a))
                        .unwrap_or(true);
                    let hit = pkg_ok && act_ok;
                    let ok = if gone { !hit } else { hit };
                    if !ok {
                        matched = false;
                    }
                    last_detail = format!("foreground={}", fg.component);
                    conditions.push(json!({
                        "kind": "foreground", "matched": hit, "component": fg.component
                    }));
                }
                Err(e) => {
                    matched = false;
                    last_detail = format!("foreground failed: {}", e.message);
                    conditions.push(json!({"kind": "foreground", "error": e.message}));
                }
            }
        }

        if let Some(re) = &logcat_re {
            let command = match &logcat_since {
                Some(since) => format!("logcat -d -T {since}"),
                None => "logcat -d -t 200".to_string(),
            };
            match adb.shell(&command, Duration::from_secs(20)) {
                Ok(out) if out.ok() => {
                    let count = out
                        .stdout_string()
                        .lines()
                        .filter(|l| re.is_match(l))
                        .count();
                    let hit = count > 0;
                    let ok = if gone { !hit } else { hit };
                    if !ok {
                        matched = false;
                    }
                    last_detail = format!("logcat matches={count}");
                    conditions.push(json!({
                        "kind": "logcat", "matched": hit, "count": count
                    }));
                }
                Ok(out) => {
                    matched = false;
                    last_detail = format!("logcat failed: {}", out.combined().trim());
                    conditions.push(json!({
                        "kind": "logcat", "error": out.combined().trim()
                    }));
                }
                Err(e) => {
                    matched = false;
                    last_detail = format!("logcat failed: {}", e.message);
                    conditions.push(json!({"kind": "logcat", "error": e.message}));
                }
            }
        }

        if matched {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            if json {
                print_json(&json!({
                    "ok": true, "matched": true, "gone": gone,
                    "elapsed_ms": elapsed_ms, "polls": polls,
                    "conditions": conditions, "detail": last_detail
                }));
            } else {
                println!(
                    "wait matched after {} polls ({} ms): {}",
                    polls, elapsed_ms, last_detail
                );
            }
            return Ok(0);
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(interval);
    }

    let elapsed_ms = start.elapsed().as_millis() as u64;
    if json {
        print_json(&json!({
            "ok": false, "matched": false, "gone": gone,
            "elapsed_ms": elapsed_ms, "polls": polls,
            "conditions": conditions, "detail": last_detail,
            "error": {
                "kind": "timeout",
                "message": format!("condition not met within {timeout}s: {last_detail}")
            }
        }));
    } else {
        eprintln!("wait timed out after {elapsed_ms} ms: {last_detail}");
    }
    Ok(1)
}

fn cmd_app(adb: &mut Adb, cmd: AppCmd, json: bool) -> Result<i32> {
    match cmd {
        AppCmd::Install {
            apk,
            no_reinstall,
            timeout,
        } => {
            if !std::path::Path::new(&apk).exists() {
                return Err(AppError::new("io", format!("APK not found: {apk}")));
            }
            let serial = adb.resolve_serial()?;
            let mut args: Vec<&str> = vec!["-s", &serial, "install"];
            if !no_reinstall {
                args.push("-r");
            }
            args.push(&apk);
            let out = adb.run(&args, Duration::from_secs(timeout))?;
            let text = out.combined();
            let mut ok = out.ok() && text.contains("Success");
            let mut output = text.trim().to_string();
            let mut fallback: Option<&str> = None;
            if !ok {
                // The wireless transport can drop mid-install (proot / app switch).
                // Reconnect once before the fallback so the push uses a live transport.
                let _ = adb.resolve_serial();
                // Some devices reset the streaming-install transport. Fall back to
                // push + `pm install`, which uses a different adb path.
                let remote = format!(
                    "/data/local/tmp/adbagent_install_{}.apk",
                    std::process::id()
                );
                let push = adb.run(
                    &["-s", &serial, "push", &apk, &remote],
                    Duration::from_secs(120),
                )?;
                if push.ok() {
                    let install_cmd = if no_reinstall {
                        format!("pm install {}", shell_quote(&remote))
                    } else {
                        format!("pm install -r {}", shell_quote(&remote))
                    };
                    let pm = adb.shell(&install_cmd, Duration::from_secs(timeout))?;
                    let pm_text = pm.combined();
                    let _ = adb.shell(
                        &format!("rm -f {}", shell_quote(&remote)),
                        Duration::from_secs(15),
                    );
                    if pm.ok() && pm_text.contains("Success") {
                        ok = true;
                        fallback = Some("push+pm");
                        output = pm_text.trim().to_string();
                    } else {
                        output = format!("{text}\n--- fallback push+pm ---\n{pm_text}");
                    }
                }
            }
            if json {
                print_json(&json!({
                    "ok": ok, "apk": apk, "output": output,
                    "fallback": fallback,
                }));
            } else {
                println!("{output}");
            }
            Ok(if ok { 0 } else { 1 })
        }
        AppCmd::Start {
            component,
            verify,
            timeout,
        } => {
            let mut comp = component.clone();
            if !comp.contains('/') {
                let out = adb.shell(
                    &format!(
                        "cmd package resolve-activity --brief {}",
                        shell_quote(&comp)
                    ),
                    Duration::from_secs(15),
                )?;
                if !out.ok() {
                    return Err(shell_err(&out));
                }
                comp = out
                    .stdout_string()
                    .lines()
                    .rev()
                    .find(|l| l.contains('/'))
                    .map(|l| l.trim().to_string())
                    .ok_or_else(|| {
                        AppError::new("app", format!("could not resolve launcher for {component}"))
                    })?;
            }
            let out = adb.shell(
                &format!("am start -W -n {}", shell_quote(&comp)),
                Duration::from_secs(timeout),
            )?;
            let text = out.combined();
            let mut ok = out.ok() && !text.contains("Error:") && !text.contains("Exception");
            let field = |name: &str| -> Option<String> {
                text.lines()
                    .find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim().to_string()))
            };
            let (target_package, target_activity) = comp
                .split_once('/')
                .map(|(p, a)| (p, if a.is_empty() { None } else { Some(a) }))
                .unwrap_or((comp.as_str(), None));
            let verify_result = if verify && ok {
                let vr = verify_screen(adb, Some(target_package), target_activity, None);
                ok = ok && vr.verified;
                Some(vr)
            } else {
                None
            };
            let ui_texts = verify_result
                .as_ref()
                .map(|v| v.ui_texts.clone())
                .unwrap_or_default();
            if json {
                print_json(&json!({
                    "ok": ok, "component": comp, "status": field("Status:"),
                    "launch_state": field("LaunchState:"), "activity": field("Activity:"),
                    "total_time": field("TotalTime:"), "wait_time": field("WaitTime:"),
                    "verified": verify_result.as_ref().map(|v| v.verified),
                    "verify": verify_result,
                    "ui_texts": ui_texts, "output": text.trim(),
                }));
            } else {
                print!("{text}");
                if let Some(v) = &verify_result {
                    if !v.verified {
                        eprintln!("verify failed: {}", v.reason);
                    }
                }
                for t in &ui_texts {
                    println!("ui: {t}");
                }
            }
            Ok(if ok { 0 } else { 1 })
        }
        AppCmd::Stop { package } => {
            let out = adb.shell(
                &format!("am force-stop {}", shell_quote(&package)),
                Duration::from_secs(15),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            if json {
                print_json(&json!({ "ok": true, "package": package }));
            } else {
                println!("stopped {package}");
            }
            Ok(0)
        }
        AppCmd::Clear { package } => {
            let out = adb.shell(
                &format!("pm clear {}", shell_quote(&package)),
                Duration::from_secs(20),
            )?;
            let ok = out.ok() && out.stdout_string().contains("Success");
            if json {
                print_json(
                    &json!({ "ok": ok, "package": package, "output": out.combined().trim() }),
                );
            } else {
                print!("{}", out.combined());
            }
            Ok(if ok { 0 } else { 1 })
        }
        AppCmd::List { filter } => {
            let out = adb.shell("pm list packages", Duration::from_secs(20))?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            let mut pkgs: Vec<String> = out
                .stdout_string()
                .lines()
                .filter_map(|l| l.trim().strip_prefix("package:").map(|s| s.to_string()))
                .filter(|p| filter.as_ref().map(|f| p.contains(f)).unwrap_or(true))
                .collect();
            pkgs.sort();
            if json {
                print_json(&json!({ "ok": true, "count": pkgs.len(), "packages": pkgs }));
            } else {
                for p in &pkgs {
                    println!("{p}");
                }
            }
            Ok(0)
        }
        AppCmd::Grant {
            package,
            permission,
        } => {
            let out = adb.shell(
                &format!(
                    "pm grant {} {}",
                    shell_quote(&package),
                    shell_quote(&permission)
                ),
                Duration::from_secs(20),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            let granted = permission_state(adb, &package, &permission)?;
            if json {
                print_json(
                    &json!({ "ok": granted, "package": package, "permission": permission, "granted": granted }),
                );
            } else {
                println!("{package} {permission} granted={granted}");
            }
            Ok(if granted { 0 } else { 1 })
        }
        AppCmd::Revoke {
            package,
            permission,
        } => {
            let out = adb.shell(
                &format!(
                    "pm revoke {} {}",
                    shell_quote(&package),
                    shell_quote(&permission)
                ),
                Duration::from_secs(20),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            let granted = permission_state(adb, &package, &permission)?;
            if json {
                print_json(
                    &json!({ "ok": !granted, "package": package, "permission": permission, "granted": granted }),
                );
            } else {
                println!("{package} {permission} granted={granted}");
            }
            Ok(if !granted { 0 } else { 1 })
        }
        AppCmd::Perms { package } => {
            let out = adb.shell(
                &format!("dumpsys package {}", shell_quote(&package)),
                Duration::from_secs(25),
            )?;
            if !out.ok() {
                return Err(shell_err(&out));
            }
            let lines: Vec<String> = parse_permission_states(&out.stdout_string())
                .into_iter()
                .map(|(p, g)| format!("{p}: granted={g}"))
                .collect();
            if json {
                print_json(&json!({ "ok": true, "package": package, "permissions": lines }));
            } else {
                for l in &lines {
                    println!("{l}");
                }
            }
            Ok(0)
        }
    }
}

fn parse_permission_states(text: &str) -> BTreeMap<String, bool> {
    let mut states: BTreeMap<String, bool> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            continue;
        }
        let Some(idx) = rest.find("granted=") else {
            continue;
        };
        let granted = rest[idx + "granted=".len()..]
            .trim_start()
            .starts_with("true");
        states
            .entry(name.to_string())
            .and_modify(|v| *v |= granted)
            .or_insert(granted);
    }
    states
}

fn permission_state(adb: &mut Adb, package: &str, permission: &str) -> Result<bool> {
    let out = adb.shell(
        &format!("dumpsys package {}", shell_quote(package)),
        Duration::from_secs(25),
    )?;
    if !out.ok() {
        return Err(shell_err(&out));
    }
    Ok(parse_permission_states(&out.stdout_string())
        .get(permission)
        .copied()
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_parser_matches_exact_names_only() {
        let text = "android.permission.CAMERA: granted=false\nandroid.permission.CAMERA_EXTRA: granted=true\nandroid.permission.CAMERA: granted=true\n";
        let states = parse_permission_states(text);
        assert_eq!(states.get("android.permission.CAMERA"), Some(&true));
        assert_eq!(states.get("android.permission.CAMERA_EXTRA"), Some(&true));
        assert_eq!(states.get("android.permission.CAM"), None);
    }

    #[test]
    fn permission_parser_ignores_non_permission_lines() {
        let text = "requested permissions:\n  android.permission.CAMERA\n  android.permission.INTERNET: granted=false\n";
        let states = parse_permission_states(text);
        assert_eq!(states.len(), 1);
        assert_eq!(states.get("android.permission.INTERNET"), Some(&false));
    }

    #[test]
    fn rpc_audit_params_are_hashed() {
        let cmd = Cmd::Rpc {
            cmd: RpcCmd::Call {
                method: "clipboard_set".to_string(),
                params: vec!["text=secret-payload".to_string()],
                timeout: 30,
            },
        };
        let args = audit::sanitize_value(&cmd_audit_args(&cmd));
        let text = serde_json::to_string(&args).unwrap();
        assert!(!text.contains("secret-payload"), "{text}");
        assert!(text.contains("sha256"), "{text}");
    }
}
