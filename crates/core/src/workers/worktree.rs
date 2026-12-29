//! A shikigami's own git worktree: summon creates it on a branch, and archive may remove its folder while keeping the branch.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Worktree {
    pub path: String,
    pub repo: String,
    pub branch: String,
    pub removed: bool,
}

async fn git_output(dir: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C").arg(dir).args(args).kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| format!("git {} timed out", args.first().copied().unwrap_or("")))?
        .map_err(|e| format!("could not run git: {e}"))
}

async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_output(dir, args).await?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().into())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().into())
    }
}

async fn has_commit(repo: &Path, rev: &str) -> bool {
    git(repo, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).await.is_ok()
}

pub async fn validate_add(cwd: &Path, branch: &str, base_ref: Option<&str>) -> Result<PathBuf, String> {
    let top = PathBuf::from(
        git(cwd, &["rev-parse", "--show-toplevel"])
            .await
            .map_err(|_| format!("worktree needs a git checkout, and {} is in none", cwd.display()))?,
    );
    if git(&top, &["check-ref-format", "--branch", branch]).await.is_err() || branch.starts_with('-') {
        return Err(format!("worktree: \"{branch}\" is not a branch name git takes"));
    }
    if let Some(b) = base_ref.map(str::trim).filter(|b| !b.is_empty()) {
        if b.starts_with('-') {
            return Err(format!("worktree: invalid base_ref \"{b}\""));
        }
        if !has_commit(&top, b).await {
            return Err(format!("worktree: base_ref \"{b}\" does not exist in {}", top.display()));
        }
    }
    Ok(top)
}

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
    // An existing branch is checked out as it is so its commits stay intact.
    let known = git(&top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok();
    let args = if known {
        vec!["worktree", "add", &p, branch]
    } else {
        vec!["worktree", "add", "-b", branch, &p, base.unwrap_or("HEAD")]
    };
    git(&top, &args).await.map_err(|e| format!("git worktree add: {e}"))?;
    let inner = path.join(cwd.strip_prefix(&top).unwrap_or(Path::new("")));
    Ok((Worktree { path: p, repo: top.display().to_string(), branch: branch.into(), removed: false }, inner))
}

pub async fn changes(wt: &Worktree) -> Result<Vec<String>, String> {
    Ok(git(Path::new(&wt.path), &["status", "--porcelain"]).await?.lines().map(String::from).collect())
}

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

pub async fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<(), String> {
    if branch.is_empty() || branch.starts_with('-') || branch == "HEAD" {
        return Err(format!("refusing to delete invalid branch \"{branch}\""));
    }
    let flag = if force { "-D" } else { "-d" };
    git(repo, &["branch", flag, branch]).await.map(|_| ()).map_err(|e| format!("git branch {flag} {branch}: {e}"))
}

pub async fn resolve_merge_target(repo: &Path, into: Option<&str>) -> Result<String, String> {
    if let Some(explicit) = into.map(str::trim).filter(|s| !s.is_empty()) {
        if explicit.starts_with('-') {
            return Err(format!("invalid merge target \"{explicit}\""));
        }
        if !has_commit(repo, explicit).await {
            return Err(format!("merge target \"{explicit}\" does not exist in {}", repo.display()));
        }
        return Ok(explicit.into());
    }
    if let Ok(sym) = git(repo, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]).await {
        let short = sym.strip_prefix("refs/remotes/").unwrap_or(&sym);
        if !short.is_empty() && has_commit(repo, short).await {
            return Ok(short.into());
        }
    }
    for cand in ["origin/main", "origin/master", "main", "master", "HEAD"] {
        if has_commit(repo, cand).await {
            return Ok(cand.into());
        }
    }
    Err(format!("could not determine merge target ref in {}", repo.display()))
}

pub async fn is_merged(repo: &Path, branch: &str, into: Option<&str>) -> Result<(bool, String), String> {
    let target = resolve_merge_target(repo, into).await?;
    let branch_ref = format!("refs/heads/{branch}");
    if git(repo, &["rev-parse", "--verify", "--quiet", &branch_ref]).await.is_err() {
        return Ok((true, target));
    }
    let out = git_output(repo, &["merge-base", "--is-ancestor", &branch_ref, &target]).await?;
    match out.status.code() {
        Some(0) => Ok((true, target)),
        Some(1) => Ok((false, target)),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().into()),
    }
}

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
    let (dirty_files, merged, merge_target, prunable, reason) = if !exists {
        let (p, r) = if active_worker {
            (false, format!("active worker ({})", worker_state.as_deref().unwrap_or("active")))
        } else {
            (true, "folder already missing (stale)".into())
        };
        (0, true, None, p, r)
    } else {
        let (dirty, dirty_err) = match changes(wt).await {
            Ok(list) => (list.len(), None),
            Err(e) => (1, Some(format!("status check failed: {e}"))),
        };
        let (merged, target, merge_err) = if wt.branch.is_empty() || wt.branch == "HEAD" {
            (false, None, Some("detached HEAD (not on a named branch)".into()))
        } else {
            match is_merged(Path::new(&wt.repo), &wt.branch, into).await {
                Ok((m, tgt)) => (m, Some(tgt), None),
                Err(e) => (false, None, Some(format!("merge check failed: {e}"))),
            }
        };
        let (p, r) = if active_worker {
            (false, format!("active worker ({})", worker_state.as_deref().unwrap_or("active")))
        } else if let Some(e) = dirty_err {
            (false, e)
        } else if dirty > 0 {
            (false, format!("{dirty} uncommitted/untracked file{}", if dirty == 1 { "" } else { "s" }))
        } else if let Some(e) = merge_err {
            (false, e)
        } else if !merged {
            (false, format!("branch {} is not merged into {}", wt.branch, target.as_deref().unwrap_or("base")))
        } else {
            (true, format!("clean and merged into {}", target.as_deref().unwrap_or("base")))
        };
        (dirty, merged, target, p, r)
    };
    WorktreeStatus {
        path: wt.path.clone(),
        repo: wt.repo.clone(),
        branch: wt.branch.clone(),
        worker_id,
        worker_name,
        worker_state,
        active_worker,
        exists,
        dirty_files,
        merged,
        merge_target,
        stale: !exists || orphan || (prunable && !active_worker),
        prunable,
        reason,
    }
}

