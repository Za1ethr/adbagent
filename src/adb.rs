use crate::{state, AppError, Result};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub product: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: i32,
    pub timed_out: bool,
}

impl CmdOutput {
    pub fn ok(&self) -> bool {
        self.code == 0 && !self.timed_out
    }

    pub fn stdout_string(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_string(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    pub fn combined(&self) -> String {
        let mut s = self.stdout_string();
        if !self.stderr.is_empty() {
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
            s.push_str(&self.stderr_string());
        }
        s
    }
}

pub fn parse_devices(text: &str) -> Vec<Device> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("List of devices")
            || line.starts_with("* daemon")
            || line.starts_with("adb server")
        {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let mut d = Device {
            serial: serial.to_string(),
            state: state.to_string(),
            model: None,
            product: None,
            device: None,
            transport_id: None,
        };
        for token in parts {
            if let Some((k, v)) = token.split_once(':') {
                match k {
                    "model" => d.model = Some(v.to_string()),
                    "product" => d.product = Some(v.to_string()),
                    "device" => d.device = Some(v.to_string()),
                    "transport_id" => d.transport_id = Some(v.to_string()),
                    _ => {}
                }
            }
        }
        out.push(d);
    }
    out
}

/// Quote one value so the remote POSIX shell sees it as a single literal word.
pub fn shell_quote(value: &str) -> String {
    let mut s = String::with_capacity(value.len() + 2);
    s.push('\'');
    for c in value.chars() {
        if c == '\'' {
            s.push_str("'\\''");
        } else {
            s.push(c);
        }
    }
    s.push('\'');
    s
}

#[derive(Debug, Clone)]
pub struct Adb {
    pub bin: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub serial: Option<String>,
}

impl Adb {
    pub fn new(
        bin: String,
        host: Option<String>,
        port: Option<u16>,
        serial: Option<String>,
    ) -> Self {
        Self {
            bin,
            host,
            port,
            serial,
        }
    }

    pub fn base_args(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(h) = &self.host {
            v.push("-H".to_string());
            v.push(h.clone());
        }
        if let Some(p) = self.port {
            v.push("-P".to_string());
            v.push(p.to_string());
        }
        v
    }

