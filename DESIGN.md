# Design

## Goal

Make the Android Debug Bridge usable by an AI agent without giving the agent a
bare shell and without introducing root, Shizuku, or a specific client SDK.
The product is a small, deterministic tool surface with explicit capability
discovery, structured output, and evidence after actions.

## Layers

```text
AI / MCP client
      |
capability registry (schema 1.0)
      |
CLI commands / MCP stdio server
      |
adb shell + app_process RPC (uid 2000)
```

- **Transport**: the stock `adb` binary handles pairing, connection, and shell
  execution. `--adb`, `--serial`, `--host`, and `--port` make the transport
  explicit.
- **Capability registry**: one table describes every capability, its effect,
  backend, verification method, and probe status. CLI and MCP tools are
  generated/checked against this table.
- **Probe**: rather than assuming that `adb shell` means success, `probe` asks
  the connected ROM what actually works and records `pass`, `blocked`, or
  `unknown`. A blocked result is preserved as blocked.
- **Actions and evidence**: commands return structured JSON and, where possible,
  verify the result (foreground activity, UI text, before/after setting value,
  SHA-256, or a re-read UI node). `wait` exposes observation as a first-class
  primitive.
- **Stale references**: `snapshot` assigns refs to elements and includes a
  content fingerprint. A ref is valid only for the screen that produced it;
  `ui tap --ref` re-reads the screen and refuses a stale ref.
- **RPC bridge**: an app_process JSON-lines agent exposes framework-level
  operations that are not available as shell commands. A persistent session is
  used where repeated calls benefit from it.
- **Safety**: effects are declared as read/write/destructive. State-changing
  commands support `--dry-run`; every call can be logged to JSONL with sensitive
  values redacted or hashed. MCP annotations let clients gate destructive tools
  before they run.

## Non-goals

- Rooting the device or replacing Android's permission model.
- A GUI, device-farm dashboard, or a full automation recorder.
- Hiding ROM restrictions: capabilities are reported honestly when a device or
  ROM refuses an operation.

## Limits of the current release

The tested device is a user-build Android 12 device with no root. Some
privileged operations are blocked for uid 2000, and those statuses are visible
through `capabilities`. UI operations are bounded by the reliability and speed
of `uiautomator dump` on the device. The project keeps the tool count small
enough for an agent to discover and use selectively; MCP clients remain
responsible for confirmation and policy.
