//! Opt-in isolated review export for finished Task runs (Phase 6.4).
//!
//! Exports previewed run text into a new detached, sparse Git worktree in a
//! random sibling folder outside the workspace. Main files, branches, commits
//! and `.git/config` stay untouched; no hooks, filters or auto-cleanup run.
//!
//! ## Manual inspection, diffing and removal
//! - Inspect the plain Markdown artifact at the returned absolute path.
//! - Status: `git -C <worktree-dir> status` (lists only the artifact).
//! - Diff: `git diff --no-index -- <workspace-file> <artifact>`.
//! - After saving any wanted changes, move the artifact out and use
//!   `git -C <workspace> worktree remove <worktree-dir>`. Never force removal.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MAX_EXPORT_BYTES: usize = 256 * 1024;
const MAX_RUN_ID_LEN: usize = 128;
const ARTIFACT_FILENAME: &str = "nabla-task-output.md";
const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// Exports `text` for a finished run into a new detached sibling Git worktree
/// and returns the absolute path to the standalone Markdown artifact.
pub(crate) fn export(workspace: &Path, run_id: &str, text: &str) -> Result<String, String> {
    validate_inputs(workspace, run_id, text)?;
    verify_git_binary()?;
    let (ws_root, head_oid) = verify_git_repo_root(workspace)?;
    let dest = allocate_sibling_path(&ws_root)?;
    let worktree = create_detached_sparse_worktree(&ws_root, &dest, &head_oid)?;
    write_artifact(&worktree, text)
}

fn validate_inputs(workspace: &Path, run_id: &str, text: &str) -> Result<(), String> {
    let valid_id = !run_id.is_empty()
        && run_id.len() <= MAX_RUN_ID_LEN
        && !run_id.starts_with('-')
        && run_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid_id {
        return Err("Invalid task run identifier.".into());
    }
    if text.trim().is_empty() {
        return Err("Task output is empty.".into());
    }
    if text.len() > MAX_EXPORT_BYTES {
        return Err("Task output exceeds the 256 KiB export limit.".into());
    }
    if !workspace.is_absolute()
        || workspace
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("Workspace path must be absolute and free of '..' traversal.".into());
    }
    Ok(())
}

fn verify_git_binary() -> Result<(), String> {
    let out = git_cmd(None)
        .arg("--version")
        .output()
        .map_err(|e| format!("Git unavailable: {e}"))?;
    if !out.status.success()
        || !String::from_utf8_lossy(&out.stdout)
            .trim()
            .starts_with("git version ")
    {
        return Err("Unrecognized or failing git executable.".into());
    }
    Ok(())
}

fn resolve_real_dir(path: &Path, label: &str) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{label} unavailable: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("{label} must be a real directory, not a symlink."));
    }
    let canon = fs::canonicalize(path).map_err(|e| format!("Failed to resolve {label}: {e}"))?;
    Ok(normalize_path(canon))
}

fn verify_git_repo_root(workspace: &Path) -> Result<(PathBuf, String), String> {
    let ws_root = resolve_real_dir(workspace, "Workspace")?;
    let dot_git = fs::symlink_metadata(ws_root.join(".git"))
        .map_err(|_| "Workspace is not a Git repository root.".to_string())?;
    if dot_git.file_type().is_symlink() || !(dot_git.is_dir() || dot_git.is_file()) {
        return Err("Workspace .git entry must be a regular file or directory.".into());
    }
    let rev = run_git_utf8(
        &ws_root,
        &[
            "rev-parse",
            "--show-toplevel",
            "--is-inside-work-tree",
            "--is-bare-repository",
        ],
    )?;
    let lines: Vec<&str> = rev.lines().map(str::trim).collect();
    if lines.len() != 3 || lines[1] != "true" || lines[2] != "false" {
        return Err("Workspace is not a non-bare Git working tree.".into());
    }
    let toplevel = normalize_path(
        fs::canonicalize(Path::new(lines[0]))
            .map_err(|e| format!("Top-level resolve failed: {e}"))?,
    );
    if toplevel != ws_root {
        return Err("Workspace must be the Git repository root, not a nested directory.".into());
    }
    let head = run_git_utf8(
        &ws_root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )?;
    let oid = head.trim();
    if !(oid.len() == 40 || oid.len() == 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Git repository HEAD does not resolve to a commit.".into());
    }
    Ok((ws_root, oid.to_string()))
}

fn allocate_sibling_path(ws_root: &Path) -> Result<PathBuf, String> {
    let parent = ws_root
        .parent()
        .ok_or_else(|| "Workspace has no parent directory.".to_string())?;
    if !parent.is_dir() {
        return Err("Workspace parent directory is unavailable.".into());
    }
    for _ in 0..4 {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| format!("Random token failed: {e}"))?;
        let mut hex = String::with_capacity(32);
        bytes.iter().for_each(|b| {
            let _ = write!(&mut hex, "{b:02x}");
        });
        let candidate = parent.join(format!("nabla-task-review-{hex}"));
        let absent =
            matches!(fs::symlink_metadata(&candidate), Err(e) if e.kind() == ErrorKind::NotFound);
        if candidate != ws_root && !candidate.starts_with(ws_root) && absent {
            return Ok(candidate);
        }
    }
    Err("Failed to allocate a unique sibling worktree path.".into())
}

