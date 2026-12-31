# Changelog

## Unreleased — 2026-12-31

Wireless ADB verification on OPPO A56 5G (Android 12, user build, uid 2000). Fixes:

- `rpc call ping` now keeps top-level result fields (`sdk`, `model`, `release`); before, only `result`/`results` were forwarded and ping's payload was dropped.
- `devices` and the MCP `adbagent://devices` resource reconnect the saved wireless address when the adb server restarts, matching the existing auto-reconnect used by other commands.
- `app install` reconnects once before falling back to push + `pm install` after a dropped transport.
- `doctor`'s read-only probe no longer downgrades previously saved blocked/pass probe statuses to unknown.
- `probe` retries the RPC batch once when app_process returns no JSON.

## 1.0.0 — 2026-12-27

First stable release.

- **Capability registry**: 35 machine-readable capabilities (`adbagent capabilities --json`, schema 1.0) with effect, backends, verification method, and last probe status.
- **MCP server**: 30 tools over stdio JSON-RPC, with server instructions, resources, prompts, tool annotations, and `structuredContent`.
- **Verified element refs**: `adbagent snapshot` emits compact `eN@fingerprint` refs; `ui tap --ref` rejects stale screens with `stale-ref` instead of clicking.
- **Wait and observation**: UI text/id/desc, foreground package/activity, and logcat waiting, with timeout and `--gone` modes. Logcat waits for new entries written after the command starts.
- **Device control**: screenshot, UI tree, tap, text (ASCII/Unicode), key, swipe, app install/start/stop/list/grant/revoke/perms, intents, settings, file push/pull with SHA-256, logcat, shell, and app_process RPC.
- **Safety and audit**: `--dry-run`, effect metadata, MCP annotations, JSONL audit records, sensitive-parameter redaction, and stale-ref refusal.
- **Persistent RPC session** for lower-latency repeated app_process calls (used by `rpc bench` and MCP `rpc_ping`).
- **Docs and CI**: README, capability matrix, MCP research notes, MIT license, GitHub Actions.

## 0.5.0 — 2026-12-27

- Added `snapshot` with element refs and stale-ref verification.
- Added MCP instructions, resources, prompts, annotations, and `structuredContent`; 30 MCP tools.
- Added `docs/MCP_REFERENCES.md` with public-project research.

## 0.4.0 — 2026-12-27

- Expanded MCP tools from 8 to 29; added `wait`, input key/swipe, settings, logcat, app lifecycle/permission operations, intents, file transfer, shell, and RPC tools.
- Added Unicode text input and clipboard restoration.

## 0.3.0 — 2026-12-27

- Introduced the capability registry, MCP stdio server, persistent RPC session, audit log, and dry-run support.
- Added `app_process` RPC for framework APIs available to uid 2000.

## 0.2.0 — 2026-12-27

- Added verification for launches, intents, and UI actions.
- Fixed device-state handling, process status, capability probing, and clickable-node targeting.

## 0.1.0 — 2026-12-27

- Initial rootless ADB CLI: doctor, device management, screenshots, UI dump/tap, app control, file transfer, logcat, and settings.
