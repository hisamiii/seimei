# v1.0 visual audit

This page records the pixel-by-pixel visual audit and fixes across web, Android phone, and Wear OS 6.

## Defects caught and fixed

Nine visual and layout defects were found by inspecting every rendered screenshot and fixed across web and Android.

| Screen | Before (`3bf1631d`) | After |
| --- | --- | --- |
| Desktop rail and drawer | Inline lists overloaded rail and clipped Watches. | 4-item M3E rail with compact non-collapsible sub-items. |
| Android and Wear drawers | Inline lists crowded mobile drawers. | 4-item drawer with compact project and active agent sub-items. |
| Tasks and Watches | Watches lived as a separate top-level nav destination. | Folded Watches into Tasks 3-way `Now \| All \| Watches` switcher. |
| Search and Files | Files lived as a separate top-level nav destination. | Folded Files into Search `Messages \| Files` with live filtering. |
| Ask cards | `Skip` appeared in both option list and footer button. | Filtered `deny` options out of list; single `Skip` button remains. |
| Files media grid | Thumbnails left trailing gap with no labels. | Full-width auto-fit media cards with clean filename/caption footer. |
| Empty states | Empty cards sat near top with dead space below. | Vertically centered empty cards across full-height pages. |
| Mocha `Needs you` cards | Muted brown-on-brown subtitle contrast. | Brightened `--on-warn-container` to `#ffebd9` and boosted subtitle mix. |
| Secrets sheet | Empty state felt like a dead end. | Added helper explaining agent secret cards save keys here. |
| Theme and Usage polish | `Custom seed` label and raw `71h` countdown. | Renamed to `Custom color` and formatted durations as `2d 23h`. |
| Desktop list headers | `.pgh` and `.ws-bar` shifted 80px left of cards. | `margin-block` aligns headers and buttons to 720px column. |
| Agent and project detail | User bubbles stretched full width or centered. | Subpage timeline wraps messages in `.thread` for right alignment. |
| Login screen | Emblem left-aligned and form pinned to top. | Centered emblem and vertically centered card on `1fr` grid. |
| Server config sheet | Inputs invisible on `.box`; rows peeked under footer. | Inputs use `--surface-low`; sticky footer flush with zero bleed. |
| Modal sheets | No visible close button on sheets. | Top-right `#sheet-close` icon button on every sheet. |
| Phone slash menu | Commands wrapped mid-word and clipped vertically. | Single-line rows with nowrap commands and ellipsis text. |
| QA seed fixture | Placeholder text leaked on `runner` row. | Replaced with realistic unit test summary. |

## Verification gates

All automated build, lint, unit test, and headless browser checks passed after the final polish edit.

- Headless Firefox v2: 95 screens captured in `m3e-v1-visual-audit-v2/` (0 errors, 0 computed 1px borders, `stray_procs=0`).
- Rust workspace: `cargo test --workspace` passed (68 passed, 0 failed) and `cargo clippy --workspace --all-targets -- -D warnings` clean.
- Web JavaScript: `node --check web/*.js` clean.
- Android Gradle: `:shared:testDebugUnitTest`, `:app:testFossDebugUnitTest`, and `:wear:testDebugUnitTest` passed.

## Inspected screenshot ledger

Every screenshot listed below was opened and visually inspected directly as a rendered PNG.

### Before (90 PNGs from `3bf1631d`)

The baseline audit inspected 37 desktop PNGs and 53 phone PNGs across Catppuccin Mocha and Latte.

```text
desktop-agent-detail-latte.png, desktop-agent-detail-mocha.png, desktop-agents-latte.png,
desktop-agents-mocha.png, desktop-agents.png, desktop-chat-latte.png, desktop-chat-mocha.png,
desktop-files-latte.png, desktop-files-mocha.png, desktop-project-detail-latte.png,
desktop-project-detail-mocha.png, desktop-projects-latte.png, desktop-projects-mocha.png,
desktop-search-latte.png, desktop-search-mocha.png, desktop-settings-latte.png,
desktop-settings-mocha.png, desktop-sheet-audit-latte.png, desktop-sheet-audit-mocha.png,
desktop-sheet-config-latte.png, desktop-sheet-config-mocha.png, desktop-sheet-notify-latte.png,
desktop-sheet-notify-mocha.png, desktop-sheet-phone-latte.png, desktop-sheet-phone-mocha.png,
desktop-sheet-secrets-latte.png, desktop-sheet-secrets-mocha.png, desktop-sheet-theme-latte.png,
desktop-sheet-theme-mocha.png, desktop-tasks-latte.png, desktop-tasks-mocha.png,
desktop-trajectory-latte.png, desktop-trajectory-mocha.png, desktop-usage-latte.png,
desktop-usage-mocha.png, desktop-watches-latte.png, desktop-watches-mocha.png

phone-agent-detail-latte.png, phone-agent-detail-mocha.png, phone-agents-archive-mocha.png,
phone-agents-latte.png, phone-agents-mocha.png, phone-agents.png, phone-callbar-latte.png,
phone-callbar-mocha.png, phone-chat-latte.png, phone-chat-mocha.png,
phone-empty-agents-latte.png, phone-empty-agents-mocha.png, phone-empty-chat-latte.png,
phone-empty-chat-mocha.png, phone-empty-files-latte.png, phone-empty-files-mocha.png,
phone-empty-projects-latte.png, phone-empty-projects-mocha.png, phone-empty-search-latte.png,
phone-empty-search-mocha.png, phone-empty-tasks-latte.png, phone-empty-tasks-mocha.png,
phone-empty-usage-latte.png, phone-empty-usage-mocha.png, phone-empty-watches-latte.png,
phone-empty-watches-mocha.png, phone-files-latte.png, phone-files-mocha.png,
phone-login-error-mocha.png, phone-login-latte.png, phone-login-mocha.png,
phone-project-detail-latte.png, phone-project-detail-mocha.png, phone-projects-latte.png,
phone-projects-mocha.png, phone-search-latte.png, phone-search-mocha.png,
phone-settings-latte.png, phone-settings-mocha.png, phone-sheet-audit-mocha.png,
phone-sheet-config-mocha.png, phone-sheet-notify-mocha.png, phone-sheet-phone-mocha.png,
phone-sheet-secrets-mocha.png, phone-sheet-theme-mocha.png, phone-tasks-latte.png,
phone-tasks-mocha.png, phone-trajectory-latte.png, phone-trajectory-mocha.png,
phone-usage-latte.png, phone-usage-mocha.png, phone-watches-latte.png, phone-watches-mocha.png
```

