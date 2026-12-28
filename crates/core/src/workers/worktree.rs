//! A shikigami's own git worktree: summon makes it on a branch of the checkout it names, and archive may remove its folder.
//! The branch always stays, so removing a worktree never loses a commit.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A worktree summon made for a shikigami: its folder, the checkout it came from and its branch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Worktree {
    pub path: String,
    pub repo: String,
    pub branch: String,
    /// Its folder is gone (archive removed it); the branch stays in repo.
    pub removed: bool,
}

/// git in `dir`: its trimmed stdout, or its stderr as the error.
async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| format!("git {} timed out", args.first().copied().unwrap_or("")))?
        .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Validates that `cwd` is inside a git checkout and that `branch` and optional `base_ref` are valid.
/// Returns the repository top-level path.
pub async fn validate_add(cwd: &Path, branch: &str, base_ref: Option<&str>) -> Result<PathBuf, String> {
    let none = |_| format!("worktree needs a git checkout, and {} is in none", cwd.display());
    let top = PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"]).await.map_err(none)?);
    if git(&top, &["check-ref-format", "--branch", branch]).await.is_err() || branch.starts_with('-') {
        return Err(format!("worktree: \"{branch}\" is not a branch name git takes"));
    }
    if let Some(b) = base_ref.map(str::trim).filter(|b| !b.is_empty()) {
        if b.starts_with('-') {
            return Err(format!("worktree: invalid base_ref \"{b}\""));
        }
        let verify = format!("{b}^{{commit}}");
        git(&top, &["rev-parse", "--verify", "--quiet", &verify])
            .await
            .map_err(|_| format!("worktree: base_ref \"{b}\" does not exist in {}", top.display()))?;
    }
    Ok(top)
}

