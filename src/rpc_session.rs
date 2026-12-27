use crate::adb::{shell_quote, Adb};
use crate::{AppError, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// A long-lived `app_process` RPC agent. One JVM handles many requests over
/// newline-delimited JSON; a timeout or EOF kills it and the next call restarts it.
pub struct RpcSession {
    adb: Adb,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    rx: Option<Receiver<String>>,
    next_id: u64,
}

impl RpcSession {
    pub fn new(adb: &mut Adb, _timeout: Duration) -> Result<Self> {
        let serial = crate::rpc::ensure_dex(adb)?;
        let mut owned = adb.clone();
        owned.serial = Some(serial);
        let mut session = Self {
            adb: owned,
            child: None,
            stdin: None,
            rx: None,
            next_id: 1,
        };
        session.start()?;
        Ok(session)
    }

    fn start(&mut self) -> Result<()> {
        self.stop();
        let script = format!(
            "CLASSPATH={} app_process /system/bin com.adbagent.rpc.Main serve",
            shell_quote(crate::rpc::remote_dex())
        );
        let mut cmd = Command::new(&self.adb.bin);
        cmd.args(self.adb.base_args());
        if let Some(serial) = &self.adb.serial {
            cmd.args(["-s", serial]);
        }
        cmd.args(["shell", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::new("rpc-session", format!("spawn adb: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AppError::new("rpc-session", "no stdin pipe"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::new("rpc-session", "no stdout pipe"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| AppError::new("rpc-session", "no stderr pipe"))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(|l| l.ok()) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(|l| l.ok()) {
                if std::env::var("ADBAGENT_RPC_DEBUG").is_ok() {
                    eprintln!("rpc-session: {line}");
                }
            }
        });
        self.child = Some(child);
        self.stdin = Some(stdin);
        self.rx = Some(rx);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin = None;
        self.rx = None;
    }

    pub fn call(
        &mut self,
        method: &str,
        params: &[(String, String)],
        timeout: Duration,
    ) -> Result<Value> {
        for attempt in 0..2 {
            if self.child.is_none() {
                self.start()?;
            }
            let id = self.next_id;
            self.next_id += 1;
            let mut obj = serde_json::Map::new();
            for (k, v) in params {
                obj.insert(k.clone(), Value::String(v.clone()));
            }
            let request = json!({"id": id, "method": method, "params": obj});
            let line = request.to_string();

            let write_ok = {
                let Some(stdin) = self.stdin.as_mut() else {
                    return Err(AppError::new("rpc-session", "no stdin"));
                };
                stdin
                    .write_all(line.as_bytes())
                    .and_then(|_| stdin.write_all(b"\n"))
                    .and_then(|_| stdin.flush())
                    .is_ok()
            };
            if !write_ok {
                self.stop();
                if attempt == 0 {
                    continue;
                }
                return Err(AppError::new("rpc-session", "write to agent failed"));
            }

            let deadline = Instant::now() + timeout;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    self.stop();
                    if attempt == 0 {
                        break;
                    }
                    return Err(AppError::new("rpc-session", "agent request timed out"));
                }
                let received = {
                    let Some(rx) = self.rx.as_ref() else {
                        return Err(AppError::new("rpc-session", "no reader"));
                    };
                    rx.recv_timeout(remaining)
                };
                match received {
                    Ok(text) => {
                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                            if value.get("id").and_then(Value::as_u64) == Some(id) {
                                return Ok(value);
                            }
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        self.stop();
                        if attempt == 0 {
                            break;
                        }
                        return Err(AppError::new("rpc-session", "agent request timed out"));
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        self.stop();
                        if attempt == 0 {
                            break;
                        }
                        return Err(AppError::new("rpc-session", "agent exited"));
                    }
                }
            }
        }
        Err(AppError::new("rpc-session", "agent request failed"))
    }
}

impl Drop for RpcSession {
    fn drop(&mut self) {
        self.stop();
    }
}