### After (95 PNGs and 3 contact sheets)

The after-fix pass inspected 40 desktop PNGs, 55 phone PNGs, and 3 stitched contact sheets, including 1280x720 desktop, open phone drawer, and slash menu states.

```text
desktop-720p-agents-mocha.png, desktop-720p-chat-latte.png, desktop-agent-detail-latte.png,
desktop-agent-detail-mocha.png, desktop-agents-latte.png, desktop-agents-mocha.png,
desktop-chat-latte.png, desktop-chat-mocha.png, desktop-files-latte.png, desktop-files-mocha.png,
desktop-login-latte.png, desktop-login-mocha.png, desktop-project-detail-latte.png,
desktop-project-detail-mocha.png, desktop-projects-latte.png, desktop-projects-mocha.png,
desktop-search-latte.png, desktop-search-mocha.png, desktop-settings-latte.png,
desktop-settings-mocha.png, desktop-sheet-audit-latte.png, desktop-sheet-audit-mocha.png,
desktop-sheet-config-latte.png, desktop-sheet-config-mocha.png, desktop-sheet-notify-latte.png,
desktop-sheet-notify-mocha.png, desktop-sheet-phone-latte.png, desktop-sheet-phone-mocha.png,
desktop-sheet-secrets-latte.png, desktop-sheet-secrets-mocha.png, desktop-sheet-theme-latte.png,
desktop-sheet-theme-mocha.png, desktop-tasks-latte.png, desktop-tasks-mocha.png,
desktop-trajectory-latte.png, desktop-trajectory-mocha.png, desktop-usage-latte.png,
desktop-usage-mocha.png, desktop-watches-latte.png, desktop-watches-mocha.png

phone-agent-detail-latte.png, phone-agent-detail-mocha.png, phone-agents-archive-mocha.png,
phone-agents-latte.png, phone-agents-mocha.png, phone-callbar-latte.png, phone-callbar-mocha.png,
phone-chat-latte.png, phone-chat-mocha.png, phone-drawer-latte.png, phone-drawer-mocha.png,
phone-empty-agents-latte.png, phone-empty-agents-mocha.png, phone-empty-chat-latte.png,
phone-empty-chat-mocha.png, phone-empty-files-latte.png, phone-empty-files-mocha.png,
phone-empty-projects-latte.png, phone-empty-projects-mocha.png, phone-empty-search-latte.png,
phone-empty-search-mocha.png, phone-empty-tasks-latte.png, phone-empty-tasks-mocha.png,
phone-empty-usage-latte.png, phone-empty-usage-mocha.png, phone-empty-watches-latte.png,
phone-empty-watches-mocha.png, phone-files-latte.png, phone-files-mocha.png,
phone-login-error-mocha.png, phone-login-latte.png, phone-login-mocha.png,
phone-project-detail-latte.png, phone-project-detail-mocha.png, phone-projects-latte.png,
phone-projects-mocha.png, phone-search-latte.png, phone-search-mocha.png,
phone-settings-latte.png, phone-settings-mocha.png, phone-sheet-audit-mocha.png,
phone-sheet-config-mocha.png, phone-sheet-notify-mocha.png, phone-sheet-phone-mocha.png,
phone-sheet-secrets-mocha.png, phone-sheet-theme-mocha.png, phone-slash-menu-mocha.png,
phone-tasks-latte.png, phone-tasks-mocha.png, phone-trajectory-latte.png,
phone-trajectory-mocha.png, phone-usage-latte.png, phone-usage-mocha.png,
phone-watches-latte.png, phone-watches-mocha.png

grid-desktop-1.png, grid-desktop-2.png, grid-phone.png
```