fn create_detached_sparse_worktree(
    ws_root: &Path,
    dest: &Path,
    oid: &str,
) -> Result<PathBuf, String> {
    let dest_arg = dest
        .to_str()
        .ok_or_else(|| "Worktree path is not valid UTF-8.".to_string())?;
    run_git_bytes(
        ws_root,
        &[
            "worktree",
            "add",
            "--detach",
            "--no-checkout",
            "--",
            dest_arg,
            oid,
        ],
    )?;
    let note = format!(
        "partial worktree left at {} for manual removal",
        dest.display()
    );
    let canon = resolve_real_dir(dest, "Worktree").map_err(|e| format!("{e} ({note})"))?;
    if canon == ws_root || canon.starts_with(ws_root) {
        return Err(format!("Worktree resolved inside workspace ({note})."));
    }
    // Load HEAD into the linked worktree's private index and mark entries
    // skip-worktree so status stays clean without filters or editing main config.
    run_git_bytes(&canon, &["read-tree", oid])
        .map_err(|e| format!("Index load failed ({note}): {e}"))?;
    mark_index_skip_worktree(&canon).map_err(|e| format!("Sparse setup failed ({note}): {e}"))?;
    Ok(canon)
}

fn mark_index_skip_worktree(worktree: &Path) -> Result<(), String> {
    let raw = run_git_bytes(worktree, &["ls-files", "-z"])?;
    let mut filtered = Vec::with_capacity(raw.len());
    for entry in raw
        .split(|&b| b == 0)
        .filter(|e| !e.is_empty() && *e != ARTIFACT_FILENAME.as_bytes())
    {
        filtered.extend_from_slice(entry);
        filtered.push(0);
    }
    if filtered.is_empty() {
        return Ok(());
    }
    let mut child = git_cmd(Some(worktree))
        .args(["update-index", "-z", "--skip-worktree", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch git update-index: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Missing git update-index stdin.".to_string())?;
    let (written, output) = std::thread::scope(|s| {
        let writer = s.spawn(move || {
            let r = stdin.write_all(&filtered);
            drop(stdin);
            r
        });
        let output = child.wait_with_output();
        Ok::<_, String>((
            writer
                .join()
                .map_err(|_| "git update-index writer panicked.".to_string())?,
            output,
        ))
    })?;
    let output = output.map_err(|e| format!("Failed waiting for git update-index: {e}"))?;
    if !output.status.success() {
        return Err(git_failure("update-index", &output));
    }
    written.map_err(|e| format!("Failed feeding git update-index: {e}"))
}

fn write_artifact(worktree: &Path, text: &str) -> Result<String, String> {
    let artifact = worktree.join(ARTIFACT_FILENAME);
    let note = format!("worktree left at {} for manual removal", worktree.display());
    if fs::symlink_metadata(&artifact).is_ok() {
        return Err(format!("Artifact path already exists ({note})."));
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.custom_flags(libc::O_NOFOLLOW);
    let mut file = opts
        .open(&artifact)
        .map_err(|e| format!("Artifact create failed ({note}): {e}"))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("Artifact write failed ({note}): {e}"))?;
    let meta = fs::symlink_metadata(&artifact)
        .map_err(|e| format!("Artifact stat failed ({note}): {e}"))?;
    if !meta.file_type().is_file() {
        return Err(format!("Artifact is not a regular file ({note})."));
    }
    artifact
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| format!("Artifact path is not UTF-8 ({note})."))
}

fn git_cmd(dir: Option<&Path>) -> Command {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_EXTERNAL_DIFF",
        "GIT_EXEC_PATH",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "GIT_EDITOR",
        "GIT_PAGER",
    ] {
        cmd.env_remove(key);
    }
    cmd.stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE);
    if let Some(d) = dir {
        cmd.args([
            "--no-pager",
            "-c",
            &format!("core.hooksPath={NULL_DEVICE}"),
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.symlinks=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "credential.helper=",
            "-C",
        ])
        .arg(d);
    }
    cmd
}

