# adbagent

[English](README.md) | 简体中文

**给 AI Agent 用的无 root Android 控制层：把 `adb` 变成有结构、可观测、可验证的 CLI + MCP 能力层。**

adbagent 使用普通 ADB shell 身份（`uid 2000`），不需要 root、不需要 Shizuku，也不绑定某个 AI 客户端。任何能执行命令或接入 MCP 的 Agent 都可以使用。

版本：**1.0.0**。在 Android 12（user build）的无 root 无线 ADB 环境测试。

## 主要能力

- **35 个能力**，通过 `adbagent capabilities --json` 机器可读。
- **30 个 MCP 工具**，支持 server instructions、resources、prompts、工具 annotations 和 `structuredContent`。
- **UI 快照与 ref**：`adbagent snapshot` 输出 `e3@a1b2c3d4` 这样的元素引用；`ui tap --ref` 会重新读取屏幕，指纹变化时返回 `stale-ref`，不点击。
- **可验证操作**：`app start --verify`、`intent --verify`、`ui tap --verify-id/--verify-text`、`wait`。
- **设备控制**：截图、UI 树解析、点击、文本输入（Unicode 通过剪贴板）、按键、滑动、应用安装/启停/列表/权限、Intent、文件传输与 SHA-256 校验、logcat、shell、app_process RPC。
- **安全与追踪**：`--dry-run`、effect 元数据、MCP annotations、JSONL 审计日志、敏感参数脱敏。
- **持久 RPC 会话**：`rpc bench` 与 MCP `rpc_ping` 复用 app_process JSON-lines 会话，降低重复调用延迟。
- **跨客户端**：CLI JSON 输出；`adbagent mcp` 提供 stdio JSON-RPC 2.0 服务。

## 环境要求

- Linux 主机（已在 Android proot aarch64 环境测试）。
- Rust stable（发布构建使用 `1.100.1`）。
- `adb` 1.0.41 或更新版本。
- Android 11+ 无线调试体验更好；Android 12 是主要测试环境。
- 不需要 root。部分能力受 ROM 限制，用 `adbagent probe` 查看真实能力矩阵。

## 构建与安装

```sh
git clone https://github.com/Za1ethr/adbagent.git
cd adbagent
cargo build --release --locked
install -m 0755 target/release/adbagent ~/.local/bin/adbagent
```

`rpc/rpc.dex` 已随仓库提交；修改 `rpc/java/` 后可重新运行 `./rpc/build.sh` 生成。

## 快速开始

```sh
# 无线调试：先配对，再连接（端口可能变化）
adb pair <DEVICE_IP>:<PAIR_PORT> <PAIRING_CODE>
adbagent connect <DEVICE_IP>:<CONNECT_PORT>

# 诊断与能力发现
adbagent doctor --json
adbagent probe --json
adbagent capabilities --json
adbagent capabilities --json --probe

# UI 流程：快照 → ref → 点击 → 等待
adbagent --json snapshot
adbagent --json ui tap --ref 'e3@<fingerprint>'
adbagent --json wait --text "完成" --timeout 15

# 文本与应用
adbagent --json input text "hello 世界"
adbagent --json app start com.example.app --verify

# 文件与日志
adbagent --json push ./local.txt /sdcard/Download/local.txt
adbagent --json logcat --lines 200 --crash
adbagent --json rpc call input_methods
```

全局选项建议放在子命令前：`adbagent --serial <ADB_SERIAL> --json ...`。更多用法见 `adbagent --help`。

### 预演

```sh
adbagent --dry-run --json settings put global example_key 1
adbagent --dry-run --json app stop com.example.app
```

### 等待 logcat

`wait --logcat RE` 默认等待命令开始后**新写入**的匹配日志（使用 `logcat -d -T <epoch>`）；`--gone` 时则检查最近的滚动窗口。具体语义见 CLI 帮助。

## MCP

```json
{
  "mcpServers": {
    "adbagent": {
      "command": "adbagent",
      "args": ["mcp"]
    }
  }
}
```

如果客户端不继承 shell 的 PATH，请把 `command` 写成绝对路径。MCP 服务暴露 30 个工具；write/destructive 工具带 annotations，每次调用都记录审计。客户端仍需负责确认和策略。

## 能力与限制

`adbagent capabilities --json` 是能力事实来源，包含每个能力的 `id`、`effect`、backend、验证方式和最近一次 `probe_status`。运行 `adbagent probe` 刷新当前设备的矩阵。快照结果见 [CAPABILITIES.md](CAPABILITIES.md)。

测试的 Android 12 ROM 对 uid 2000 关闭了 settings 写入/删除等操作，这些状态被如实标记为 blocked，不会绕过。

### 已知限制

- 不同 ROM 权限不同，部分操作会被拒绝。
- app_process 一次性 RPC 可能需要数秒；持久会话目前用于 `rpc bench` 和 MCP `rpc_ping`。
- MCP 只提供 annotations 与审计记录，是否确认由客户端负责。
- proot 环境切换应用后 ADB server 可能消失；下次命令会按保存的无线地址重连。
- 还没有持久交互式 adb shell、recipe/宏录制、完整撤销 UI 和多设备面板。

## 测试

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --offline
```

集成测试使用 fake ADB，不需要连接真机。

## 许可证与致谢

MIT，见 [LICENSE](LICENSE)。

- **Claude (Anthropic)** — 初始代码与文档，在维护者指导下完成。
- **Za1ethr** — 项目方向、审查、测试与维护。

历史和 MCP 设计参考见 [CHANGELOG.md](CHANGELOG.md) 和 [docs/MCP_REFERENCES.md](docs/MCP_REFERENCES.md)。
