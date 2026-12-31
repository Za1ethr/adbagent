use serde_json::Value;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn fake_adb(dir: &Path) -> PathBuf {
    let path = dir.join("fake-adb");
    let log = dir.join("fake-adb.log");
    let script = format!(
        r#"#!/bin/sh
echo "$@" >> "{log}"
while [ $# -gt 0 ]; do
  case "$1" in
    -H|-P|-s) shift 2 ;;
    *) break ;;
  esac
done
cmd="$1"; shift
case "$cmd" in
  version) echo "Android Debug Bridge version 1.0.41" ;;
  devices)
    if [ "$FAKE_NO_DEVICE" = "1" ]; then
      printf 'List of devices attached\n'
    else
      printf 'List of devices attached\nfake:5555 device product:FAKE model:FAKE device:fake transport_id:1\n'
    fi
    ;;
  connect)
    if [ "$FAKE_CONNECT_FAIL" = "1" ]; then
      echo "failed to connect to $1"
      exit 1
    fi
    echo "connected to $1"
    ;;
  disconnect) echo "disconnected $1" ;;
  push) echo "1 file pushed" ;;
  shell)
    script="$1"
    case "$script" in
      id) echo "uid=2000(shell) gid=2000(shell)" ;;
      "getprop ro.product.model; getprop ro.build.version.release; getprop ro.build.version.sdk; getprop ro.build.type; getprop ro.debuggable; id")
        printf 'FAKE\n12\n31\nuser\n0\nuid=2000(shell)\n' ;;
      "pm list packages") printf 'package:com.example.one\npackage:com.example.two\n' ;;
      "pm list packages 2>/dev/null | wc -l") echo 2 ;;
      "dumpsys -l") printf 'service1\nservice2\n' ;;
      "dumpsys -l 2>/dev/null | wc -l") echo 2 ;;
      "cmd -l") printf 'cmd1\ncmd2\n' ;;
      "cmd -l 2>/dev/null | wc -l") echo 2 ;;
      getenforce) echo Enforcing ;;
      "ls /system/bin/app_process 2>/dev/null || ls /system/bin/app_process64 2>/dev/null") echo /system/bin/app_process ;;
      "for c in "*) if [ "$FAKE_MISSING" = "1" ]; then echo MISSING:cmd; else echo OK; fi ;;
      "dumpsys activity activities | grep -E 'mResumedActivity|topResumedActivity' | head -3")
        echo "    mResumedActivity: ActivityRecord{{abc u0 com.fake/.Main t1}}" ;;
      "cmd package resolve-activity --brief "*) echo "com.fake/.Main" ;;
      "mkdir -p /data/local/tmp/adbagent") echo "" ;;
      *"Main 'batch'"*)
        echo '{{"ok":true,"method":"batch","uid":2000,"results":{{"input_methods":{{"count":1}},"packages":{{"count":2}}}}}}'
        ;;
      *"Main 'ping'"*)
        echo '{{"ok":true,"method":"ping","uid":2000,"sdk":31,"model":"FAKE","release":"12"}}'
        ;;
      *"Main 'clipboard_get'"*)
        echo '{{"ok":true,"method":"clipboard_get","uid":2000,"result":{{"has_clip":true,"text":"ORIGINAL","via":"binder"}}}}'
        ;;
      *"Main 'clipboard_set'"*)
        echo '{{"ok":true,"method":"clipboard_set","uid":2000,"result":{{"set":true,"text":"x","via":"binder"}}}}'
        ;;
      "CLASSPATH="*)
        echo '{{"ok":true,"method":"list","uid":2000,"methods":["ping","input_methods"]}}'
        ;;
      "settings get global adb_enabled") echo 0 ;;
      "settings put "*) echo "Exception occurred while executing 'put':"; echo "java.lang.SecurityException: Permission denial"; exit 255 ;;
      "settings delete "*) echo "java.lang.SecurityException: Permission denial"; exit 255 ;;
      "ime list -s") echo "java.lang.SecurityException: Permission denial"; exit 255 ;;
      "logcat -d -t 1") echo "--------- beginning of main" ;;
      "date +%s.%N") echo "100.500000" ;;
      "date +%s") echo "100" ;;
      "logcat -d -T 100.500000")
        if [ "$FAKE_LOGCAT_NEW" = "1" ]; then
          echo "12-27 00:00:01.000 I/FAKE: NEWMATCH"
        else
          echo "12-27 00:00:00.000 I/FAKE: old entry"
        fi
        ;;
      "logcat -d -t 200") echo "12-27 00:00:00.000 I/FAKE: OLDMATCH" ;;
      "am start -W -n "*) echo "Status: ok"; echo "LaunchState: COLD"; echo "Activity: com.fake/.Main"; echo "TotalTime: 50"; echo "WaitTime: 60" ;;
      "input tap "*) echo "tap: $script" >> "{log}" ;;
      "uiautomator dump "*)
        if [ "$FAKE_NO_UI" = "1" ]; then
          echo "__RC=1"
        elif [ "$FAKE_NONCLICKABLE" = "1" ]; then
          printf '%s\n' "<?xml version='1.0'?><hierarchy rotation=\"0\"><node text=\"Hello\" resource-id=\"com.example:id/hello\" class=\"android.widget.TextView\" package=\"com.example\" content-desc=\"\" clickable=\"false\" enabled=\"true\" bounds=\"[100,200][300,400]\" /></hierarchy>"
          echo "__RC=0"
        else
          printf '%s\n' "<?xml version='1.0'?><hierarchy rotation=\"0\"><node text=\"Hello\" resource-id=\"com.example:id/hello\" class=\"android.widget.TextView\" package=\"com.example\" content-desc=\"\" clickable=\"true\" enabled=\"true\" bounds=\"[100,200][300,400]\" /></hierarchy>"
          echo "__RC=0"
        fi
        ;;
      *) echo "fake shell: $script" ;;
    esac
    ;;
  exec-out)
    if [ "$1" = "screencap" ]; then
      printf '\211PNG\r\n\032\n\000\000\000\015IHDR\000\000\002\320\000\000\006\100'
    else
      echo "fake exec-out: $*" >&2; exit 1
    fi
    ;;
  *) echo "fake adb: $cmd" >&2; exit 1 ;;