    fn run_full(&self, args: &[String], timeout: Duration) -> Result<CmdOutput> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| AppError::new("adb", format!("failed to start {}: {e}", self.bin)))?;
        let mut stdout_pipe = child.stdout.take().expect("stdout pipe");
        let mut stderr_pipe = child.stderr.take().expect("stderr pipe");
        let out_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout_pipe.read_to_end(&mut buf);
            buf
        });
        let err_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr_pipe.read_to_end(&mut buf);
            buf
        });

        let start = Instant::now();
        let mut timed_out = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if start.elapsed() >= timeout {
                        timed_out = true;
                        let _ = child.kill();
                        break child
                            .wait()
                            .map_err(|e| AppError::new("adb", e.to_string()))?;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(AppError::new("adb", e.to_string())),
            }
        };
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        let code = status.code().unwrap_or(if timed_out { -1 } else { 128 });
        Ok(CmdOutput {
            stdout,
            stderr,
            code,
            timed_out,
        })
    }

    pub fn run(&self, args: &[&str], timeout: Duration) -> Result<CmdOutput> {
        let mut full = self.base_args();
        full.extend(args.iter().map(|s| s.to_string()));
        self.run_full(&full, timeout)
    }

    pub fn list_devices(&self) -> Result<Vec<Device>> {
        let out = self.run(&["devices", "-l"], Duration::from_secs(20))?;
        if out.timed_out {
            return Err(AppError::new("timeout", "adb devices timed out"));
        }
        if out.code != 0 {
            return Err(AppError::new(
                "adb",
                format!("adb devices failed: {}", out.combined().trim()),
            ));
        }
        Ok(parse_devices(&out.stdout_string()))
    }

    /// List devices, reconnecting the saved wireless address once when nothing is
    /// online. This keeps `devices` consistent with `resolve_serial`, which already
    /// reconnects after the adb server disappears (common in proot/app switches).
    pub fn list_devices_reconnect(&mut self) -> Result<Vec<Device>> {
        let mut devs = self.list_devices()?;
        if !devs.iter().any(|d| d.state == "device") {
            if let Ok(st) = state::load() {
                if let Some(addr) = st.last_address {
                    if addr.contains(':') {
                        let _ = self.run(&["connect", &addr], Duration::from_secs(20));
                        devs = self.list_devices()?;
                    }
                }
            }
        }
        Ok(devs)
    }

    /// Pick the serial for the next command, reconnecting the saved wireless
    /// address once if the transport disappeared (common after app switches).
    pub fn resolve_serial(&mut self) -> Result<String> {
        let explicit = self.serial.clone().filter(|s| !s.is_empty());
        let mut devs = self.list_devices()?;

        if let Some(serial) = &explicit {
            if devs
                .iter()
                .any(|d| &d.serial == serial && d.state == "device")
            {
                return Ok(serial.clone());
            }
            if serial.contains(':') {
                let _ = self.run(&["connect", serial], Duration::from_secs(20));
                devs = self.list_devices()?;
                if devs
                    .iter()
                    .any(|d| &d.serial == serial && d.state == "device")
                {
                    return Ok(serial.clone());
                }
            }
            let state = devs
                .iter()
                .find(|d| &d.serial == serial)
                .map(|d| d.state.as_str())
                .unwrap_or("missing");
            return Err(AppError::new(
                "device",
                format!("device {serial} is not online (state: {state})"),
            ));
        }

        if !devs.iter().any(|d| d.state == "device") {
            if let Ok(st) = state::load() {
                if let Some(addr) = st.last_address {
                    if addr.contains(':') {
                        let _ = self.run(&["connect", &addr], Duration::from_secs(20));
                        devs = self.list_devices()?;
                    }
                }
            }
        }

        let online: Vec<&Device> = devs.iter().filter(|d| d.state == "device").collect();
        match online.len() {
            1 => {
                let serial = online[0].serial.clone();
                self.serial = Some(serial.clone());
                Ok(serial)
            }
            0 => {
                let states: Vec<String> = devs
                    .iter()
                    .map(|d| format!("{}:{}", d.serial, d.state))
                    .collect();
                let extra = if states.is_empty() {
                    String::new()
                } else {
                    format!(" (seen: {})", states.join(", "))
                };
                Err(AppError::new(
                    "device",
                    format!(
                        "no online adb device{extra}; run `adbagent connect <host:port>` after enabling wireless debugging"
                    ),
                ))
            }
            _ => {
                let serials: Vec<&str> = online.iter().map(|d| d.serial.as_str()).collect();
                Err(AppError::new(
                    "device",
                    format!(
                        "multiple devices online ({}); use --serial",
                        serials.join(", ")
                    ),
                ))
            }
        }
    }

    fn transport_failure(out: &CmdOutput) -> bool {
        let text = out.combined().to_ascii_lowercase();
        text.contains("no devices/emulators found")
            || text.contains("device not found")
            || text.contains("device offline")
            || text.contains("no online adb device")
            || text.contains("protocol fault")
            || text.contains("connection reset by peer")
    }

    pub fn shell(&mut self, script: &str, timeout: Duration) -> Result<CmdOutput> {
        let mut last = None;
        for attempt in 0..2 {
            let serial = self.resolve_serial()?;
            let out = self.run(&["-s", &serial, "shell", script], timeout)?;
            if out.timed_out || out.ok() || !Self::transport_failure(&out) {
                return Ok(out);
            }
            last = Some(out);
            if attempt == 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        Ok(last.expect("loop ran at least once"))
    }

    pub fn exec_out(&mut self, args: &[&str], timeout: Duration) -> Result<CmdOutput> {
        let mut last = None;
        for attempt in 0..2 {
            let serial = self.resolve_serial()?;
            let mut full: Vec<&str> = vec!["-s", &serial, "exec-out"];
            full.extend(args.iter().copied());
            let out = self.run(&full, timeout)?;
            if out.timed_out || out.ok() || !Self::transport_failure(&out) {
                return Ok(out);
            }
            last = Some(out);
            if attempt == 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        Ok(last.expect("loop ran at least once"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_devices_list() {
        let text = "List of devices attached\n192.0.2.10:5555       device product:FAKE model:FAKE device:fake transport_id:1\n\n";
        let d = parse_devices(text);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].serial, "192.0.2.10:5555");
        assert_eq!(d[0].state, "device");
        assert_eq!(d[0].model.as_deref(), Some("FAKE"));
        assert_eq!(d[0].transport_id.as_deref(), Some("1"));
    }

    #[test]
    fn parses_unauthorized_and_offline() {
        let text = "List of devices attached\nabc unauthorized\nusb:1 offline transport_id:2\n";
        let d = parse_devices(text);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].state, "unauthorized");
        assert_eq!(d[1].serial, "usb:1");
        assert_eq!(d[1].state, "offline");
        assert_eq!(d[1].transport_id.as_deref(), Some("2"));
    }

    #[test]
    fn shell_quote_handles_single_quotes() {
        assert_eq!(shell_quote("abc"), "'abc'");
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote(""), "''");
    }
}