/// Makes a worktree at `path` for the checkout that holds `cwd`: on `branch`, from `base_ref` (or HEAD) when the branch is new.
/// Returns it, and the folder in it that stands for `cwd` (the same subfolder).
pub async fn add(cwd: &Path, branch: &str, base_ref: Option<&str>, path: &Path) -> Result<(Worktree, PathBuf), String> {
    let top = validate_add(cwd, branch, base_ref).await?;
    let base = base_ref.map(str::trim).filter(|b| !b.is_empty());
    if path.exists() {
        return Err(format!("worktree: {} is there already", path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("worktree: {}: {e}", parent.display()))?;
    }
    let p = path.display().to_string();
    let p = p.as_str();
    // An existing branch is checked out as it is: never reset, so its commits stay.
    let known = git(&top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok();
    let args = if known {
        vec!["worktree", "add", p, branch]
    } else {
        vec!["worktree", "add", "-b", branch, p, base.unwrap_or("HEAD")]
    };
    git(&top, &args).await.map_err(|e| format!("git worktree add: {e}"))?;
    let inner = path.join(cwd.strip_prefix(&top).unwrap_or(Path::new("")));
    let wt = Worktree { path: p.into(), repo: top.display().to_string(), branch: branch.into(), removed: false };
    Ok((wt, inner))
}

/// The worktree's changes not committed, as `git status --porcelain` lists them: modified, staged and untracked files.
pub async fn changes(wt: &Worktree) -> Result<Vec<String>, String> {
    let out = git(Path::new(&wt.path), &["status", "--porcelain"]).await?;
    Ok(out.lines().map(String::from).collect())
}

/// Removes the worktree's folder; `force` drops changes not committed too. A folder that is gone already is only pruned.
pub async fn remove(wt: &Worktree, force: bool) -> Result<(), String> {
    let repo = Path::new(&wt.repo);
    if !Path::new(&wt.path).exists() {
        return git(repo, &["worktree", "prune"]).await.map(|_| ()).map_err(|e| format!("git worktree prune: {e}"));
    }
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&wt.path);
    git(repo, &args).await.map(|_| ()).map_err(|e| format!("git worktree remove: {e}"))
}

/// Deletes a local branch in `repo`: safe `-d` by default, `-D` only when `force` is true.
pub async fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<(), String> {
    if branch.is_empty() || branch.starts_with('-') || branch == "HEAD" {
        return Err(format!("refusing to delete invalid branch \"{branch}\""));
    }
    let flag = if force { "-D" } else { "-d" };
    git(repo, &["branch", flag, branch]).await.map(|_| ()).map_err(|e| format!("git branch {flag} {branch}: {e}"))
}

/// Resolves the target ref used to check whether a worktree branch has been merged.
pub async fn resolve_merge_target(repo: &Path, into: Option<&str>) -> Result<String, String> {
    if let Some(explicit) = into.map(str::trim).filter(|s| !s.is_empty()) {
        if explicit.starts_with('-') {
            return Err(format!("invalid merge target \"{explicit}\""));
        }
        let verify = format!("{explicit}^{{commit}}");
        git(repo, &["rev-parse", "--verify", "--quiet", &verify])
            .await
            .map_err(|_| format!("merge target \"{explicit}\" does not exist in {}", repo.display()))?;
        return Ok(explicit.to_string());
    }
    if let Ok(sym) = git(repo, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).await {
        let short = sym.strip_prefix("refs/remotes/").unwrap_or(&sym).to_string();
        if !short.is_empty() && git(repo, &["rev-parse", "--verify", "--quiet", &format!("{short}^{{commit}}")]).await.is_ok() {
            return Ok(short);
        }
    }
    for cand in ["origin/main", "origin/master", "main", "master", "HEAD"] {
        if git(repo, &["rev-parse", "--verify", "--quiet", &format!("{cand}^{{commit}}")]).await.is_ok() {
            return Ok(cand.to_string());
        }
    }
    Err(format!("could not determine merge target ref in {}", repo.display()))
}

/// Returns `(merged, target_ref)` for `branch` in `repo`; fails closed on git errors.
pub async fn is_merged(repo: &Path, branch: &str, into: Option<&str>) -> Result<(bool, String), String> {
    let target = resolve_merge_target(repo, into).await?;
    let branch_ref = format!("refs/heads/{branch}");
    if git(repo, &["rev-parse", "--verify", "--quiet", &branch_ref]).await.is_err() {
        // Branch no longer exists locally: nothing unmerged left on that ref.
        return Ok((true, target));
    }
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["merge-base", "--is-ancestor", &branch_ref, &target])
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| "git merge-base timed out".to_string())?
        .map_err(|e| format!("could not run git: {e}"))?;
    match out.status.code() {
        Some(0) => Ok((true, target)),
        Some(1) => Ok((false, target)),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// Safety inspection snapshot for one seimei-managed worktree.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorktreeStatus {
    pub path: String,
    pub repo: String,
    pub branch: String,
    pub worker_id: Option<String>,
    pub worker_name: Option<String>,
    pub worker_state: Option<String>,
    pub active_worker: bool,
    pub exists: bool,
    pub dirty_files: usize,
    pub merged: bool,
    pub merge_target: Option<String>,
    pub stale: bool,
    pub prunable: bool,
    pub reason: String,
}

/// Inspects a worktree for active worker, dirty files, and merge status (fail-closed).
pub async fn inspect(
    wt: &Worktree,
    worker_id: Option<String>,
    worker_name: Option<String>,
    worker_state: Option<String>,
    active_worker: bool,
    into: Option<&str>,
) -> WorktreeStatus {
    let exists = Path::new(&wt.path).exists();
    let orphan = worker_id.is_none();
    if !exists {
        let (prunable, reason) = if active_worker {
            (false, format!("active worker ({})", worker_state.as_deref().unwrap_or("active")))
        } else {
            (true, "folder already missing (stale)".into())
        };
        return WorktreeStatus {
            path: wt.path.clone(),
            repo: wt.repo.clone(),
            branch: wt.branch.clone(),
            worker_id,
            worker_name,
            worker_state,
            active_worker,
            exists: false,
            dirty_files: 0,
            merged: true,
            merge_target: None,
            stale: true,
            prunable,
            reason,
        };
    }

    let (dirty_files, dirty_err) = match changes(wt).await {
        Ok(list) => (list.len(), None),
        Err(e) => (1, Some(format!("status check failed: {e}"))),
    };
    let (merged, merge_target, merge_err) = if wt.branch.is_empty() || wt.branch == "HEAD" {
        (false, None, Some("detached HEAD (not on a named branch)".into()))
    } else {
        match is_merged(Path::new(&wt.repo), &wt.branch, into).await {
            Ok((m, target)) => (m, Some(target), None),
            Err(e) => (false, None, Some(format!("merge check failed: {e}"))),
        }
    };

    let (prunable, reason) = if active_worker {
        (false, format!("active worker ({})", worker_state.as_deref().unwrap_or("active")))
    } else if let Some(e) = dirty_err {
        (false, e)
    } else if dirty_files > 0 {
        (false, format!("{dirty_files} uncommitted/untracked file{}", if dirty_files == 1 { "" } else { "s" }))
    } else if let Some(e) = merge_err {
        (false, e)
    } else if !merged {
        let tgt = merge_target.as_deref().unwrap_or("base");
        (false, format!("branch {} is not merged into {tgt}", wt.branch))
    } else {
        let tgt = merge_target.as_deref().unwrap_or("base");
        (true, format!("clean and merged into {tgt}"))
    };

    WorktreeStatus {
        path: wt.path.clone(),
        repo: wt.repo.clone(),
        branch: wt.branch.clone(),
        worker_id,
        worker_name,
        worker_state,
        active_worker,
        exists: true,
        dirty_files,
        merged,
        merge_target,
        stale: orphan || (prunable && !active_worker),
        prunable,
        reason,
    }
}

