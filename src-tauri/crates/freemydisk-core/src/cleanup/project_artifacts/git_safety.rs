//! Git repository & linked worktree safety inspection, CACHEDIR.TAG verification,
//! and 7-tier safety classification (adapted from devCleanup MIT + poo + voom).

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::Match;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Exact 43-byte standard prefix defined by https://bford.info/cachedir/
pub const CACHEDIR_TAG_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// 7-tier safety classification inspired by `poo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SafetyTier {
    /// Zero-cost rebuildable caches (CACHEDIR.TAG, pure temp caches).
    Junk,
    /// Unused for >= 7 days, git-ignored, zero tracked files.
    Cold,
    /// Unused for >= 24 hours, git-ignored, zero tracked files.
    #[default]
    Idle,
    /// Active within the last 24 hours.
    Warm,
    /// Active lock file (.git/index.lock, .cargo-lock) or modified < 1 hour ago.
    Hot,
    /// Inside a Git repo but not ignored by .gitignore, or ambiguous artifact.
    Review,
    /// Contains git-tracked files or protected path — NEVER auto-selected or deleted.
    Protected,
}

impl SafetyTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            SafetyTier::Junk => "junk",
            SafetyTier::Cold => "cold",
            SafetyTier::Idle => "idle",
            SafetyTier::Warm => "warm",
            SafetyTier::Hot => "hot",
            SafetyTier::Review => "review",
            SafetyTier::Protected => "protected",
        }
    }

    pub fn is_auto_selectable(&self) -> bool {
        matches!(self, SafetyTier::Junk | SafetyTier::Cold)
    }

    pub fn is_blocked(&self) -> bool {
        matches!(self, SafetyTier::Protected)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GitArtifactStatus {
    /// Directory is outside any Git repository.
    #[default]
    NoRepo,
    /// Verified ignored by `.gitignore` / `info/exclude` AND contains 0 tracked files.
    Ignored,
    /// Inside a Git repo, 0 tracked files, but NOT matched by `.gitignore`.
    NotIgnored,
    /// Contains one or more files tracked in `.git/index` — strictly protected.
    Tracked,
}

/// Immutable Git state shared down a directory subtree.
#[derive(Default, Clone)]
pub struct GitRepoState {
    pub in_repo: bool,
    pub is_worktree: bool,
    pub branch: Option<String>,
    pub repo_root: Option<PathBuf>,
    pub git_dir: Option<PathBuf>,
    tracked_files: Arc<Vec<String>>,
    matchers: Vec<Arc<Gitignore>>,
}

impl GitRepoState {
    pub fn root() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Derive state when entering `dir` with its direct `.git` / `.gitignore` markers.
    pub fn enter(
        self: &Arc<Self>,
        dir: &Path,
        has_dot_git: bool,
        has_gitignore: bool,
    ) -> Arc<Self> {
        if !has_dot_git && !has_gitignore {
            return Arc::clone(self);
        }

        let mut next = if has_dot_git {
            let dot_git = dir.join(".git");
            let is_worktree = dot_git.is_file();
            let git_dir = if is_worktree {
                fs::read_to_string(&dot_git)
                    .ok()
                    .and_then(|s| {
                        let line = s.lines().next()?.trim();
                        let p = line.strip_prefix("gitdir:")?.trim();
                        let pb = PathBuf::from(p);
                        Some(if pb.is_absolute() { pb } else { dir.join(pb) })
                    })
                    .unwrap_or(dot_git)
            } else {
                dot_git
            };

            let common_dir = resolve_common_dir(&git_dir);
            let branch = read_head_branch(&git_dir);

            let tracked = git_dir
                .join("index")
                .is_file()
                .then(|| fs::read(git_dir.join("index")).ok())
                .flatten()
                .map(|b| parse_git_index(&b))
                .unwrap_or_default();

            let mut matchers = Vec::new();
            let mut exclude_files = vec![git_dir.join("info").join("exclude")];
            if let Some(ref common) = common_dir {
                let common_exclude = common.join("info").join("exclude");
                if common_exclude != exclude_files[0] {
                    exclude_files.push(common_exclude);
                }
            }
            if let Some(m) = build_gitignore(dir, &exclude_files) {
                matchers.push(m);
            }

            GitRepoState {
                in_repo: true,
                is_worktree,
                branch,
                repo_root: Some(dir.to_path_buf()),
                git_dir: Some(git_dir),
                tracked_files: Arc::new(tracked),
                matchers,
            }
        } else {
            GitRepoState {
                in_repo: self.in_repo,
                is_worktree: self.is_worktree,
                branch: self.branch.clone(),
                repo_root: self.repo_root.clone(),
                git_dir: self.git_dir.clone(),
                tracked_files: Arc::clone(&self.tracked_files),
                matchers: self.matchers.clone(),
            }
        };

        if has_gitignore && next.in_repo {
            if let Some(m) = build_gitignore(dir, &[dir.join(".gitignore")]) {
                next.matchers.push(m);
            }
        }

        Arc::new(next)
    }

    /// Returns true if `.git/index` tracks `dir_path` or any file beneath it.
    pub fn has_tracked_files(&self, dir_path: &Path) -> bool {
        if self.tracked_files.is_empty() {
            return false;
        }
        let Some(ref root) = self.repo_root else {
            return false;
        };
        let Ok(rel) = dir_path.strip_prefix(root) else {
            return false;
        };
        let rel_str = rel
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        let rel_str = rel_str.trim_matches('/');
        if rel_str.is_empty() {
            return !self.tracked_files.is_empty();
        }
        let prefix = format!("{rel_str}/");
        for idx in [
            self.tracked_files
                .partition_point(|p| p.as_str() < prefix.as_str()),
            self.tracked_files.partition_point(|p| p.as_str() < rel_str),
        ] {
            if let Some(item) = self.tracked_files.get(idx) {
                if item == rel_str || item.starts_with(&prefix) {
                    return true;
                }
            }
        }
        false
    }

    /// Evaluates Git safety status for an artifact directory.
    pub fn artifact_status(&self, dir_path: &Path) -> GitArtifactStatus {
        if !self.in_repo {
            return GitArtifactStatus::NoRepo;
        }
        if self.has_tracked_files(dir_path) {
            return GitArtifactStatus::Tracked;
        }
        for m in self.matchers.iter().rev() {
            match m.matched_path_or_any_parents(dir_path, true) {
                Match::Ignore(_) => return GitArtifactStatus::Ignored,
                Match::Whitelist(_) => return GitArtifactStatus::NotIgnored,
                Match::None => {}
            }
        }
        GitArtifactStatus::NotIgnored
    }

    /// Checks whether the repo/worktree currently has an active `.git/index.lock`.
    pub fn has_git_lock(&self) -> bool {
        self.git_dir
            .as_ref()
            .is_some_and(|g| g.join("index.lock").exists())
    }
}

/// Inspects an arbitrary artifact path directly (used as a pre-deletion safety re-check).
pub fn inspect_path_git_status(artifact_path: &Path) -> GitArtifactStatus {
    let mut ancestors = Vec::new();
    let mut cur = artifact_path.parent();
    while let Some(p) = cur {
        ancestors.push(p.to_path_buf());
        if p.join(".git").exists() {
            break;
        }
        cur = p.parent();
    }
    ancestors.reverse();
    let mut state = GitRepoState::root();
    for dir in ancestors {
        let has_git = dir.join(".git").exists();
        let has_ignore = dir.join(".gitignore").is_file();
        state = state.enter(&dir, has_git, has_ignore);
    }
    state.artifact_status(artifact_path)
}

/// Checks if `dir` contains a valid signature-verified `CACHEDIR.TAG` file.
pub fn has_valid_cachedir_tag(dir: &Path) -> bool {
    let tag_path = dir.join("CACHEDIR.TAG");
    let Ok(meta) = fs::symlink_metadata(&tag_path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < CACHEDIR_TAG_SIGNATURE.len() as u64 {
        return false;
    }
    let Ok(mut f) = fs::File::open(&tag_path) else {
        return false;
    };
    let mut buf = [0u8; 43];
    f.read_exact(&mut buf).is_ok() && buf.as_slice() == CACHEDIR_TAG_SIGNATURE
}

/// Checks if an artifact folder or its repository has an active build/git lock.
pub fn has_active_workspace_lock(artifact_path: &Path, git_state: &GitRepoState) -> bool {
    if git_state.has_git_lock() {
        return true;
    }
    // Cargo advisory lock inside target/
    if artifact_path.join(".cargo-lock").exists() {
        // On Windows, attempt non-destructive exclusive open to detect an active cargo process.
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock_path = artifact_path.join(".cargo-lock");
            if fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&lock_path)
                .is_err()
            {
                return true;
            }
        }
    }
    false
}

