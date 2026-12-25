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

/// Makes a worktree at `path` for the checkout that holds `cwd`: on `branch`, from the checkout's HEAD when the branch is new.
/// Returns it, and the folder in it that stands for `cwd` (the same subfolder).
pub async fn add(cwd: &Path, branch: &str, path: &Path) -> Result<(Worktree, PathBuf), String> {
    let none = |_| format!("worktree needs a git checkout, and {} is in none", cwd.display());
    let top = PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"]).await.map_err(none)?);
    if git(&top, &["check-ref-format", "--branch", branch]).await.is_err() || branch.starts_with('-') {
        return Err(format!("worktree: \"{branch}\" is not a branch name git takes"));
    }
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
    let args =
        if known { vec!["worktree", "add", p, branch] } else { vec!["worktree", "add", "-b", branch, p, "HEAD"] };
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
