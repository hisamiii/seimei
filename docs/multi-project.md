# Multi-project workflow

seimei keeps one permanent conversation across all of your projects. A few lightweight conventions keep interleaved turns unambiguous, memory compact, and context focused on the active repo.

## Stream hygiene

Use four small habits so parallel work never blurs together on a phone screen.

- **Project-prefixed shikigami names**: name workers `<project>-<task>` (such as `api-auth-fix` or `web-dark-mode`) so cards, logs, and board items read clearly at a glance.
- **Quote interleaved turns**: start replies with `re: <exact snippet>` when answering an earlier message while another thread is moving.
- **Project switch line**: start a reply with `[project]` on its own line when pivoting from one repo to another.
- **One-line fork check**: if a short message ("ship it", "run tests") could match two active projects, ask one quick line first.

## Three-tier memory layout

Keep durable state small and layered so compaction restores what matters without bloating every turn.

1. **`rules.md`** in seimei's data folder: permanent standing rules and workflow preferences that rarely change.
2. **`state.md`** in seimei's data folder, kept under 4.5 KB: one dated heading per active project (`## <project> (YYYY-MM-DD)`) plus an explicit `## paused and parked` section. Sections older than 10 days emit a stale-state hint after compaction so forgotten items get pruned or parked.
3. **`assets.md`** in seimei's data folder plus a per-repo **`STATUS.md`** (15 to 20 lines in each repo root): `assets.md` holds static paths, ports, and URLs. Each repo's `STATUS.md` carries its current branch, open work, and next command.

Starter `state.md` template:

```markdown
## api (2026-12-28)
- Branch `feat/rate-limit`: middleware done, integration tests running (`api-rl-test`).
- Next: merge to `main` and prune worktree.

## frontend (2026-12-27)
- Clean on `main`; waiting on new error payload from `api`.

## paused and parked
- `docs-site` (2026-12-10): search index upgrade parked until next sprint.
```

Starter per-repo `STATUS.md` template:

```markdown
# STATUS (api)
- Main branch: `main` (v1.4.2)
- Active branch: `feat/rate-limit`
- Done: token bucket store, unit tests
- Open: integration test suite, changelog entry
- Verify: `cargo test --workspace`
- Next: merge `feat/rate-limit` into `main`
```

## Topic cues (`triggers.toml`)

Put project-specific paths, deploy commands, and invariants in `<state_dir>/triggers.toml` instead of `rules.md`. seimei hot-reloads `triggers.toml` and appends matching cues only on turns that mention those keywords, keeping unrelated turns lean and prompt caches warm.

```toml
[[trigger]]
id = "api-repo"
keywords = ["api", "rate-limit", "migrations"]
text = "Repo: ~/projects/api. Run `cargo test --workspace` before merge. Never run migrations against prod without a lock."

[[trigger]]
id = "frontend-repo"
keywords = ["frontend", "ui", "storybook"]
text = "Repo: ~/projects/frontend. Check `npm run typecheck` and `npm test` before reporting done."
```