/// Inspects an untracked directory under `<state>/worktrees/` if it is a git worktree.
pub async fn inspect_orphan_dir(dir: &Path, into: Option<&str>) -> Option<WorktreeStatus> {
    if !dir.is_dir() {
        return None;
    }
    let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await.ok()?;
    let common_path = PathBuf::from(&common);
    let repo = common_path.parent()?.display().to_string();
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await.unwrap_or_default();
    let wt = Worktree { path: dir.display().to_string(), repo, branch, removed: false };
    Some(inspect(&wt, None, None, None, false, into).await)
}

/// Formats inspected worktrees as concise plain text for the `worktrees` tool and CLI.
pub fn format_list(items: &[WorktreeStatus]) -> String {
    if items.is_empty() {
        return "No seimei worktrees found.".into();
    }
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        let who = match (&item.worker_name, &item.worker_id, &item.worker_state) {
            (Some(n), Some(id), Some(st)) => format!("{n} ({id}, {st})"),
            _ => "orphan".into(),
        };
        let tag = if item.prunable { "prunable" } else { "keep" };
        lines.push(format!(
            "[{tag}] {who} | branch {} | {} | {}",
            if item.branch.is_empty() { "(detached)" } else { &item.branch },
            item.path,
            item.reason
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn init_repo(dir: &Path) -> (String, String) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-b", "main"]).await.unwrap();
        git(dir, &["config", "user.email", "test@example.com"]).await.unwrap();
        git(dir, &["config", "user.name", "Test"]).await.unwrap();
        std::fs::write(dir.join("a.txt"), "first\n").unwrap();
        git(dir, &["add", "a.txt"]).await.unwrap();
        git(dir, &["commit", "-m", "first"]).await.unwrap();
        let first = git(dir, &["rev-parse", "HEAD"]).await.unwrap();
        // Simulate a remote-tracking ref pointing to the first commit while HEAD advances.
        git(dir, &["update-ref", "refs/remotes/origin/main", &first]).await.unwrap();
        std::fs::write(dir.join("b.txt"), "second\n").unwrap();
        git(dir, &["add", "b.txt"]).await.unwrap();
        git(dir, &["commit", "-m", "second"]).await.unwrap();
        let second = git(dir, &["rev-parse", "HEAD"]).await.unwrap();
        (first, second)
    }

    #[tokio::test]
    async fn add_with_base_ref_branches_from_target_ref_and_validates() {
        let base = std::env::temp_dir().join(format!("seimei-wt-base-{}", crate::util::uuid4()));
        let repo = base.join("repo");
        let (first, second) = init_repo(&repo).await;
        assert_ne!(first, second);

        // With base_ref="origin/main", the new worktree branch starts at the first commit, not HEAD.
        let wt_from_ref = base.join("wt-ref");
        let (wt, inner) = add(&repo, "feat/from-base", Some("origin/main"), &wt_from_ref).await.unwrap();
        assert_eq!(inner, wt_from_ref);
        assert_eq!(git(&wt_from_ref, &["rev-parse", "HEAD"]).await.unwrap(), first);
        assert!(!wt_from_ref.join("b.txt").exists());
        remove(&wt, true).await.unwrap();

        // Without base_ref, the new worktree branch defaults to HEAD (second commit).
        let wt_head = base.join("wt-head");
        let (wt2, _) = add(&repo, "feat/from-head", None, &wt_head).await.unwrap();
        assert_eq!(git(&wt_head, &["rev-parse", "HEAD"]).await.unwrap(), second);
        remove(&wt2, true).await.unwrap();

        // Nonexistent base_ref fails loudly without creating the worktree directory.
        let wt_missing = base.join("wt-missing");
        let err = add(&repo, "feat/missing", Some("origin/does-not-exist"), &wt_missing).await.unwrap_err();
        assert!(err.contains("base_ref") && err.contains("does not exist"), "{err}");
        assert!(!wt_missing.exists());

        // Leading-dash base_ref is rejected before invoking git.
        let wt_dash = base.join("wt-dash");
        let err = add(&repo, "feat/dash", Some("--detach"), &wt_dash).await.unwrap_err();
        assert!(err.contains("invalid base_ref"), "{err}");
        assert!(!wt_dash.exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn inspect_enforces_dirty_and_unmerged_safety_and_detects_merged() {
        let base = std::env::temp_dir().join(format!("seimei-wt-gc-{}", crate::util::uuid4()));
        let repo = base.join("repo");
        init_repo(&repo).await;

        // 1. Clean branch merged into main -> prunable.
        let wt_merged_path = base.join("wt-merged");
        let (wt_merged, _) = add(&repo, "feat/merged", None, &wt_merged_path).await.unwrap();
        let st = inspect(&wt_merged, Some("w1".into()), Some("alpha".into()), Some("done".into()), false, Some("main")).await;
        assert!(st.prunable && st.merged && st.dirty_files == 0, "{st:?}");

        // 2. Dirty file on merged branch -> refused (!prunable).
        std::fs::write(wt_merged_path.join("untracked.txt"), "wip\n").unwrap();
        let st_dirty = inspect(&wt_merged, Some("w1".into()), Some("alpha".into()), Some("done".into()), false, Some("main")).await;
        assert!(!st_dirty.prunable && st_dirty.dirty_files == 1, "{st_dirty:?}");
        assert!(st_dirty.reason.contains("uncommitted"), "{}", st_dirty.reason);
        std::fs::remove_file(wt_merged_path.join("untracked.txt")).unwrap();

        // 3. Unmerged commit on branch -> refused (!prunable).
        let wt_unmerged_path = base.join("wt-unmerged");
        let (wt_unmerged, _) = add(&repo, "feat/unmerged", None, &wt_unmerged_path).await.unwrap();
        std::fs::write(wt_unmerged_path.join("new.txt"), "work\n").unwrap();
        git(&wt_unmerged_path, &["add", "new.txt"]).await.unwrap();
        git(&wt_unmerged_path, &["commit", "-m", "unmerged work"]).await.unwrap();
        let st_unmerged =
            inspect(&wt_unmerged, Some("w2".into()), Some("beta".into()), Some("done".into()), false, Some("main")).await;
        assert!(!st_unmerged.prunable && !st_unmerged.merged && st_unmerged.dirty_files == 0, "{st_unmerged:?}");
        assert!(st_unmerged.reason.contains("not merged"), "{}", st_unmerged.reason);

        // 4. Active worker on clean merged branch -> refused (!prunable).
        let st_active =
            inspect(&wt_merged, Some("w1".into()), Some("alpha".into()), Some("running".into()), true, Some("main")).await;
        assert!(!st_active.prunable && st_active.active_worker, "{st_active:?}");

        // 5. Cleanup works cleanly and safe delete_branch refuses unmerged without force.
        remove(&wt_merged, false).await.unwrap();
        delete_branch(&repo, "feat/merged", false).await.unwrap();
        remove(&wt_unmerged, false).await.unwrap();
        assert!(delete_branch(&repo, "feat/unmerged", false).await.is_err());
        delete_branch(&repo, "feat/unmerged", true).await.unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }
}