esac
"#,
        log = log.display()
    );
    fs::write(&path, script).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "adbagent-cli-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(adb: &Path, dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_adbagent"));
    cmd.arg("--adb")
        .arg(adb)
        .args(args)
        .env("ADBAGENT_STATE", dir.join("state.json"));
    cmd.output().unwrap()
}

fn run_with_env(adb: &Path, dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_adbagent"));
    cmd.arg("--adb")
        .arg(adb)
        .args(args)
        .env("ADBAGENT_STATE", dir.join("state.json"));
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout was not json: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn devices_json_parses_fake_device() {
    let dir = temp_dir("devices");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "devices"]);
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["devices"][0]["serial"], "fake:5555");
    assert_eq!(v["devices"][0]["state"], "device");
}

#[test]
fn exec_json_reports_stdout_and_exit_code() {
    let dir = temp_dir("exec");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "exec", "echo hi"]);
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["exit_code"], 0);
    assert!(v["stdout"]
        .as_str()
        .unwrap()
        .contains("fake shell: echo hi"));
}

#[test]
fn ui_tap_finds_node_and_sends_center_coordinates() {
    let dir = temp_dir("tap");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "ui", "tap", "--text", "Hello"]);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["x"], 200);
    assert_eq!(v["y"], 300);
    let log = fs::read_to_string(dir.join("fake-adb.log")).unwrap();
    assert!(log.contains("tap: input tap 200 300"), "log={log}");
}

#[test]
fn shot_writes_png_and_reports_dimensions() {
    let dir = temp_dir("shot");
    let adb = fake_adb(&dir);
    let png = dir.join("out.png");
    let out = run(
        &adb,
        &dir,
        &["--json", "shot", "--out", png.to_str().unwrap()],
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["width"], 720);
    assert_eq!(v["height"], 1600);
    assert!(png.exists());
    assert_eq!(&fs::read(&png).unwrap()[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn blocked_settings_put_is_structured_error() {
    let dir = temp_dir("settings");
    let adb = fake_adb(&dir);
    let out = run(
        &adb,
        &dir,
        &["--json", "settings", "put", "global", "k", "v"],
    );
    assert!(!out.status.success());
    let v = json(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["kind"], "blocked");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("SecurityException"));
}

#[test]
fn doctor_without_device_fails_and_keeps_fields() {
    let dir = temp_dir("doctor-nodevice");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &["--json", "-s", "bogus:9999", "doctor"],
        &[("FAKE_NO_DEVICE", "1"), ("FAKE_CONNECT_FAIL", "1")],
    );
    assert!(!out.status.success());
    let v = json(&out);
    assert_eq!(v["ok"], false);
    assert!(v["selected"].is_null());
    assert!(v["device_error"].as_str().unwrap().contains("not online"));
    assert_eq!(v["probe"]["fail"], 0);
    assert_eq!(v["probe"]["pass"], 0);
    assert_eq!(v["probe"]["unknown"], 0);
    assert!(v["probe"]["checks"].as_array().unwrap().is_empty());
}

#[test]
fn app_start_verify_fails_when_ui_is_missing() {
    let dir = temp_dir("verify-noui");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &["--json", "app", "start", "com.fake/.Main", "--verify"],
        &[("FAKE_NO_UI", "1"), ("ADBAGENT_VERIFY_TIMEOUT_MS", "250")],
    );
    assert!(!out.status.success());
    let v = json(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["verified"], false);
    assert_eq!(v["verify"]["verified"], false);
    assert!(v["ui_texts"].as_array().unwrap().is_empty());
}

