# V1 UX spec implementation

This page records the v1.0 UX and Material 3 Expressive implementation across the web, Android phone, and Wear OS 6 clients. It follows the December 29 specification, the five approved mockups, and the M3E token mirror.

## Design contract applied

The pass removes the double header and duplicate navigation on every client. It also standardizes sheets, lists, activity runs, markdown, wording, icons, and bounded motion.

- **Single-header chat:** Removed the web `Chat | Trajectory | Tasks` tab strip. Tasks and Trajectory are top-level destinations. The web log starts at the 64px app bar bottom.
- **Navigation rail:** The web rail is 280px expanded, 80px collapsed from 840px to 1079px, and modal below 840px. Android reorders its modal rail. Wear uses a compact four-item menu.
- **Rail grammar:** Destinations use icons and tonal counts. Colored bullet dots, middots, and sparkle glyphs are gone from all clients. Agents uses a Material Symbols groups icon across web, phone, and Wear.
- **Compact filters:** Tasks uses a 40dp `Now | All | Watches` group on web and Android. Search uses a 40dp `Messages | Files` group. The QA fixture uses `thermal-plot.png` and `apu-repaste.jpg`.
- **Image route:** Stored images accept safe lowercase hex or plain names with image extensions. `thermal-plot.png` and `apu-repaste.jpg` return HTTP 200 and render loaded thumbnails in Search Files.
- **Activity runs:** Web Chat collapses contiguous tool, thought, worker, and hop events into one compact pill with plain commas. The pill expands chronological detail and links to Trajectory.
- **Worker wording:** Android and Wear keep the shared compact reducer. It reports agents as finished, failed, or started instead of generic updates.
- **Agent and project sheets:** Web sheets use a hero header, metric trio, rendered task card, controls, collapsible details, and sticky Terminal and Stop actions. Android reuses the new header slot and shared sheet list primitives.
- **Markdown and copy:** Inline Markdown renders in bubbles, task titles, agent lines, approval details, search snippets, and task cards. Banned wording patterns are removed.
- **Bounded motion:** Web loaders run one finite cycle of about 2.4s. Working tiles are static, task bars are determinate, and stop pulse is finite. Android loaders, tiles, and task bars are bounded too.
- **Sheet accessibility:** Web dialogs expose `aria-labelledby` or a label, keep the focus trap, and restore focus after close.

## Verification

All automated checks ran after the final edit. Browser runs used isolated temp configs, data, profiles, and ephemeral ports.

| Check | Result |
| --- | --- |
| `cargo test --workspace` | 69 passed, 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `node --check web/*.js` | all scripts pass |
| Gradle shared, app, and Wear tests | BUILD SUCCESSFUL; 10 + 97 + 5 passed |
| Headless Firefox seeded audit | 90 states; 0 errors, borders, clipping, dots, or image failures |
| Headless Firefox empty audit | 36 states; 0 flags |
| Isolated QA runs | ephemeral ports; no QA processes left; live server untouched |

Mocha captures assert `rgb(30, 30, 46)` background and Latte captures assert `rgb(239, 241, 245)`. Every `<img>` tag asserts `complete` and `naturalWidth > 0`. Screenshots live in the session scratch directory `m3e-v1-ux-spec-shots/` with 126 rendered states.

## Material API note

The resolved `compose-bom:2026.09.00` material3 artifact is 1.4.0, where `MaterialExpressiveTheme` and `MotionScheme.expressive()` are internal Kotlin symbols. Android keeps `MaterialTheme` with the exact expressive springs in `ExpressiveMotion`, while Wear material3 1.7.1 already uses `MotionScheme.expressive()` and pure black backgrounds.

## Not exercised

The following paths were checked by code review or compile only, not live runtime interaction.

- Device or emulator rendering, TalkBack, haptics, and Wear hardware interaction.
- Live microphone, dictation, WebSocket voice audio, push delivery, passkeys, and APK downloads.
- Wear curved rim typography still uses the canvas text path. Wear Home keeps its docked composer instead of an `EdgeButton` Talk action.
- Human pixel review of every PNG. Key final shots were inspected visually, while the full suite was checked by rendered DOM, styles, geometry, and PNG dimensions.
