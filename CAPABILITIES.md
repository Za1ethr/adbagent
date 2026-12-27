# Capability matrix

`adbagent capabilities --json` is the source of truth (schema 1.0). The table below is a snapshot from the Android 12 test device; probe statuses are device/ROM-specific. Run `adbagent probe` to refresh them for your device.

The matrix contains **35 capabilities**. `adbagent mcp` exposes **30 MCP tools** built from the same capability layer.

| Capability | Effect | Probe status | Description |
|---|---|---|---|
| `devices` | read | unknown | List adb devices and their state |
| `doctor` | read | pass | Show adb, device, identity and probe summary |
| `probe` | read | pass | Run the real capability matrix |
| `shot` | read | pass | Capture a PNG screenshot |
| `foreground` | read | unknown | Read the foreground package and activity |
| `snapshot` | read | pass | Compact UI snapshot with stable element refs (eN@fingerprint); take one before ref-based actions |
| `ui.dump` | read | pass | Dump parsed UI hierarchy nodes |
| `ui.list` | read | pass | List meaningful UI nodes with filters |
| `ui.tap` | write | pass | Tap a clickable UI node, optionally verify a counter/text change |
| `input.text` | write | pass | Type ASCII or Unicode text into the focused field |
| `input.key` | write | pass | Send an Android keyevent |
| `input.swipe` | write | pass | Send a swipe gesture |
| `settings.get` | read | pass | Read one Android setting |
| `settings.put` | write | blocked | Write one Android setting and compare before/after |
| `settings.delete` | destructive | blocked | Delete one Android setting and compare before/after |
| `wait` | read | pass | Wait until UI text/id/desc, foreground package/activity, or a logcat pattern appears (or disappears) |
| `logcat` | read | pass | Dump and filter logcat |
| `app.install` | write | pass | Install an APK with streamed and push+pm fallback |
| `app.start` | write | pass | Start an app and optionally verify foreground + first screen |
| `app.stop` | write | pass | Force-stop an app |
| `app.clear` | destructive | pass | Clear an app's data |
| `app.list` | read | pass | List installed packages |
| `app.grant` | write | pass | Grant a runtime permission and verify state |
| `app.revoke` | write | pass | Revoke a runtime permission and verify state |
| `app.perms` | read | pass | Read exact granted state for package permissions |
| `intent` | write | pass | Send an Intent and parse the target Activity |
| `push` | write | pass | Push a file and verify SHA-256 |
| `pull` | read | pass | Pull a file and verify SHA-256 |
| `exec` | destructive | pass | Run an arbitrary remote shell command |
| `rpc.list` | read | pass | List app_process RPC methods |
| `rpc.call` | write | pass | Call one app_process RPC method |
| `rpc.ping` | read | pass | Ping the app_process RPC agent |
| `rpc.bench` | read | pass | Compare one-shot and persistent RPC latency |
| `capabilities` | read | unknown | Return the machine-readable capability registry |
| `mcp` | read | unknown | Serve MCP over stdio (initialize, tools/list, tools/call) |

## Notes

- `pass` means the last probe succeeded for the tested device; `blocked` means the ROM or permission model refused it. Blocked capabilities are reported honestly and are not retried through hidden workarounds.
- `unknown` means the capability has not been probed on the current device.
- The registry also exposes backends, probe checks, and verification metadata in JSON. Use `adbagent capabilities --json --probe` to refresh the statuses.
- The tested Android 12 ROM blocks settings writes/deletes for uid 2000. Other ROMs may allow more or less; the registry is the reliable answer.