#[test]
fn probe_reports_missing_commands() {
    let dir = temp_dir("probe-missing");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &["--json", "probe", "--no-write"],
        &[("FAKE_MISSING", "1")],
    );
    let v = json(&out);
    let checks = v["checks"].as_array().unwrap();
    let cmds = checks.iter().find(|c| c["id"] == "shell.commands").unwrap();
    assert_ne!(cmds["status"], "pass");
    assert!(cmds["detail"].as_str().unwrap().contains("cmd"));
}

#[test]
fn ui_tap_rejects_nonclickable_without_override() {
    let dir = temp_dir("tap-nonclickable");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &["--json", "ui", "tap", "--text", "Hello"],
        &[("FAKE_NONCLICKABLE", "1")],
    );
    assert!(!out.status.success());
    let v = json(&out);
    assert_eq!(v["error"]["kind"], "not-clickable");

    let out = run_with_env(
        &adb,
        &dir,
        &[
            "--json",
            "ui",
            "tap",
            "--text",
            "Hello",
            "--allow-nonclickable",
        ],
        &[("FAKE_NONCLICKABLE", "1")],
    );
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["verified"], false);
    assert_eq!(v["effect_checked"], false);
    assert!(v["warning"].as_str().unwrap().contains("not clickable"));
}

#[test]
fn connect_reports_state_save_failure() {
    let dir = temp_dir("connect-save");
    let adb = fake_adb(&dir);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_adbagent"));
    let out = cmd
        .arg("--adb")
        .arg(&adb)
        .args(["--json", "connect", "fake:5555"])
        .env("ADBAGENT_STATE", "/proc/adbagent-no-such-dir/state.json")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let v = json(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["saved"], false);
    assert!(v["save_error"].is_string());
}

#[test]
fn rpc_list_parses_agent_json() {
    let dir = temp_dir("rpc-list");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "rpc", "list"]);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["uid"], 2000);
    assert_eq!(v["methods"][1], "input_methods");
}

#[test]
fn rpc_call_ping_keeps_top_level_fields() {
    let dir = temp_dir("rpc-ping");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "rpc", "call", "ping"]);
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["sdk"], 31);
    assert_eq!(v["model"], "FAKE");
    assert_eq!(v["release"], "12");
}

#[test]
fn intent_verify_fails_without_ui() {
    let dir = temp_dir("intent-verify-noui");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &[
            "--json",
            "intent",
            "android.intent.action.MAIN",
            "--component",
            "com.fake/.Main",
            "--verify",
        ],
        &[("FAKE_NO_UI", "1"), ("ADBAGENT_VERIFY_TIMEOUT_MS", "250")],
    );
    assert!(!out.status.success());
    let v = json(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["verified"], false);
    assert_eq!(v["verify"]["verified"], false);
}

#[test]
fn disconnect_clears_saved_address() {
    let dir = temp_dir("disconnect");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "connect", "fake:5555"]);
    assert!(out.status.success());
    let out = run(&adb, &dir, &["--json", "disconnect", "fake:5555"]);
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["state_cleared"], true);
    let state = fs::read_to_string(dir.join("state.json")).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();
    assert!(state["last_address"].is_null());
}

#[test]
fn rpc_call_batch_keeps_results() {
    let dir = temp_dir("rpc-batch");
    let adb = fake_adb(&dir);
    let out = run(
        &adb,
        &dir,
        &[
            "--json",
            "rpc",
            "call",
            "batch",
            "methods=input_methods,packages",
        ],
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["results"]["packages"]["count"], 2);
    assert_eq!(v["results"]["input_methods"]["count"], 1);
}