/// Classifies an artifact into one of the 7 safety tiers.
pub fn classify_safety_tier(
    git_status: GitArtifactStatus,
    has_cachedir_tag: bool,
    has_active_lock: bool,
    seconds_since_modified: u64,
    verified_rebuildable: bool,
    risk: &str,
) -> SafetyTier {
    if git_status == GitArtifactStatus::Tracked {
        return SafetyTier::Protected;
    }
    if has_active_lock || seconds_since_modified < 3600 {
        return SafetyTier::Hot;
    }
    if git_status == GitArtifactStatus::NotIgnored && !has_cachedir_tag {
        return SafetyTier::Review;
    }
    if !verified_rebuildable || risk.eq_ignore_ascii_case("caution") {
        return SafetyTier::Review;
    }
    if has_cachedir_tag && seconds_since_modified >= 3600 {
        return SafetyTier::Junk;
    }
    if seconds_since_modified < 86_400 {
        return SafetyTier::Warm;
    }
    if seconds_since_modified < 7 * 86_400 {
        return SafetyTier::Idle;
    }
    SafetyTier::Cold
}

/// Backs up small `.env*` state files from a worktree root before cleaning its artifacts.
/// Returns the backup directory if any files were saved.
pub fn backup_worktree_env_files(worktree_root: &Path, backup_base: &Path) -> Option<PathBuf> {
    const MAX_ENV_BYTES: u64 = 1024 * 1024; // 1 MiB cap
    let entries = fs::read_dir(worktree_root).ok()?;
    let env_files: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let lower = name.to_ascii_lowercase();
            if lower == ".env" || lower.starts_with(".env.") {
                let p = e.path();
                let meta = fs::symlink_metadata(&p).ok()?;
                if meta.is_file() && meta.len() <= MAX_ENV_BYTES {
                    return Some(p);
                }
            }
            None
        })
        .collect();

    if env_files.is_empty() {
        return None;
    }

    let wt_name = worktree_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("worktree")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dest_dir = backup_base.join(format!("{ts}-{wt_name}"));
    fs::create_dir_all(&dest_dir).ok()?;

    let mut copied = 0usize;
    for src in env_files {
        if let Some(fname) = src.file_name() {
            if fs::copy(&src, dest_dir.join(fname)).is_ok() {
                copied += 1;
            }
        }
    }
    if copied > 0 {
        Some(dest_dir)
    } else {
        None
    }
}

