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
}
