# v1.0 Core Contract

This reference specifies the v1.0 wire and config contract for `HarnessRegistry`, `/api/panels`, `[workers].permissions`, and declarative provider hooks. All clients consume these endpoints without hardcoding provider names or `acp:` prefixes.

## HarnessRegistry

Every configured harness is exposed under its canonical `id` with zero `acp:` prefix leaks. Transport protocol (`acp`, `codex`, or built-in) is internal-only and never appears in user-facing ids or pickers.

Legacy `acp:<name>` strings in existing `config.toml`, persisted state files, or older client requests are silently normalized to `<name>` on read.

### Endpoints

Four HTTP routes expose the structured harness registry and account cascade to clients.

- `GET /api/hello`: returns `{"seimei": 1, "name": "...", "harnesses": <Harnesses>, "theme"?: ...}`.
- `GET /api/history`: includes `"harnesses": <Harnesses>` alongside `"state"`, `"workers"`, and `"threads"`.
- `GET /api/state`: returns `{"state": <State>, "harnesses": <Harnesses>, "panels": [<Panel>, ...], "workers": [...], "threads": {...}}`.
- `GET /api/harnesses/{id}/accounts`: runs `account_command list --json` for a harness with `capabilities.account` and returns `{"accounts": [{"id": "...", "label": "..."}]}`. An empty list is returned when the harness has no helper or the helper fails.

### `Harnesses` JSON shape

Clients should prefer `harnesses.items` for ordered pickers and fall back to `harnesses.list` for older servers.

```json
{
  "default": "claude",
  "thread": "claude",
  "items": [
    {
      "id": "claude",
      "label": "Claude",
      "models": ["opus", "sonnet", "haiku", "fable"],
      "default_model": "sonnet",
      "effort": true,
      "efforts": ["low", "medium", "high", "xhigh", "max"],
      "default_effort": "",
      "capabilities": {
        "effort": true,
        "steer": true,
        "compact": true,
        "usage": true,
        "account": false,
        "resume": true
      }
    }
  ],
  "list": {
    "claude": { "...": "same object keyed by canonical id" }
  }
}
```

### Agent config (`[agents.<name>]`)

Each `[agents.<name>]` table registers one external harness in `HarnessRegistry`.

- `label`: human-facing picker and Usage tab label.
- `command`, `args`, `env`: launch command and environment.
- `protocol`: internal transport (`"acp"` or `"codex"`).
- `model`, `models`: default and selectable model ids.
- `efforts`, `default_effort`: optional selectable and default reasoning efforts.
- `usage`, `usage_command`, `usage_timeout_secs`, `usage_ttl_secs`: declarative quota polling.
- `account_command`: optional account pool helper.

Harness pickers address entries by bare `<name>` and normalize legacy `acp:<name>` silently. Transport `protocol` is hidden from pickers and shown only inside a collapsible Transport fold in server configuration.

## Declarative Plugin UI Panels (`/api/panels`)

Plugins and core subsystems publish structured UI panels over HTTP and SSE so clients render new views without per-plugin hardcoding.

### Endpoints and SSE

Panels are fetched over HTTP, updated live on SSE, and controlled through one generic action route.

- `GET /api/panels`: returns `{"panels": [<Panel>, ...]}`.
- `POST /api/panels/{panel}/{action}`: invokes a panel action with JSON body `{"id": "<item-id>", ...}`.
- SSE `/api/stream`: emits `{"type": "panels", "panels": [<Panel>, ...]}` on connect and whenever panel state mutates.
- Legacy `GET /api/watches` and `POST /api/watches/{id}/remove` remain available as compatibility aliases.

### `Panel` JSON shape

Empty `sections`, `items`, and `actions` arrays are omitted from serialized JSON.

```json
{
  "id": "watches",
  "title": "Watches",
  "icon": "watch",
  "badge": "2",
  "empty": "Timers and active triggers appear here.",
  "sections": [
    {
      "id": "time",
      "title": "Timers",
      "items": [
        {
          "id": "w1a2b",
          "title": "Check deploy",
          "subtitle": "seimei",
          "badge": "Every 1d",
          "active": false,
          "meta": { "group": "time", "at": 1700000000, "every": "1d", "running": false },
          "actions": [
            { "id": "remove", "label": "Remove", "confirm": "seimei will be notified.", "style": "danger" }
          ]
        }
      ]
    }
  ],
  "items": [],
  "actions": []
}
```

## Worker Permissions (`[workers].permissions`)

`[workers] permissions` configures the default permission posture for summoned workers with one setting.

| Value | Runtime mode | Behavior |
| --- | --- | --- |
| `"auto"` (default) | `auto` | Working directory autonomy; prompts on external or destructive actions. |
| `"bypass"` | `bypassPermissions` | Hands-off orchestration; recommended during `seimei init`. |
| `"ask"` | `default` | Prompts on worker edits and shell commands. |

`[approvals] deny_paths` and seimei's built-in secret path rules are always enforced in every mode, including `"auto"` and `"bypass"`. Legacy `[approvals] shikigami` remains supported when `[workers] permissions` is unset.

## Grouped Agents and Spawn Fields

Agent rows and spawn requests carry optional hierarchy and view fields without breaking older clients.

- Worker records expose `role`, `parent_id`, `thread_id`, `project`, `account`, `quiet`, `card`, `doing`, `summary`, `question`, and `workspace_name` alongside the existing state fields.
- `POST /api/threads/{id}/shikigami` and the summon tools accept optional `account`, `parent_id`, `thread_id`, `project`, and `role` (`build`, `gate`, or `lead`).
- The `Lead -> Children` model stays at one sub-level: rows with `parent_id` nest under their lead; deeper descendants roll into the lead row.
- Group headers derive static counts from `state`, `card`, and failed flags: ask or blocked first, failed second, running third, idle fourth, done last.
- Multi-select actions reuse existing endpoints: `POST /api/workers/{id}/stop`, `POST /api/sessions/{pid}/stop`, `POST /api/workers/{id}/tune` with `{"quiet": true|false}` (and `model`, `effort`, `mode`), and `POST /api/workers/{id}/send` with retry text.

## APNs Push Registration

Phone push supports Web Push, FCM, WebSocket relay, and APNs delivery through the same device endpoint.

- `POST /api/devices/push` with `{"apns": "<hex token>", "sandbox": true|false}` stores a lowercase APNs token record. Tokens must be 32 to 512 even-length hex characters.
- `{"clear": true}` or `{"off": true}` removes the push record. Unknown or empty payloads return `400` and never clear an existing record.
- `GET /api/devices/push` reports `way` (`apns`, `up`, `fcm`, or `ws`) and `sending`.
- `POST /api/devices/push/test` returns `409` until the device registers a push record.
- Server APNs config lives next to the FCM key (`apns/config.json` under the same state root, or `apns.json`) with `key_id`, `team_id`, `bundle_id`, and `private_key` or `key_path`. Delivery uses HTTP/2 with an ES256 provider JWT.

## Declarative Voice, Notification Sinks, and Event Hooks

Voice providers, outbound notification sinks, and event hooks are declared as TOML tables.

- `[voice.tts]` and `[voice.asr]`: nested provider tables accepted alongside flat legacy `[voice]` and `[asr]` keys.
- `[notify.<name>]`: outbound notification sinks using `webhook` or `command` with bounded timeout (`timeout_secs` 1..60, default 5).
- `[hooks.<name>]`: lifecycle event hooks receiving event JSON on stdin or POST body with `SEIMEI_EVENT` set.
