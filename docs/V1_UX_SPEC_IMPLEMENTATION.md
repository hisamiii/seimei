# V1 UX spec implementation

This page records the v1.0 UX and Material 3 Expressive implementation across the web, Android phone, and Wear OS 6 clients. It follows the December 29 specification, the five approved mockups, and the M3E token mirror.

## Design contract applied

The pass removes the double header and duplicate navigation on every client. It also standardizes sheets, lists, activity runs, markdown, wording, icons, and bounded motion.

- **Single-header chat:** Removed the web `Chat | Trajectory | Tasks` tab strip. Tasks and Trajectory are top-level destinations. The web log starts at the 64px app bar bottom.
- **Navigation rail:** The web rail is 280px expanded, 80px collapsed from 840px to 1079px, and modal below 840px. Android reorders its modal rail. Wear uses a compact four-item menu with no dead routes.
- **Rail grammar:** Destinations use icons and tonal counts. Colored bullet dots, middots, and sparkle glyphs are gone from all clients. Agents uses a Material Symbols groups icon across web, phone, and Wear.
- **Drawer sections:** Projects and Agents use Title Small section headers with a count action that opens the full page. Flat rail items follow with active pills, icons, badges, and times. The cramped indented child rows are gone.
- **M3E segmented lists:** Lists on Projects, Agents, Tasks, Watches, Search, Settings, and sheets use individual `surface-container` cards. Each card has 2px gaps, 16px outer corners, and 4px inner corners. Hover morphs corners to 12px, while press or selection morphs them to 16px. No hairlines or 1px borders remain inside segmented lists.
- **Collapsible projects:** Projects groups such as Active, Idle, and Archived have Title Small headers, trailing chevrons, persisted collapsed state, and smooth height and opacity toggles. Archived rows load on first expand.
- **Compact filters:** Tasks uses a 40dp `Now | All | Watches` group on web and Android. Search uses a 40dp `Messages | Files` group. The QA fixture uses `thermal-plot.png` and `apu-repaste.jpg`. Empty Tasks All shows `No tasks on the board yet.` on both clients, distinct from the Now empty subtitle.
- **Image route:** Stored images accept safe lowercase hex or plain names with image extensions. `thermal-plot.png` and `apu-repaste.jpg` return HTTP 200 and render loaded thumbnails in Search Files.
- **Activity runs and ask cards:** Web Chat collapses contiguous tool, thought, worker, and hop events into one compact pill with plain commas. Pending ask cards show one Answer action with no stray settle checkmark. Ask and approval cards use tonal surfaces with no outline rings. Ask-on-the-side folds are compact pills, and the scroll-to-bottom chevron sits above the composer without covering cards. Connected action pairs in card feet and sheet footers use a 2px gap with 16px outer and 4px inner corners, matching Android `PressButtonGroup`. The stat trio keeps an 8px gap because its cards are independent readouts, not a connected action group.
- **Worker wording:** Android and Wear keep the shared compact reducer. It reports agents as finished, failed, or started instead of generic updates.
- **Agent and project sheets:** Web sheets use a hero header, real metric trio only when data exists, rendered task title and prompt, and controls. One primary action joins sticky worker actions. Desktop sheets center in the content pane right of the rail. The config subtitle masks temporary paths to `~/.config/seimei/config.toml`, and `Add passkey` has a trailing chevron. Android and Wear share sheet list primitives and 16dp/4dp/2dp segment shapes.
- **Markdown and copy:** Inline Markdown renders in bubbles, task titles, agent lines, approval details, search snippets, and task cards. Banned wording patterns and temporary path leaks are removed.
- **Bounded motion:** Web loaders run one finite cycle of about 2.4s. Working tiles are static, task bars are determinate, and stop pulse is finite. Android loaders settle instead of freezing mid-morph, empty task bars show no fake progress, and deny and allow pairs use a 2dp gap. Dictation waiting dots are static instead of an infinite pulse.
- **Sheet accessibility:** Web dialogs expose `aria-labelledby` or a label, keep the focus trap, and restore focus after close.

## Verification

All automated checks ran after the final edit. Browser runs used isolated temp configs, data, profiles, and ephemeral ports.

| Check | Result |
| --- | --- |
| `cargo test --workspace` | 69 passed, 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `node --check web/*.js` | all scripts pass |
| Gradle shared, app, and Wear tests | BUILD SUCCESSFUL; 10 + 97 + 5 passed |
| Headless Firefox seeded audit | 94 states; 0 flags; MD5-unique task views |
| Headless Firefox empty audit | 40 states; 0 flags; every empty state asserted visible |
| Isolated QA runs | ephemeral ports; no QA processes left; live server untouched |

Mocha captures assert `rgb(30, 30, 46)` background and Latte captures assert `rgb(239, 241, 245)`. Every `<img>` tag asserts `complete` and `naturalWidth > 0`.

Screenshots live in the session scratch directory `m3e-v1-ux-spec-shots/` with 134 rendered states. The audit asserts no temporary path leaks, outline rings, settle icons, rail overflow, or sheet overlap with the rail. It also asserts distinct Now, All, and Watches states for desktop and phone.

## Material API note

The resolved `compose-bom:2026.09.00` material3 artifact is 1.4.0. It provides `SegmentedButton` and expressive token classes, but lacks `SegmentedListItem`, `ButtonGroup`, `SplitButtonLayout`, and `HorizontalFloatingToolbar`.

Android app `SeimeiTheme` now calls `MaterialExpressiveTheme` directly for app theming. Kotlin metadata marks the declaration in 1.4.0 internal, so `AppUi.kt` uses an `INVISIBLE_REFERENCE` and `INVISIBLE_MEMBER` suppress at that call.

`MotionScheme.expressive()` is name-mangled and internal in 1.4.0, so `ExpressiveMotion` keeps the matching spring specs. Shared `segment()` and `grouped()` primitives keep 16dp outer, 4dp inner, and 2dp gaps. Wear material3 1.7.1 already uses `MotionScheme.expressive()` and pure black backgrounds.

## Not exercised

The following paths were checked by code review or compile only, not live runtime interaction.

- Device or emulator rendering, TalkBack, haptics, and Wear hardware interaction.
- Live microphone, dictation, WebSocket voice audio, push delivery, passkeys, and APK downloads.
- Wear curved rim typography still uses the canvas text path. Wear Home keeps its docked composer instead of an `EdgeButton` Talk action.
- Human pixel review of every PNG. Key final shots were inspected visually, while the full suite was checked by rendered DOM, styles, geometry, and PNG dimensions.