fn run_git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_cmd(Some(dir))
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run git: {e}"))?;
    if !output.status.success() {
        return Err(git_failure(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(output.stdout)
}

fn run_git_utf8(dir: &Path, args: &[&str]) -> Result<String, String> {
    String::from_utf8(run_git_bytes(dir, args)?)
        .map_err(|_| "Git output is not valid UTF-8.".into())
}

fn git_failure(subcmd: &str, output: &Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr);
    let detail = if !err.trim().is_empty() {
        err.trim().to_string()
    } else {
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    if detail.is_empty() {
        format!("git {subcmd} failed ({})", output.status)
    } else {
        format!("git {subcmd} failed: {detail}")
    }
}

fn normalize_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .filter(|r| r.as_bytes().get(1) == Some(&b':'))
    {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).expect("entropy");
            let mut hex = String::with_capacity(16);
            for b in bytes {
                let _ = write!(&mut hex, "{b:02x}");
            }
            let path = std::env::temp_dir().join(format!("nabla-isolated-{label}-{hex}"));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn init_stub_repo(repo: &Path) {
        fs::create_dir_all(repo.join("nested")).expect("create repo dirs");
        run_git_bytes(repo, &["init"]).expect("git init");
        fs::write(repo.join("README.md"), "# Stub\n").expect("write readme");
        fs::write(repo.join("nested").join("note.txt"), "nested\n").expect("write nested");
        fs::write(repo.join(".gitattributes"), "* filter=hostile\n").expect("write gitattributes");
        run_git_bytes(
            repo,
            &["add", "README.md", "nested/note.txt", ".gitattributes"],
        )
        .expect("git add");
        run_git_bytes(
            repo,
            &[
                "-c",
                "user.name=NablaTest",
                "-c",
                "user.email=test@invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "initial stub commit",
            ],
        )
        .expect("git commit");
        // Configure a hostile smudge filter and post-checkout hook after commit
        // to prove export never runs repo-configured checkout filters or hooks.
        run_git_bytes(
            repo,
            &[
                "config",
                "filter.hostile.smudge",
                "nonexistent-hostile-filter-cmd",
            ],
        )
        .expect("set hostile smudge");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let hook = repo.join(".git").join("hooks").join("post-checkout");
            fs::write(&hook, "#!/bin/sh\nexit 1\n").expect("write hook");
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod hook");
        }
    }

    #[test]
    fn rejects_non_git_and_nested_directories() {
        let base = TempDir::new("nongit");
        let plain = base.path().join("plain");
        fs::create_dir_all(&plain).expect("create plain dir");
        assert!(export(&plain, "run_1", "# Report\n").is_err());

        let repo = base.path().join("repo");
        init_stub_repo(&repo);
        assert!(export(&repo.join("nested"), "run_1", "# Report\n").is_err());
    }

    #[test]
    fn rejects_traversal_and_invalid_payloads() {
        let base = TempDir::new("traversal");
        let repo = base.path().join("repo");
        init_stub_repo(&repo);

        for bad_id in ["", "..", "../escape", "a/b", "a\\b", "-flag", "run id"] {
            assert!(
                export(&repo, bad_id, "# Ok\n").is_err(),
                "expected rejection for {bad_id:?}"
            );
        }
        assert!(export(&repo.join("nested").join(".."), "run_1", "# Ok\n").is_err());
        assert!(export(&repo, "run_1", "").is_err());
        assert!(export(&repo, "run_1", "   \n\t").is_err());
        let oversized = "a".repeat(MAX_EXPORT_BYTES + 1);
        assert!(export(&repo, "run_1", &oversized).is_err());
    }

    #[test]
    fn exports_to_detached_sparse_sibling_without_altering_main_repo() {
        let base = TempDir::new("stub");
        let repo = base.path().join("repo");
        init_stub_repo(&repo);

        let dirty = repo.join("untracked-local.txt");
        fs::write(&dirty, "keep untouched").expect("write dirty");
        let orig_head = run_git_bytes(&repo, &["rev-parse", "HEAD"]).expect("orig head");
        let orig_branches = run_git_bytes(&repo, &["branch", "--list"]).expect("orig branches");
        let orig_config = fs::read(repo.join(".git").join("config")).expect("orig config");

        let body = "# Run summary\n\nAll checks pending.\n";
        let artifact_str = export(&repo, "run_2026_01", body).expect("export succeeds");
        let artifact = PathBuf::from(&artifact_str);
        assert!(artifact.is_absolute());
        assert_eq!(
            artifact.file_name().and_then(|n| n.to_str()),
            Some(ARTIFACT_FILENAME)
        );
        assert!(
            fs::symlink_metadata(&artifact)
                .expect("stat artifact")
                .file_type()
                .is_file()
        );
        assert_eq!(fs::read_to_string(&artifact).expect("read artifact"), body);

        let wt = artifact.parent().expect("worktree dir");
        let repo_canon = normalize_path(fs::canonicalize(&repo).expect("canon repo"));
        assert_eq!(wt.parent(), repo_canon.parent());
        assert!(!wt.starts_with(&repo_canon));
        assert!(!wt.join("README.md").exists());

        // Detached HEAD, no branch created, and whole tree is NOT shown deleted.
        let sym = git_cmd(Some(wt))
            .args(["symbolic-ref", "-q", "HEAD"])
            .output()
            .expect("symref");
        assert!(!sym.status.success());
        let status = run_git_utf8(wt, &["status", "--porcelain"]).expect("status");
        assert_eq!(status.trim(), format!("?? {ARTIFACT_FILENAME}"));

        // Main repository state and config remain untouched.
        assert_eq!(
            run_git_bytes(&repo, &["rev-parse", "HEAD"]).expect("after head"),
            orig_head
        );
        assert_eq!(
            run_git_bytes(&repo, &["branch", "--list"]).expect("after branches"),
            orig_branches
        );
        assert_eq!(
            fs::read(repo.join(".git").join("config")).expect("after config"),
            orig_config
        );
        assert_eq!(
            fs::read_to_string(&dirty).expect("dirty intact"),
            "keep untouched"
        );
    }
}