fn resolve_common_dir(git_dir: &Path) -> Option<PathBuf> {
    let commondir_file = git_dir.join("commondir");
    let raw = fs::read_to_string(commondir_file).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let pb = PathBuf::from(trimmed);
    Some(if pb.is_absolute() {
        pb
    } else {
        git_dir.join(pb)
    })
}

fn read_head_branch(git_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let line = raw.lines().next()?.trim();
    if let Some(ref_path) = line.strip_prefix("ref:") {
        let r = ref_path.trim();
        Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string())
    } else if line.len() >= 7 {
        Some(format!("detached@{}", &line[..7]))
    } else {
        None
    }
}

fn build_gitignore(root: &Path, files: &[PathBuf]) -> Option<Arc<Gitignore>> {
    let mut b = GitignoreBuilder::new(root);
    b.case_insensitive(true).ok()?;
    let mut any = false;
    for f in files {
        if f.is_file() {
            let _ = b.add(f);
            any = true;
        }
    }
    if !any {
        return None;
    }
    b.build().ok().map(Arc::new)
}

/// Parses `.git/index` binary format (v2, v3, v4) and returns sorted lowercased repo-relative paths.
pub fn parse_git_index(data: &[u8]) -> Vec<String> {
    if data.len() < 12 || &data[0..4] != b"DIRC" {
        return Vec::new();
    }
    let version = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let entries_count = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if !(2..=4).contains(&version) {
        return Vec::new();
    }

    let mut paths = Vec::with_capacity(entries_count.min(100_000));
    let mut offset = 12usize;
    let mut prev_path = String::new();

    for _ in 0..entries_count {
        if offset + 62 > data.len() {
            break;
        }
        let entry_start = offset;
        let flags = u16::from_be_bytes([data[entry_start + 60], data[entry_start + 61]]);
        let extended = (flags & 0x4000) != 0;
        let header_len = if version == 3 && extended { 64 } else { 62 };
        if entry_start + header_len > data.len() {
            break;
        }

        let mut path_offset = entry_start + header_len;

        if version == 4 {
            let mut prefix_len: usize = 0;
            while path_offset < data.len() {
                let byte = data[path_offset];
                path_offset += 1;
                prefix_len = (prefix_len << 7) | ((byte & 0x7F) as usize);
                if (byte & 0x80) == 0 {
                    break;
                }
                prefix_len += 1;
            }
            let suffix_start = path_offset;
            while path_offset < data.len() && data[path_offset] != 0 {
                path_offset += 1;
            }
            if path_offset >= data.len() {
                break;
            }
            let Ok(suffix) = std::str::from_utf8(&data[suffix_start..path_offset]) else {
                offset = path_offset + 1;
                continue;
            };
            path_offset += 1;

            let mut full_path = String::new();
            if prefix_len <= prev_path.len() {
                full_path.push_str(&prev_path[..prefix_len]);
            }
            full_path.push_str(suffix);
            prev_path = full_path.clone();
            paths.push(full_path.to_ascii_lowercase());
            offset = path_offset;
        } else {
            let name_start = path_offset;
            while path_offset < data.len() && data[path_offset] != 0 {
                path_offset += 1;
            }
            if path_offset >= data.len() {
                break;
            }
            if let Ok(s) = std::str::from_utf8(&data[name_start..path_offset]) {
                paths.push(s.to_ascii_lowercase());
            }
            let raw_len = (path_offset + 1) - entry_start;
            let padded_len = raw_len.div_ceil(8) * 8;
            offset = entry_start + padded_len;
        }
    }

    paths.sort();
    paths.dedup();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn make_index_v2(entries: &[&str]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"DIRC");
        buf.extend_from_slice(&2u32.to_be_bytes());
        buf.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for name in entries {
            let start = buf.len();
            buf.extend_from_slice(&[0u8; 62]);
            buf.extend_from_slice(name.as_bytes());
            buf.push(0);
            let raw = buf.len() - start;
            let pad = raw.div_ceil(8) * 8 - raw;
            buf.extend(std::iter::repeat_n(0u8, pad));
        }
        buf
    }

    #[test]
    fn parses_git_index_and_protects_tracked_dirs() {
        let dir = tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(
            git_dir.join("index"),
            make_index_v2(&["dist/app.js", "src/main.rs"]),
        )
        .unwrap();
        fs::write(
            dir.path().join(".gitignore"),
            "target/\nnode_modules/\ndist/\n",
        )
        .unwrap();

        let state = GitRepoState::root().enter(dir.path(), true, true);
        assert_eq!(state.branch.as_deref(), Some("main"));
        assert!(!state.is_worktree);
        assert_eq!(
            state.artifact_status(&dir.path().join("dist")),
            GitArtifactStatus::Tracked
        );
        assert_eq!(
            state.artifact_status(&dir.path().join("target")),
            GitArtifactStatus::Ignored
        );
        assert_eq!(
            state.artifact_status(&dir.path().join("manual_build")),
            GitArtifactStatus::NotIgnored
        );
    }

    #[test]
    fn resolves_linked_worktree_gitdir_and_commondir() {
        let dir = tempdir().unwrap();
        let common = dir.path().join("main-repo").join(".git");
        let wt_git = common.join("worktrees").join("wt-1");
        let wt_root = dir.path().join("wt-1");
        fs::create_dir_all(common.join("info")).unwrap();
        fs::create_dir_all(&wt_git).unwrap();
        fs::create_dir_all(&wt_root).unwrap();

        fs::write(common.join("info").join("exclude"), "target/\n").unwrap();
        fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        fs::write(wt_git.join("HEAD"), "ref: refs/heads/agent/task-42\n").unwrap();
        fs::write(
            wt_root.join(".git"),
            format!("gitdir: {}\n", wt_git.display()),
        )
        .unwrap();

        let state = GitRepoState::root().enter(&wt_root, true, false);
        assert!(state.is_worktree);
        assert_eq!(state.branch.as_deref(), Some("agent/task-42"));
        assert_eq!(
            state.artifact_status(&wt_root.join("target")),
            GitArtifactStatus::Ignored
        );
    }

    #[test]
    fn validates_cachedir_tag_signature_strictly() {
        let dir = tempdir().unwrap();
        assert!(!has_valid_cachedir_tag(dir.path()));

        fs::write(dir.path().join("CACHEDIR.TAG"), "fake tag").unwrap();
        assert!(!has_valid_cachedir_tag(dir.path()));

        fs::write(
            dir.path().join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n# Created by cargo\n",
        )
        .unwrap();
        assert!(has_valid_cachedir_tag(dir.path()));
    }

    #[test]
    fn classifies_seven_safety_tiers_correctly() {
        assert_eq!(
            classify_safety_tier(
                GitArtifactStatus::Tracked,
                true,
                false,
                999_999,
                true,
                "safe"
            ),
            SafetyTier::Protected
        );
        assert_eq!(
            classify_safety_tier(
                GitArtifactStatus::Ignored,
                false,
                true,
                999_999,
                true,
                "safe"
            ),
            SafetyTier::Hot
        );
        assert_eq!(
            classify_safety_tier(
                GitArtifactStatus::NotIgnored,
                false,
                false,
                999_999,
                true,
                "safe"
            ),
            SafetyTier::Review
        );
        assert_eq!(
            classify_safety_tier(GitArtifactStatus::Ignored, true, false, 7200, true, "safe"),
            SafetyTier::Junk
        );
        assert_eq!(
            classify_safety_tier(
                GitArtifactStatus::Ignored,
                false,
                false,
                10 * 86_400,
                true,
                "safe"
            ),
            SafetyTier::Cold
        );
        assert_eq!(
            classify_safety_tier(
                GitArtifactStatus::Ignored,
                false,
                false,
                2 * 86_400,
                true,
                "safe"
            ),
            SafetyTier::Idle
        );
        assert_eq!(
            classify_safety_tier(
                GitArtifactStatus::Ignored,
                false,
                false,
                4 * 3600,
                true,
                "safe"
            ),
            SafetyTier::Warm
        );
    }

    #[test]
    fn backs_up_worktree_env_files() {
        let dir = tempdir().unwrap();
        let wt = dir.path().join("wt-alpha");
        let backups = dir.path().join("backups");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".env"), "API_KEY=local\n").unwrap();
        fs::write(wt.join(".env.local"), "DEBUG=1\n").unwrap();

        let saved = backup_worktree_env_files(&wt, &backups).expect("backup created");
        assert!(saved.join(".env").is_file());
        assert!(saved.join(".env.local").is_file());
    }
}
