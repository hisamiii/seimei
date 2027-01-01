# V1 M3E full audit

This document records the Material 3 Expressive, wording, contrast, and accessibility pass across the web, Android phone, and Android Wear OS 6 clients.

## Primary sources

The audit used the offline Material 3, M3E, Compose, and Wear OS 6 mirror in `~/.local/share/seimei/docs/m3e-bible/` plus these exact tokens.

- Title Small: size 14pt, line-height 20pt, weight 500; emphasized weight 600. Source: `m3/styles/system-tokens-typography.md` lines 60, 90, 105, 290.
- List gap: `md.comp.list.segmented.gap` equals `space25` 2dp. Source: `m3/components/lists.md` line 228.
- List corners: expressive 4dp inner, 16dp outer; hovered 12dp; pressed, focused, and selected 16dp. Source: `m3/components/lists.md` lines 148, 179, 189, 202, 219.
- List heights: one-line 56dp, two-line 72dp, three-line 88dp. Leading space 16dp. Source: `m3/components/lists.md` lines 260-266, 304.
- Connected button groups: sizes 32, 40, 56, 96, and 136dp; 2dp gap; full outer shape; 8dp inner corner; 4dp pressed inner corner; 50% selected inner corner. Source: `m3/components/button-groups.md` lines 131-180.
- Navigation rail: expanded width 220-360dp; item height 64dp or short 56dp; horizontal indicator height 56dp; secondary-container indicator; 24dp icon; 16dp badge with 8dp shape. Source: `m3/components/navigation-rail.md`.
- Badges: large badge 16dp, error and on-error colors, full shape. Source: `m3/components/badges.md` lines 61-67.
- Wear OS 6: pure black background, 48dp targets, 225dp breakpoint, dynamic color, `TransformingLazyColumn`, `EdgeButton`, and `MotionScheme.expressive()`.

## Changes

Headers, lists, controls, copy, contrast, and accessibility were normalized across all client surfaces.

- Replaced mixed-color section headers and floating pills with one Title Small 14/20 weight 600 component in the single `on-surface-variant` role. Quiet trailing metadata is Label Medium 12/16 weight 500 in `text-3`.
- Removed redundant project, workspace, cohort, quiet, and count pills from agent title lines. Names now get full row width, with two-line wrap where supported.
- Unified section headers across tasks, watches, search, usage, settings, files, projects, archives, drawer, and sheets.
- Applied segmented list geometry: 16dp outer corners, 4dp inner corners, 2dp gaps, 12dp hover, 16dp pressed or selected, and 56/72/88dp heights.
- Applied connected button geometry: 56dp medium and 40dp small heights, 2dp gaps, 8dp inner corners, 4dp pressed corners, and full selected shape. Small controls keep 48dp hit areas.
- Removed computed `1px` borders and outlines. Existing 2px or larger rings remain. Invisible drawer `hr` spacers became `.dsep` spacing.
- Fixed login `.sr` visibility and `.or` divider styling. Added switch focus rings, 48dp hit areas, call labels, live regions, tab controls, and dynamic subpage labels.
- Fixed contrast in `tag.bad`, tinted warning and error rows, user timestamps, Rose Pine Dawn primary, and Catppuccin Latte primary. `chip.err` now uses the on-error-container role.
- Swept user-facing `workspace` copy to `Project` while keeping wire and state keys unchanged. Four server UI strings were fixed. Copy, contractions, empty states, and errors were normalized.
- Fixed web Usage spend split to use server split values instead of a hard-coded zero. Archive views now separate loading, error, and empty states.
- Fixed Wear shared mobile theming, dynamic color, question option corners, loading states, ambient text, and Caffeine tile scaling.

## Metrics

The table compares the audit findings before and after the fix pass.

| Metric | Baseline | After |
| --- | --- | --- |
| Non-compliant header or pill patterns | 4 patterns | 0 |
| Redundant grouped-row pills | web 2, Android 4, Wear 2 | 0 |
| Computed 1px borders across 88 states | 0 web | 0 |
| Console or page errors across 88 states | not measured | 0 |
| WCAG contrast flags across 88 states | 5 known failures | 0 |
| `cargo test --workspace` | - | 68 passed |
| Android unit tests | - | 112 passed |
| `cargo clippy --workspace --all-targets` | - | 0 warnings |

## Screen audit

Every screen below was reviewed for M3E compliance, wording, and UI quality.

### Web

The web client was audited at 390x844 and 1280x900 in Mocha and Latte, including seeded, empty, and login states.

