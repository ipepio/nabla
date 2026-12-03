//! Git worktree management for Nabla workspaces, with optional Docker Compose
//! cleanup when removing a worktree that used the `worktree-docker` override.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Env file written by the `worktree-docker` skill (excluded via `.git/info/exclude`).
pub const WORKTREE_ENV_FILE: &str = ".env.nabla-worktree";
/// Compose override written by the `worktree-docker` skill (excluded via `.git/info/exclude`).
pub const WORKTREE_COMPOSE_OVERRIDE: &str = "docker-compose.nabla.override.yml";

/// One entry from `git worktree list --porcelain`, enriched with Nabla Docker
/// override metadata when present on disk.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeInfo {
    pub path: String,
    pub branch: Option<String>,
    pub head: String,
    pub is_main: bool,
    pub is_detached: bool,
    pub bare: bool,
    /// `COMPOSE_PROJECT_NAME` from `.env.nabla-worktree`, if present.
    pub compose_project: Option<String>,
    /// True when `docker-compose.nabla.override.yml` exists in this worktree.
    pub has_nabla_docker_override: bool,
}

/// Summary returned by `worktree_list` for one workspace directory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeListResult {
    pub is_git_repo: bool,
    pub repo_name: Option<String>,
    pub main_path: Option<String>,
    /// Sibling directory where Nabla creates new worktrees (`../<repo>-worktrees`).
    pub worktrees_dir: Option<String>,
    /// True when a Docker Compose file (`compose.yml`/`yaml`, `docker-compose.yml`/`yaml`)
    /// is present in the repository root.
    pub has_docker_compose: bool,
    pub worktrees: Vec<GitWorktreeInfo>,
}

/// Returns `true` when `dir` contains a standard Docker Compose file.
pub fn has_docker_compose_file(dir: &Path) -> bool {
    const CANDIDATES: [&str; 4] = [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ];
    CANDIDATES.iter().any(|name| dir.join(name).is_file())
}

/// Outcome of `remove_worktree`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveWorktreeOutcome {
    pub removed_path: String,
    pub docker_stopped: bool,
    pub docker_note: Option<String>,
}

/// Validates a user-supplied git branch name conservatively.
pub fn validate_branch_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Branch name is required.".to_string());
    }
    if trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed.contains('\\')
    {
        return Err(format!("Invalid git branch name: `{trimmed}`"));
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '~' | '^' | ':' | '?' | '*' | '['))
    {
        return Err(format!("Invalid git branch name: `{trimmed}`"));
    }
    Ok(trimmed.to_string())
}

/// Turns a branch name (`feat/checkout_v2`) into a safe directory segment (`feat-checkout_v2`).
pub fn branch_to_dir_slug(branch: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in branch.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let cleaned = out.trim_matches(['-', '.']).to_string();
    if cleaned.is_empty() {
        "worktree".to_string()
    } else {
        cleaned
    }
}

/// Computes the sibling worktrees root (`../<repo>-worktrees`) for a repository's
/// main worktree directory.
pub fn sibling_worktrees_dir(main_repo: &Path) -> PathBuf {
    let repo_name = main_repo
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("repo");
    let parent = main_repo.parent().unwrap_or(main_repo);
    parent.join(format!("{repo_name}-worktrees"))
}

