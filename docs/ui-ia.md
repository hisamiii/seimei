# v1.0 UI Information Architecture and M3E Contract

This reference is the cross-client contract for the v1.0 shell, navigation rail, sheets, segmented lists, and wire fields. It applies to Web, Android Phone, iOS 26, and GPUI Desktop so every client renders the same hierarchy from the same API data.

## Shell and navigation

The shell has one top bar and one navigation rail. Chat uses a single header with no secondary tab strip; Trajectory, Tasks, Watches, Files, and Search are destinations, not chat tabs.

- **Expanded rail (1080px and wider on Web, ModalWideNavigationRail on Android, WideNavigationRail on desktop):** 280px wide on Web, icon plus label rows, Title Small section headers, and tonal count badges.
- **Collapsed rail (840px to 1079px on Web):** 80px centered icons, no labels, same order and badges.
- **Modal rail (below 840px on Web, ModalDrawerSheet on Android):** the same destination order in a modal sheet with a scrim.
- **Primary destinations:** Main Chat, Projects (Subthreads), Agents, Tasks, Trajectory, Search, Usage, Settings.
- **Secondary rail sections:** Projects and Agents are Title Small collapsible headers with an action that opens the full page. Their top rows stay compact; Watches, Files, and Trajectory are single compact rows with optional count badges, never expanded cron lists.
- **Single-header Chat:** one 64dp top bar with title, connection status, voice action when enabled, and New project. The log begins below the bar; the composer is anchored at the bottom.
- **Sheets:** every secondary view uses SeimeiSheet: drag handle, optional hero header, scroll body, and sticky footer. Action pairs use a 2dp gap, 16dp outer corners, and 4dp inner corners. Desktop sheets center in the content pane to the right of the rail. Web dialogs keep a focus trap and restore focus on close.

## Grouped Agents

Agents is an exception-first supervisory view. It has three views, static health strips, nested leads, inline peek, and a multi-select floating toolbar.

- **View switcher:** a 40dp M3E connected button group with Project, Swarm, and Status. Project is the default. The active view persists per client.
- **Sort order:** rank 0 is asks or blocked (state asking or a pending card or question), oldest unanswered ask first. Rank 1 is failed, newest first. Rank 2 is running, newest first. Rank 3 is idle, rank 4 is done. Groups sort by their highest exception rank, then General last, then newest activity.
- **Group headers:** collapsible Title Small headers. Groups with an ask or failed row auto-expand; nominal groups start collapsed and remember explicit toggles.
- **0fps health strips:** each group shows non-zero count pills (1 ask, 2 run, 1 ok) and a 4dp static proportional bar using the warning, error, primary, outline, and ok tokens. Widths update only on count changes, with no idle animation.
- **Lead to Children:** a worker with role lead or with children (parent_id matching the lead id) renders a Lead pill and indents direct children under a 2dp rail. Deeper descendants roll into the lead row as direct children so the tree stays at one sub-level.
- **Inline Peek:** each row has a Peek action that expands a tonal panel inside the row with state, latest line, summary, tool, folder, stale time, and inline Stop, Quiet, Retry, and Open actions. Opening an agent stays in Agents until the row is activated.
- **Row actions:** failed workers expose Retry inline. Active rows expose Stop in Peek. Workers expose Quiet or Wake.
- **Multi-select toolbar:** a row or group selection opens an M3E HorizontalFloatingToolbar above the bottom inset. It contains Quiet to toggle selected workers, Peek all to expand every selected row, and a split Stop action with Stop idle and a menu for Stop all N and Open lead. A clear button ends selection.
- **Segmented rows:** rows use 16dp outer corners, 4dp inner corners, 2dp gaps, and a 16dp pressed and selected morph. Selected rows use a tonal container highlight.

## Harness Picker

The Harness Picker reads harnesses.items and capabilities from /api/hello and /api/history. It never displays the internal transport protocol or an acp: prefix.

- **Selector:** with three or fewer harnesses, use a connected button group. With four or more, use horizontally scrollable cards with a 28dp monogram badge, the human label, and a default model subtitle. The selected card uses primaryContainer and a 24dp pill radius.
- **Inline cascade:** selecting a harness shows Model chips when models is non-empty, an Effort connected group when efforts is non-empty, and an Account dropdown when capabilities.account is true. Account options come from GET /api/harnesses/{id}/accounts and start with Auto (best quota).
- **Surfaces:** the same picker and cascade appear in Summon or ShikigamiSheet, in ServerConfigSheet and the Web Server config sheet, and in Usage. Server config renders dispatcher model and effort from the cascade, shows each [agents.<name>] entry as a card with label, model, effort, account helper, and a collapsible Transport fold holding protocol, command, and args. Usage uses the same cards and cascade for its harness selector.
- **Spawn payload:** spawn requests send the clean harness id plus selected model, effort, and account when the harness supports accounts.

