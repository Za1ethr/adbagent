# adbagent

English | [简体中文](README.zh-CN.md)

**Rootless Android control for AI agents: turn the stock `adb` tool into a structured, observable, and verifiable CLI + MCP capability layer.**

adbagent runs with the ordinary ADB shell identity (`uid 2000`). It needs no root, no Shizuku, and no particular AI client. Any agent that can run a command or speak MCP can use it.

Version: **1.0.0**. Tested on Android 12 (user build), with wireless ADB and no root.

## Why

An ADB shell is only the entry point. An agent also needs:

- a **discoverable** catalogue of what this particular device/ROM really permits;
- structured commands and stable error shapes, not ad-hoc text scraping;
- **observation and verification** after each action;
- explicit safety metadata, `--dry-run`, and an audit trail;
- a deterministic **element reference** model so the agent does not tap stale coordinates.

adbagent packages those needs into one Rust binary and an MCP stdio server.

## Features

- **35 capabilities** in a machine-readable registry; `adbagent capabilities --json`.
- **30 MCP tools**, plus server instructions, resources, prompts, tool annotations, and `structuredContent`.
- **UI snapshots with refs**: `adbagent snapshot` emits compact elements such as `e3@a1b2c3d4`. `ui tap --ref` re-reads the screen and refuses a stale reference with `error.kind = stale-ref`.
- **Verified actions**: `app start --verify`, `intent --verify`, `ui tap --verify-id/--verify-text`, and `wait`.
- **Rootless device control**: screenshot, UI tree dump/list, tap, text input (Unicode via clipboard), key events, swipe, app install/start/stop/list/grant/revoke/perms, intents, files with SHA-256 checks, logcat, shell, app_process RPC.
- **Safety and traceability**: `--dry-run` for state-changing commands, effect metadata, MCP annotations, and a JSONL audit log with sensitive argument redaction.
- **Persistent RPC session**: `rpc bench` and MCP `rpc_ping` keep an app_process JSON-lines session alive for lower-latency repeated calls.
- **Portable interface**: JSON in/out from the CLI; JSON-RPC 2.0 over stdio from `adbagent mcp`.

## Requirements

- Linux host. Tested in an Android proot (aarch64) environment; other Linux hosts work when ADB is available.
- Rust stable (the release was built with `1.100.1`).
- `adb` 1.0.41 or newer (wireless `pair`/`connect` and normal USB ADB are supported).
- Android 11+ is recommended for wireless debugging; Android 12 is the main tested device.
- No root, no Shizuku. Some commands are blocked by individual ROMs; use `adbagent probe` to discover the real matrix.

## Build and install

```sh
git clone https://github.com/Za1ethr/adbagent.git
cd adbagent
cargo build --release --locked
install -m 0755 target/release/adbagent ~/.local/bin/adbagent
```

`rpc/rpc.dex` is checked in. To rebuild it after editing `rpc/java/`, run `./rpc/build.sh` (it expects `javac` and Android build-tools `dx`).

## Quick start

```sh
# Wireless debugging: pair first, then connect (the port can change).
adb pair <DEVICE_IP>:<PAIR_PORT> <PAIRING_CODE>
adbagent connect <DEVICE_IP>:<CONNECT_PORT>

# Diagnose and discover.
adbagent doctor --json
adbagent probe --json
adbagent capabilities --json
adbagent capabilities --json --probe

# UI workflow: snapshot -> ref -> tap -> wait.
adbagent --json snapshot
adbagent --json ui tap --ref 'e3@<fingerprint>'
adbagent --json wait --text "Done" --timeout 15

# Text and app workflow.
adbagent --json input text "hello world"
adbagent --json app start com.example.app --verify
adbagent --json app install /path/to/app.apk

# File and diagnostics.
adbagent --json push ./local.txt /sdcard/Download/local.txt
adbagent --json logcat --lines 200 --crash
adbagent --json rpc call input_methods
adbagent --json exec 'id'
```

Global flags go before the subcommand when in doubt: `adbagent --serial <ADB_SERIAL> --json ...`. See `adbagent --help` or `adbagent <command> --help`.