/// Reads `COMPOSE_PROJECT_NAME=...` from `<worktree>/.env.nabla-worktree`.
pub fn read_compose_project(worktree_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(worktree_dir.join(WORKTREE_ENV_FILE)).ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(val) = trimmed.strip_prefix("COMPOSE_PROJECT_NAME=") {
            let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

fn enrich_docker_metadata(entry: &mut GitWorktreeInfo) {
    let dir = Path::new(&entry.path);
    entry.compose_project = read_compose_project(dir);
    entry.has_nabla_docker_override = dir.join(WORKTREE_COMPOSE_OVERRIDE).is_file();
}

/// Parses `git worktree list --porcelain` output into structured entries.
/// The first stanza reported by git is always the main worktree.
pub fn parse_porcelain(raw: &str) -> Vec<GitWorktreeInfo> {
    let mut out = Vec::new();
    let mut current_path: Option<String> = None;
    let mut head = String::new();
    let mut branch: Option<String> = None;
    let mut detached = false;
    let mut bare = false;

    let flush = |out: &mut Vec<GitWorktreeInfo>,
                 path: &mut Option<String>,
                 head: &mut String,
                 branch: &mut Option<String>,
                 detached: &mut bool,
                 bare: &mut bool| {
        if let Some(p) = path.take() {
            let is_main = out.is_empty();
            let mut info = GitWorktreeInfo {
                path: p,
                branch: branch.take(),
                head: std::mem::take(head),
                is_main,
                is_detached: *detached,
                bare: *bare,
                compose_project: None,
                has_nabla_docker_override: false,
            };
            enrich_docker_metadata(&mut info);
            out.push(info);
        }
        *detached = false;
        *bare = false;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut out,
                &mut current_path,
                &mut head,
                &mut branch,
                &mut detached,
                &mut bare,
            );
            continue;
        }
        if let Some(p) = trimmed.strip_prefix("worktree ") {
            flush(
                &mut out,
                &mut current_path,
                &mut head,
                &mut branch,
                &mut detached,
                &mut bare,
            );
            current_path = Some(p.trim().to_string());
        } else if let Some(h) = trimmed.strip_prefix("HEAD ") {
            head = h.trim().chars().take(12).collect();
        } else if let Some(b) = trimmed.strip_prefix("branch ") {
            let b = b.trim();
            branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if trimmed == "detached" {
            detached = true;
        } else if trimmed == "bare" {
            bare = true;
        }
    }

    flush(
        &mut out,
        &mut current_path,
        &mut head,
        &mut branch,
        &mut detached,
        &mut bare,
    );
    out
}

fn run_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if msg.is_empty() {
            format!("git {} failed with status {}", args.join(" "), output.status)
        } else {
            msg
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Lists all git worktrees associated with `dir`. If `dir` is not inside a git
/// repository, returns `is_git_repo: false` with an empty list instead of an error.
pub fn list_worktrees(dir: &Path) -> Result<WorktreeListResult, String> {
    if !dir.is_dir() {
        return Err(format!("directory does not exist: {}", dir.display()));
    }
    let check = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output();
    let Ok(out) = check else {
        return Ok(WorktreeListResult {
            is_git_repo: false,
            repo_name: None,
            main_path: None,
            worktrees_dir: None,
            has_docker_compose: has_docker_compose_file(dir),
            worktrees: Vec::new(),
        });
    };
    if !out.status.success() {
        return Ok(WorktreeListResult {
            is_git_repo: false,
            repo_name: None,
            main_path: None,
            worktrees_dir: None,
            has_docker_compose: has_docker_compose_file(dir),
            worktrees: Vec::new(),
        });
    }

    let porcelain = run_git(dir, &["worktree", "list", "--porcelain"])?;
    let worktrees = parse_porcelain(&porcelain);
    let main_path = worktrees.first().map(|w| PathBuf::from(&w.path));
    let repo_name = main_path
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string);
    let worktrees_dir = main_path
        .as_deref()
        .map(|p| sibling_worktrees_dir(p).to_string_lossy().to_string());
    let has_docker_compose = has_docker_compose_file(dir)
        || main_path
            .as_deref()
            .is_some_and(has_docker_compose_file);

    Ok(WorktreeListResult {
        is_git_repo: true,
        repo_name,
        main_path: main_path.map(|p| p.to_string_lossy().to_string()),
        worktrees_dir,
        has_docker_compose,
        worktrees,
    })
}

/// Creates a new git worktree in `../<repo>-worktrees/<branch-slug>`.
/// If `branch` already exists as a local branch, checks it out; otherwise
/// creates a new branch (optionally starting from `base_ref`).
pub fn create_worktree(
    repo_dir: &Path,
    branch: &str,
    base_ref: Option<&str>,
) -> Result<GitWorktreeInfo, String> {
    let branch = validate_branch_name(branch)?;
    let listed = list_worktrees(repo_dir)?;
    if !listed.is_git_repo {
        return Err("Current workspace is not a git repository.".to_string());
    }
    let main_path = listed
        .main_path
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| "Could not determine main repository path.".to_string())?;

    if listed
        .worktrees
        .iter()
        .any(|w| w.branch.as_deref() == Some(branch.as_str()))
    {
        return Err(format!(
            "Branch `{branch}` is already checked out in another worktree."
        ));
    }

    let wt_root = sibling_worktrees_dir(&main_path);
    fs::create_dir_all(&wt_root)
        .map_err(|e| format!("Failed to create worktrees folder {}: {e}", wt_root.display()))?;

    let slug = branch_to_dir_slug(&branch);
    let target_dir = wt_root.join(&slug);
    if target_dir.exists() {
        return Err(format!(
            "Target worktree path already exists: {}",
            target_dir.display()
        ));
    }

    let ref_name = format!("refs/heads/{branch}");
    let branch_exists = Command::new("git")
        .arg("-C")
        .arg(&main_path)
        .args(["show-ref", "--verify", "--quiet", &ref_name])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let target_str = target_dir.to_string_lossy().to_string();
    let trimmed_base = base_ref.map(str::trim).filter(|s| !s.is_empty());

    if branch_exists {
        run_git(&main_path, &["worktree", "add", &target_str, &branch])?;
    } else if let Some(base) = trimmed_base {
        run_git(
            &main_path,
            &["worktree", "add", "-b", &branch, &target_str, base],
        )?;
    } else {
        run_git(&main_path, &["worktree", "add", "-b", &branch, &target_str])?;
    }

    let refreshed = list_worktrees(&main_path)?;
    refreshed
        .worktrees
        .into_iter()
        .find(|w| paths_match(Path::new(&w.path), &target_dir))
        .ok_or_else(|| {
            format!(
                "Worktree was created at {} but did not appear in `git worktree list`.",
                target_dir.display()
            )
        })
}