#[test]
fn input_text_restores_clipboard() {
    let dir = temp_dir("input-clipboard");
    let adb = fake_adb(&dir);
    let out = run(
        &adb,
        &dir,
        &[
            "--json",
            "input",
            "text",
            "中文测试🙂",
            "--method",
            "clipboard",
        ],
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["method"], "clipboard-paste");
    assert_eq!(v["clipboard_restored"], true);
    let log = fs::read_to_string(dir.join("fake-adb.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    let set_new = lines
        .iter()
        .position(|l| l.contains("Main 'clipboard_set'") && l.contains("中文测试🙂"))
        .expect("new clipboard set");
    let paste = lines
        .iter()
        .position(|l| l.contains("input keyevent 279"))
        .expect("paste keyevent");
    let restore = lines
        .iter()
        .position(|l| l.contains("Main 'clipboard_set'") && l.contains("ORIGINAL"))
        .expect("restore clipboard set");
    assert!(set_new < paste && paste < restore, "log={log}");
}

#[test]
fn input_text_keep_clipboard_skips_restore() {
    let dir = temp_dir("input-keep-clipboard");
    let adb = fake_adb(&dir);
    let out = run(
        &adb,
        &dir,
        &[
            "--json",
            "input",
            "text",
            "中文测试🙂",
            "--method",
            "clipboard",
            "--keep-clipboard",
        ],
    );
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["keep_clipboard"], true);
    assert!(v["clipboard_restored"].is_null());
    let log = fs::read_to_string(dir.join("fake-adb.log")).unwrap();
    assert!(!log.contains("ORIGINAL"), "log={log}");
}

#[test]
fn capabilities_registry_is_machine_readable() {
    let dir = temp_dir("capabilities");
    let adb = fake_adb(&dir);
    let out = run(&adb, &dir, &["--json", "capabilities"]);
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["schema_version"], "1.0");
    let caps = v["capabilities"].as_array().unwrap();
    assert!(caps.len() >= 20);
    let mut ids = std::collections::HashSet::new();
    for c in caps {
        assert!(ids.insert(c["id"].as_str().unwrap().to_string()));
        let effect = c["effect"].as_str().unwrap();
        assert!(matches!(effect, "read" | "write" | "destructive"));
        assert!(c["probe_status"].is_string());
    }
}

#[test]
fn dry_run_does_not_call_adb_and_audits() {
    let dir = temp_dir("dry-run");
    let adb = fake_adb(&dir);
    let audit = dir.join("audit.jsonl");
    let out = run_with_env(
        &adb,
        &dir,
        &["--json", "--dry-run", "settings", "put", "global", "k", "v"],
        &[("ADBAGENT_AUDIT_LOG", audit.to_str().unwrap())],
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["effect"], "write");
    assert!(
        !dir.join("fake-adb.log").exists(),
        "dry-run must not call adb"
    );
    let line = fs::read_to_string(&audit).unwrap();
    let rec: Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
    assert_eq!(rec["dry_run"], true);
    assert_eq!(rec["operation"], "settings.put");
    assert_eq!(rec["effect"], "write");
    assert!(rec["args"]["value"]["sha256"].is_string());
}

#[test]
fn mcp_initialize_list_and_call() {
    let dir = temp_dir("mcp");
    let adb = fake_adb(&dir);
    let mut child = Command::new(env!("CARGO_BIN_EXE_adbagent"))
        .arg("--adb")
        .arg(&adb)
        .arg("mcp")
        .env("ADBAGENT_STATE", dir.join("state.json"))
        .env("ADBAGENT_AUDIT_LOG", dir.join("audit.jsonl"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"test","version":"1"}}}}}}"#).unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{{}}}}"#
        )
        .unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"adbagent_devices","arguments":{{}}}}}}"#).unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"adbagent_foreground","arguments":{{}}}}}}"#).unwrap();
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "adbagent");
    let tools = lines[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 8);
    let devices: Value =
        serde_json::from_str(lines[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(devices["ok"], true);
    assert_eq!(devices["devices"][0]["serial"], "fake:5555");
    let fg: Value =
        serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(fg["package"], "com.fake");
}

#[test]
fn wait_logcat_ignores_entries_from_before_the_wait() {
    let dir = temp_dir("wait-logcat-old");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &[
            "--json",
            "wait",
            "--logcat",
            "OLDMATCH",
            "--timeout",
            "0.2",
            "--interval-ms",
            "100",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json(&out)["error"]["kind"], "timeout");
    let log = fs::read_to_string(dir.join("fake-adb.log")).unwrap();
    assert!(log.contains("logcat -d -T 100.500000"), "log={log}");
    assert!(!log.contains("logcat -d -t 200"), "log={log}");
}

#[test]
fn wait_logcat_sees_a_new_matching_entry() {
    let dir = temp_dir("wait-logcat-new");
    let adb = fake_adb(&dir);
    let out = run_with_env(
        &adb,
        &dir,
        &[
            "--json",
            "wait",
            "--logcat",
            "NEWMATCH",
            "--timeout",
            "0.5",
            "--interval-ms",
            "100",
        ],
        &[("FAKE_LOGCAT_NEW", "1")],
    );
    assert_eq!(out.status.code(), Some(0));
    let value = json(&out);
    assert_eq!(value["matched"], true);
    assert_eq!(value["conditions"][0]["kind"], "logcat");
}