pub async fn inspect_orphan_dir(dir: &Path, into: Option<&str>) -> Option<WorktreeStatus> {
    if !dir.is_dir() {
        return None;
    }
    let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await.ok()?;
    let repo = PathBuf::from(&common).parent()?.display().to_string();
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await.unwrap_or_default();
    let wt = Worktree { path: dir.display().to_string(), repo, branch, removed: false };
    Some(inspect(&wt, None, None, None, false, into).await)
}

pub fn format_list(items: &[WorktreeStatus]) -> String {
    if items.is_empty() {
        return "No seimei worktrees found.".into();
    }
    items
        .iter()
        .map(|item| {
            let who = match (&item.worker_name, &item.worker_id, &item.worker_state) {
                (Some(n), Some(id), Some(st)) => format!("{n} ({id}, {st})"),
                _ => "orphan".into(),
            };
            let tag = if item.prunable { "prunable" } else { "keep" };
            let br = if item.branch.is_empty() { "(detached)" } else { &item.branch };
            format!("[{tag}] {who} | branch {br} | {} | {}", item.path, item.reason)
        })
        .collect::<Vec<_>>()
        .join("\n")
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

        let wt_from_ref = base.join("wt-ref");
        let (wt, inner) = add(&repo, "feat/from-base", Some("origin/main"), &wt_from_ref).await.unwrap();
        assert_eq!(inner, wt_from_ref);
        assert_eq!(git(&wt_from_ref, &["rev-parse", "HEAD"]).await.unwrap(), first);
        assert!(!wt_from_ref.join("b.txt").exists());
        remove(&wt, true).await.unwrap();

        let wt_head = base.join("wt-head");
        let (wt2, _) = add(&repo, "feat/from-head", None, &wt_head).await.unwrap();
        assert_eq!(git(&wt_head, &["rev-parse", "HEAD"]).await.unwrap(), second);
        remove(&wt2, true).await.unwrap();

        let wt_missing = base.join("wt-missing");
        let err = add(&repo, "feat/missing", Some("origin/does-not-exist"), &wt_missing).await.unwrap_err();
        assert!(err.contains("base_ref") && err.contains("does not exist"), "{err}");
        assert!(!wt_missing.exists());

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

        let wt_merged_path = base.join("wt-merged");
        let (wt_merged, _) = add(&repo, "feat/merged", None, &wt_merged_path).await.unwrap();
        let st = inspect(&wt_merged, Some("w1".into()), Some("alpha".into()), Some("done".into()), false, Some("main"))
            .await;
        assert!(st.prunable && st.merged && st.dirty_files == 0, "{st:?}");

        std::fs::write(wt_merged_path.join("untracked.txt"), "wip\n").unwrap();
        let st_dirty =
            inspect(&wt_merged, Some("w1".into()), Some("alpha".into()), Some("done".into()), false, Some("main"))
                .await;
        assert!(!st_dirty.prunable && st_dirty.dirty_files == 1, "{st_dirty:?}");
        assert!(st_dirty.reason.contains("uncommitted"), "{}", st_dirty.reason);
        std::fs::remove_file(wt_merged_path.join("untracked.txt")).unwrap();

        let wt_unmerged_path = base.join("wt-unmerged");
        let (wt_unmerged, _) = add(&repo, "feat/unmerged", None, &wt_unmerged_path).await.unwrap();
        std::fs::write(wt_unmerged_path.join("new.txt"), "work\n").unwrap();
        git(&wt_unmerged_path, &["add", "new.txt"]).await.unwrap();
        git(&wt_unmerged_path, &["commit", "-m", "unmerged work"]).await.unwrap();
        let st_unmerged =
            inspect(&wt_unmerged, Some("w2".into()), Some("beta".into()), Some("done".into()), false, Some("main"))
                .await;
        assert!(!st_unmerged.prunable && !st_unmerged.merged && st_unmerged.dirty_files == 0, "{st_unmerged:?}");
        assert!(st_unmerged.reason.contains("not merged"), "{}", st_unmerged.reason);

        let st_active =
            inspect(&wt_merged, Some("w1".into()), Some("alpha".into()), Some("running".into()), true, Some("main"))
                .await;
        assert!(!st_active.prunable && st_active.active_worker, "{st_active:?}");

        remove(&wt_merged, false).await.unwrap();
        delete_branch(&repo, "feat/merged", false).await.unwrap();
        remove(&wt_unmerged, false).await.unwrap();
        assert!(delete_branch(&repo, "feat/unmerged", false).await.is_err());
        delete_branch(&repo, "feat/unmerged", true).await.unwrap();

        let _ = std::fs::remove_dir_all(&base);
    }
}