## Wire contract summary

Clients consume the v1.0 endpoints documented in [v1-contract.md](v1-contract.md). The fields this IA relies on are:

- GET /api/hello, GET /api/history, and GET /api/state return harnesses with items[], list{}, default, and thread. Each item carries id, label, models, default_model, efforts, default_effort, and capabilities (effort, steer, compact, usage, account, resume).
- GET /api/harnesses/{id}/accounts returns {accounts: [{id, label}]} for harnesses with an account helper.
- Worker rows carry state, card, summary, question, doing, cwd, quiet, role, parent_id, thread_id, project, workspace_id, workspace_name, cohort, and harness.
- Spawn endpoints accept harness, model, effort, account, parent_id, thread_id, project, and role.
- Agent actions use POST /api/workers/{id}/stop, POST /api/sessions/{pid}/stop, POST /api/workers/{id}/tune with quiet, model, effort, or mode, and POST /api/workers/{id}/send for retry.
- Phone push registration uses POST /api/devices/push with apns plus sandbox, clear, up, ws, or token, and POST /api/devices/push/test for delivery checks.

## M3E visual invariants

All clients keep the same token roles and invariants, while Android and Web keep the existing curated themes (Catppuccin Mocha and Latte plus the other shipped presets). Do not replace the curated themes with a Monet overhaul.

- **Token roles:** surface, surfaceContainerLowest through surfaceContainerHighest, primary, primaryContainer, secondaryContainer, tertiaryContainer, error, errorContainer, warn, ok, outline, and outlineVariant map to existing theme tokens.
- **Segmented lists:** 16px or 16dp outer corners, 4px or 4dp inner corners, 2px or 2dp gaps. Hover morphs to 12px or 12dp; press and selection morph to 16px or 16dp. No 1px borders or outlines.
- **Motion:** spring morphs settle to 0fps. No infinite spinner, rotation, or pulse in a settled state. Reduced motion snaps states without transitions.
- **Copy:** no middot chains, no AI sparkle glyphs, no raw markdown in previews, no redundant action labels, and no internal transport names in user-facing strings.
- **Haptics (Android):** approvals use CONFIRM or REJECT. Segmented switches and harness picks use SEGMENT_TICK with CLOCK_TICK fallback. Toggles use TOGGLE_ON or TOGGLE_OFF. Send and copy actions use CLOCK_TICK. Every constant is guarded by API level.
- **0fps idle:** Web, Android, iOS, and GPUI draw no frames while counts and state are unchanged. GPUI redraws only on SSE Entity notifications; iOS uses one-shot symbol effects and drops to ProMotion idle cadence.

## Platform mappings

The target clients map the same primitives to their native navigation and panels.

### iOS 26 Liquid Glass

iOS 26 uses Liquid Glass only in navigation and sheet chrome.

- **Functional layer:** floating tab pill, top navigation capsule, and sheet chrome may use Liquid Glass.
- **Content layer:** cards, lists, agents, and approval bodies stay opaque. Zero glass on content.
- **Grouped Agents:** InsetGrouped cards with a 4pt status capsule, same rank order, static health strip, inline Peek disclosure, and a bottom glass accessory toolbar for Quiet, Peek all, and Stop.
- **Harness Picker:** tinted horizontal capsules inside an opaque sheet with the same model, effort, and account cascade.
- **Idle:** one-shot symbolEffect(.bounce) only on completions; ProMotion drops to idle cadence.

### GPUI Desktop

GPUI Desktop uses a three-pane layout with keyboard-first triage.

- **Layout:** three-pane Taffy layout with an expanded entity-tree rail, center Chat or Lead stream, and right grouped inspector.
- **Grouped Agents:** retained Entity<AgentGroups> tree with j and k triage, Space inline peek, q quiet, s stop, r retry, and p peek all.
- **Harness Picker:** filterable fuzzy palette in the command palette plus an inline pill strip in summon sheets.
- **Idle:** natural 0fps; redraws only when an SSE event calls cx.notify().

## Responsive layout checks

Every client keeps the same destinations and actions at narrow widths.

- Web uses the 280px rail at 1080px and wider, the 80px rail from 840px to 1079px, and the modal drawer below 840px.
- The floating Agents toolbar offsets by the rail width on desktop so it stays centered in the content pane.
- Phone layouts keep 48dp touch targets and horizontal scrolling only inside card strips and chip rows.
- Empty states state the concrete next step: No agents or sessions yet with a spawn hint, No tasks on the board yet, No active agents.