/// Removes a linked git worktree, optionally stopping its associated Docker
/// Compose stack first when `.env.nabla-worktree` specifies `COMPOSE_PROJECT_NAME`.
pub fn remove_worktree(
    repo_dir: &Path,
    worktree_path: &Path,
    stop_docker: bool,
    force: bool,
) -> Result<RemoveWorktreeOutcome, String> {
    let listed = list_worktrees(repo_dir)?;
    if !listed.is_git_repo {
        return Err("Workspace is not a git repository.".to_string());
    }
    let main_path = listed
        .main_path
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| "Could not determine main repository path.".to_string())?;

    let target = listed
        .worktrees
        .iter()
        .find(|w| paths_match(Path::new(&w.path), worktree_path))
        .ok_or_else(|| {
            format!(
                "Path `{}` is not a registered worktree of this repository.",
                worktree_path.display()
            )
        })?
        .clone();

    if target.is_main {
        return Err("Cannot remove the main repository worktree.".to_string());
    }

    let mut docker_stopped = false;
    let mut docker_note: Option<String> = None;
    if stop_docker && let Some(ref project) = target.compose_project {
        match Command::new("docker")
            .current_dir(&target.path)
            .args(["compose", "-p", project, "down", "-v", "--remove-orphans"])
            .output()
        {
            Ok(out) if out.status.success() => {
                docker_stopped = true;
                docker_note = Some(format!("Stopped Docker Compose stack `{project}`."));
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                docker_note = Some(format!(
                    "Docker Compose down for `{project}` returned {}: {}",
                    out.status,
                    if err.is_empty() { "unknown error" } else { &err }
                ));
            }
            Err(err) => {
                docker_note = Some(format!(
                    "Could not invoke `docker compose` for `{project}`: {err}"
                ));
            }
        }
    }

    if force {
        run_git(&main_path, &["worktree", "remove", "--force", &target.path])?;
    } else {
        run_git(&main_path, &["worktree", "remove", &target.path])?;
    }
    let _ = run_git(&main_path, &["worktree", "prune"]);

    Ok(RemoveWorktreeOutcome {
        removed_path: target.path,
        docker_stopped,
        docker_note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_branch_names_and_builds_safe_slugs() {
        assert_eq!(validate_branch_name("feat/checkout").unwrap(), "feat/checkout");
        assert!(validate_branch_name("").is_err());
        assert!(validate_branch_name("-bad").is_err());
        assert!(validate_branch_name("a..b").is_err());
        assert!(validate_branch_name("has space").is_err());
        assert_eq!(branch_to_dir_slug("feat/checkout_v2"), "feat-checkout_v2");
        assert_eq!(branch_to_dir_slug("Fix/Bug #12"), "fix-bug-12");
    }

    #[test]
    fn parses_porcelain_and_reads_compose_project_from_env() {
        let dir = std::env::temp_dir().join(format!("nabla-wt-env-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(WORKTREE_ENV_FILE),
            "# generated\nCOMPOSE_PROJECT_NAME=myapp-feat-login\nNABLA_PORT_OFFSET=100\n",
        )
        .unwrap();
        fs::write(dir.join(WORKTREE_COMPOSE_OVERRIDE), "services: {}\n").unwrap();

        let porcelain = format!(
            "worktree /tmp/main\nHEAD aabbccddeeff1122\nbranch refs/heads/main\n\nworktree {}\nHEAD 1122334455667788\nbranch refs/heads/feat/login\n",
            dir.display()
        );
        let parsed = parse_porcelain(&porcelain);
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].is_main);
        assert_eq!(parsed[0].branch.as_deref(), Some("main"));
        assert!(!parsed[1].is_main);
        assert_eq!(parsed[1].branch.as_deref(), Some("feat/login"));
        assert_eq!(parsed[1].compose_project.as_deref(), Some("myapp-feat-login"));
        assert!(parsed[1].has_nabla_docker_override);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn creates_lists_and_removes_real_git_worktree_in_sibling_dir() {
        let base = std::env::temp_dir().join(format!("nabla-wt-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("demo-repo");
        fs::create_dir_all(&repo).unwrap();

        run_git(&repo, &["init", "-b", "main"]).unwrap();
        run_git(&repo, &["config", "user.email", "test@nabla.local"]).unwrap();
        run_git(&repo, &["config", "user.name", "Nabla Test"]).unwrap();
        fs::write(repo.join("README.md"), "# demo\n").unwrap();
        run_git(&repo, &["add", "README.md"]).unwrap();
        run_git(&repo, &["commit", "-m", "initial"]).unwrap();

        let initial = list_worktrees(&repo).unwrap();
        assert!(initial.is_git_repo);
        assert!(!initial.has_docker_compose);
        assert_eq!(initial.worktrees.len(), 1);
        assert!(initial.worktrees[0].is_main);

        fs::write(repo.join("docker-compose.yml"), "services: {}\n").unwrap();
        assert!(list_worktrees(&repo).unwrap().has_docker_compose);

        let created = create_worktree(&repo, "feat/docker-preview", None).unwrap();
        assert!(!created.is_main);
        assert_eq!(created.branch.as_deref(), Some("feat/docker-preview"));
        assert!(Path::new(&created.path).is_dir());
        assert!(created.path.contains("demo-repo-worktrees"));

        // Refuses removing the main worktree.
        assert!(remove_worktree(&repo, &repo, false, false).is_err());

        // Removes linked worktree cleanly.
        let removed = remove_worktree(&repo, Path::new(&created.path), false, false).unwrap();
        assert_eq!(removed.removed_path, created.path);
        assert!(!Path::new(&created.path).exists());

        let after = list_worktrees(&repo).unwrap();
        assert_eq!(after.worktrees.len(), 1);

        let _ = fs::remove_dir_all(&base);
    }
}