| Screen | Result |
| --- | --- |
| Chat | Approval, worker, file, and offline cards reviewed. Copy and live regions fixed. |
| Trajectory | Empty copy is No activity yet. Event labels map to state labels. |
| Projects and archives | Headers unified. Counts moved to quiet sublines. Archived rows hide active state. |
| Project detail | Agent chips, sheets, error state, and copy updated. |
| Agents | Title Small header and quiet metadata. No title-row pills. Two-line names. |
| Agent detail and peek | Info sheet, metrics, actions, and error state reviewed. |
| Tasks | Neutral headers, per-project groups, 72dp rows, and empty copy fixed. |
| Watches | On exit header, formatted durations, 72dp rows, and empty copy fixed. |
| Usage | Quiet count, fixed spend split, and empty subtitle added. |
| Settings and sheets | Headers unified. Config labels humanized. Sheet empty copy added. |
| Search | Empty copy fixed. Day headers use Title Small with hit counts. |
| Files | Loading and error states split. Day headers and alt fallback fixed. |
| Login and auth | Hidden label fixed. Brand mark, divider, and error copy updated. |
| Call UI | Static call bar checked in both themes. Copy made consistent. |
| Empty and error states | Shared 56dp icon container and helpful subtitles applied. |

### Android phone

The phone app and shared Compose UI were audited across every screen and sheet.

| Screen | Result |
| --- | --- |
| Chat and trajectory | Tokens, touch targets, empty copy, and status copy fixed. |
| Projects and archives | Headers unified. Segmented gaps set to 2dp. Archive context kept. |
| Project detail | Facts, child rows, worker chips, sheets, and errors reviewed. |
| Agents | Header rewritten to Title Small. Title-row pills removed. Rows are 72dp or 88dp. |
| Agent detail and peek | Header, ring, and chips are 48dp. Facts use token roles. |
| Tasks | Counts moved to trailing metadata. Rows use 56, 72, and 88dp heights. |
| Watches and files | Grouped rows, quiet counts, 72dp rows, and empty copy fixed. |
| Usage | Headers unified. Rows use 72dp and 56dp. Loading and error states reviewed. |
| Settings and sheets | Headers unified. Config sections, validation, and empty copy fixed. |
| Pairing and auth | FOSS and FCM sources audited. Guidance copy made plain. |
| Call UI | Call bar split into status and control rows. Controls are 52dp. |
| Prompt cards | Container roles, grouped options, and 48dp buttons verified. |
| Dialogs and toasts | Corners, titles, handles, token colors, and targets verified. |

### Android Wear OS 6

The Wear app was audited for OLED, round screen, and 225dp layout behavior.

| Screen | Result |
| --- | --- |
| Home and composer | Count pill removed. Composer keeps 48dp minimum height. |
| Drawer | Title Small headers, quiet metadata, and 2dp segmented rows. |
| Agents and agent page | Single header color, press morphs, two-line names, and loading state. |
| Threads, watches, files | Unified headers, 2dp lists, quiet counts, and adaptive images. |
| Usage | Loading state added. Labels wrap. Gauges adapt at 225dp. |
| Settings and pair | Segmented theme rows with selected morph and 48dp controls. |
| Call UI | Wider bar, 48dp hang-up, and two-line status text. |
| Ambient, notifications, tiles | Token-derived ambient text, plain retry copy, and black tile layout. |
| Shared theme | Mobile Material theme bridge uses dark tokens on pure black. |

### Cross-client copy

The copy sweep covered web, Android phone, Android Wear, and user-visible server strings.

- User-facing `workspace` copy is 0 in web and Android. Wire and state keys were not renamed.
- Server UI strings fixed: project actor label, project start error, project wake warning, and empty task error.
- Desktop plugin `workspace` terms refer to window-manager workspaces and were left unchanged.

## Verification

All checks below ran on the final tree with isolated state and ephemeral ports.

- `cargo test --workspace`: pass. 68 tests passed and 0 failed.
- `cargo clippy --workspace --all-targets`: pass. 0 warnings and 0 errors.
- `node --check web/*.js`: pass for all web scripts.
- Gradle command with `ANDROID_HOME=$HOME/Development/Android/Sdk`: `BUILD SUCCESSFUL`. Shared 10, app 97, and wear 5 tests passed.
- Headless Firefox audit: 88 screenshots and 88 screen states. 0 console or page errors. 0 computed 1px borders or outlines. 0 WCAG contrast flags. `stray_procs=0`.
- Screenshots are saved in `~/.gemini/antigravity-cli/brain/b4423b53-f1ee-4e80-8f19-8f898826125f/scratch/m3e-v1-audit-shots/`.
- Agents geometry at 390 and 1280 widths: header 14px/20px weight 600 in `text-2` with 16px leading inset.
- Metadata is 12px/16px weight 500 in `text-3`. Group gap is 2px with first radius 16/16/4/4 and last radius 4/4/16/16.
- Segment buttons are 56px. Small segment buttons are 40px with a 4px hit extension. Badge is 16px with 8px radius. Nav item is 56px with 28px radius.
- The live server on `127.0.0.1:8417` and `~/.local/share/seimei/` were not touched. All runs used isolated temp dirs and ephemeral ports.

## Not exercised

The following paths were checked by code review or compile only, not by live runtime interaction.

- Live microphone, dictation, and WebSocket voice-call audio.
- Android emulator or device rendering, TalkBack, and Wear hardware rendering.
- Real APK download, push delivery, and passkey WebAuthn prompts.
- Human pixel review of every screenshot. Automated DOM, geometry, contrast, and image checks ran instead.
