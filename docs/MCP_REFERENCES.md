# MCP integration references

Date: 2026-12-27. These notes record the public projects and protocol points
that informed adbagent's MCP layer. No code was copied from them.

## Projects reviewed

| Project | Scale | Useful ideas |
|---|---:|---|
| [mobile-next/mobile-mcp](https://github.com/mobile-next/mobile-mcp) | ~11.6k stars | accessibility-first element reading; screenshots as fallback; deterministic structured elements; device management tools |
| [callstack/agent-device](https://github.com/callstack/agent-device) | ~5.9k stars | refs scoped to the latest snapshot; UI settle; snapshot diffs; evidence screenshots; CLI and MCP share one execution path; doctor first |
| [minhalvp/android-mcp-server](https://github.com/minhalvp/android-mcp-server) (android-pilot) | ~830 stars | compact text snapshots with `e1/e2` refs; refs instead of coordinates; reject old refs after screen changes; server instructions describe the workflow |
| [droidrun/mobilerun](https://github.com/droidrun/mobilerun) | ~10.5k stars | on-device portal with readable labels; macro record/replay; agent skills; multi-device and credentials |
| [firerpa/lamda](https://github.com/firerpa/lamda) | ~8.9k stars | persistent on-device service, 160+ APIs, MCP/agent access, multi-device and virtual display |
| [appium/appium-mcp](https://github.com/appium/appium-mcp) | ~530 stars | restrained tool surface; session lifecycle |
| [FlashZ/adb-mcp](https://github.com/FlashZ/adb-mcp) | ~11 stars | cautionary example: too many thin adb tools dilute discoverability; registry groups help |

Protocol reference: [MCP Specification 2025-06-18 — Server / Tools](https://modelcontextprotocol.io/specification/2025-06-18/server/tools).
Tools can carry annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`,
`openWorldHint`) and return `structuredContent`; content can include image
types. The specification recommends keeping a human in the loop.

## What the v0.5 MCP layer borrowed

- **Element refs plus screen fingerprint** (android-pilot / agent-device):
  `adbagent snapshot` emits `eN@<fingerprint>`; `ui tap --ref` re-dumps the UI,
  compares the fingerprint, and returns `stale-ref` without tapping when it
  changed. A ref is a temporary handle for one snapshot, not a global ID.
- **Server instructions** (android-pilot / agent-device): `initialize` returns
  the fixed workflow (take a snapshot before acting, verify afterwards), rather
  than repeating the same text in every tool description.
- **Tool annotations** (MCP spec): derived from the registry `effect`
  (readOnlyHint / destructiveHint) so clients can prompt or gate a call.
- **`structuredContent`** (MCP spec): `tools/call` returns both the JSON text
  and structured content for clients that can consume either.
- **Resources and prompts** (MCP spec): capabilities, devices, and state are
  resources; common workflows are prompts.
- **Compact snapshot text** (android-pilot): one element per line for humans
  and agents; `--json` exposes the complete object.
- **One execution path** (agent-device): the CLI, MCP tools, and capability
  registry stay aligned; a new tool is added through the registry and an
  argument mapping.

## Deferred

- `then_snapshot` and UI settle/diff flows.
- Session-scoped ref caching across MCP calls.
- Returning screenshots as image content (size and base64 management).
- Progress/cancellation notifications.
- Macro/recipe recording, multi-device dashboards, and an on-device daemon.