### Preview without touching the device

```sh
adbagent --dry-run --json settings put global example_key 1
adbagent --dry-run --json app stop com.example.app
```

### Waiting for logcat

`wait --logcat RE` waits for a **new** matching entry written after the wait starts (it captures a device logcat cutoff and uses `logcat -d -T <epoch>` on Android 7+). With `--gone`, the logcat check applies to the recent window instead; this distinction is documented in the CLI help.

## MCP

Run adbagent as a stdio MCP server from any MCP-compatible client:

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

Use an absolute path for `command` if the client does not inherit your shell `PATH`. The server exposes 30 tools matching the CLI capabilities; write/destructive tools carry MCP annotations and audit every call. The client remains responsible for confirmation and policy around destructive actions.

## Commands

| Command | Purpose |
|---|---|
| `doctor [--json]` | ADB, device, identity and probe summary; exits 1 without a device |
| `devices [--json]` | List ADB devices |
| `pair <addr> <code>` | Pair wireless debugging |
| `connect <addr>` / `disconnect [addr]` | Connect / disconnect, with saved-address handling |
| `probe [--no-write]` | Run the real capability matrix |
| `capabilities [--probe]` | Machine-readable capability registry (schema 1.0) |
| `mcp` | JSON-RPC 2.0 MCP server over stdio |
| `exec <cmd...>` | Remote shell command with exit code, stdout, stderr |
| `foreground` | Current foreground package/activity |
| `shot [--out PATH]` | PNG screenshot with dimensions and byte count |
| `ui dump` / `ui list` / `ui tap` | Parse, filter and tap the UI tree; tap supports verification flags |
| `snapshot` | Compact UI snapshot with `eN@fingerprint` refs |
| `input text/key/swipe` | Text (ASCII or Unicode), key events, swipe gestures |
| `settings get/put/delete` | Read/write/delete Android settings with before/after comparison |
| `logcat [--lines N] [--grep RE] [--crash] [--clear]` | Dump or filter logcat |
| `wait (--text|--id|--desc|--package|--activity|--logcat)` | Poll until a condition matches (or `--gone`); timeout exits 1 |
| `app install/start/stop/clear/list/grant/revoke/perms` | App lifecycle and permission operations |
| `intent <action> ...` | Send an intent and optionally verify the resulting screen |
| `push` / `pull` | Transfer files with SHA-256 verification |
| `rpc list/call/bench` | app_process RPC agent; `bench` compares persistent-session latency |

## Capabilities and limits

`adbagent capabilities --json` is the source of truth. It reports each capability's `id`, `effect` (`read`, `write`, `destructive`), backends, verification method, and last `probe_status`. Run `adbagent probe` to refresh the matrix for the connected device.

The sample matrix in [CAPABILITIES.md](CAPABILITIES.md) was recorded on Android 12. On that ROM, `settings.put`, `settings.delete`, and some privileged package operations were blocked for uid 2000. Those statuses are reported as blocked, never as success.

### Known limitations

- ROM restrictions: the tested ROM disallows settings writes and some package operations for uid 2000. adbagent reports the refusal and does not bypass it.
- `app_process` one-shot RPC can take several seconds; the persistent session is used by `rpc bench` and MCP `rpc_ping`.
- MCP capability checks are advisory annotations plus audit records; the client is responsible for user confirmation and policy.
- If the ADB server itself disappears (for example, after an app switch in a proot environment), the saved wireless address can be reconnected on the next command.
- No persistent interactive ADB shell, recipe/macro library, full undo UI, or multi-device dashboard yet.

## Testing

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --offline
```

The test suite uses a fake ADB executable for integration tests, so it does not require a connected phone. Device-specific behaviour is covered by `probe` and the capability files.

## License and credits

MIT. See [LICENSE](LICENSE).

- **Claude (Anthropic)** — initial code and documentation, written under the maintainer's direction.
- **Za1ethr** — project direction, review, testing and maintenance.

See [CHANGELOG.md](CHANGELOG.md) for release history and [docs/MCP_REFERENCES.md](docs/MCP_REFERENCES.md) for MCP design references.
