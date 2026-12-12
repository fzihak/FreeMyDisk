use crate::cleanup::project_artifacts::detector::ProjectDetector;
use crate::cleanup::project_artifacts::models::{ProjectArtifact, ProjectMatch};
use crate::cleanup::protected_paths::ProtectedPathRegistry;
use crate::shared::errors::CoreError;
use crate::shared::progress::CancellationToken;
use crate::storage::discovery::run_with_ticks;
use parking_lot::{Condvar, Mutex};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_CRAWL_DEPTH: usize = 6;

/// Live progress snapshot emitted while [`ProjectCrawler::crawl_with_progress`] runs.
#[derive(Debug, Clone)]
pub struct ProjectCrawlProgress {
    pub dirs_scanned: u64,
    pub items_scanned: u64,
    pub projects_found: usize,
    pub bytes_found: u64,
    pub completed_units: usize,
    pub total_units: usize,
    pub current_path: PathBuf,
}

fn normalize_crawl_path(path: &Path) -> String {
    let mut upper = path
        .to_string_lossy()
        .replace('/', r"\")
        .to_ascii_uppercase();
    if let Some(stripped) = upper.strip_prefix(r"\\?\") {
        upper = stripped.to_string();
    }
    upper.trim_end_matches('\\').to_string()
}

fn cached_system_critical_paths() -> &'static [String] {
    static CRITICAL: OnceLock<Vec<String>> = OnceLock::new();
    CRITICAL.get_or_init(|| {
        let mut paths: Vec<String> = ProtectedPathRegistry::system_critical_paths()
            .into_iter()
            .map(|p| normalize_crawl_path(&p))
            .filter(|s| !s.is_empty())
            .collect();
        paths.sort();
        paths.dedup();
        paths
    })
}

fn is_skipped_dir_name(name: &str) -> bool {
    if name.starts_with('$') {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".git"
            | ".svn"
            | ".hg"
            | "system volume information"
            | "windowsapps"
            | "appdata"
            | "msocache"
            | "perflogs"
            | "recovery"
            | "config.msi"
            | ".pnpm-store"
            | "pnpm-store"
            | ".npm-cache"
            | ".cargo"
            | ".rustup"
            | "node_modules"
            | "__pycache__"
            | "venv"
            | ".venv"
            | ".gradle"
            | ".next"
            | ".nuxt"
            | ".turbo"
            | ".svelte-kit"
            | ".parcel-cache"
            | ".vite"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".tox"
            | ".nox"
            | ".terraform"
            | ".dart_tool"
            | ".angular"
            | ".nx"
            | "uv_cache"
            | "pip-cache"
            | "playwright-report"
            | ".playwright"
            | "pods"
            | "deriveddata"
            | "site-packages"
            | "dist-packages"
    )
}

/// Returns true only for OS/system/cache directories that should never be crawled
/// as containers for nested developer projects. Unlike `ProtectedPathRegistry::is_protected_lexical`
/// (which protects drive roots like `D:\` and user containers like `Documents`/`Desktop`
/// from *deletion*), this allows descending into drive roots and user project folders while
/// keeping `C:\Windows`, `Program Files`, `ProgramData`, `AppData`, and NTFS junctions off-limits.
fn should_skip_crawl_dir(dir: &Path, is_root: bool, check_reparse: bool) -> bool {
    if !is_root && check_reparse && ProtectedPathRegistry::is_reparse_point(dir) {
        return true;
    }

    if !is_root {
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            if is_skipped_dir_name(name) {
                return true;
            }
        }
    }

    let norm = normalize_crawl_path(dir);
    for crit_norm in cached_system_critical_paths() {
        if norm == *crit_norm
            || (norm.len() > crit_norm.len()
                && norm.starts_with(crit_norm.as_str())
                && norm.as_bytes()[crit_norm.len()] == b'\\')
        {
            return true;
        }
    }

    false
}

struct CrawlTask {
    dir: PathBuf,
    depth: usize,
    unit_id: usize,
}

struct SharedCrawlQueue {
    stack: Vec<CrawlTask>,
    active_workers: usize,
    done: bool,
}

struct CrawlSharedState {
    dirs_scanned: AtomicU64,
    items_scanned: AtomicU64,
    projects_found: AtomicUsize,
    bytes_found: AtomicU64,
    completed_units: AtomicUsize,
    total_units: usize,
    unit_pending: Vec<AtomicUsize>,
    current_path: Mutex<PathBuf>,
    results: Mutex<Vec<ProjectMatch>>,
    #[cfg(target_os = "windows")]
    large_fetch: AtomicBool,
}

impl CrawlSharedState {
    fn new(total_units: usize) -> Self {
        let mut unit_pending = Vec::with_capacity(total_units);
        for _ in 0..total_units {
            unit_pending.push(AtomicUsize::new(1));
        }
        Self {
            dirs_scanned: AtomicU64::new(0),
            items_scanned: AtomicU64::new(0),
            projects_found: AtomicUsize::new(0),
            bytes_found: AtomicU64::new(0),
            completed_units: AtomicUsize::new(0),
            total_units,
            unit_pending,
            current_path: Mutex::new(PathBuf::new()),
            results: Mutex::new(Vec::new()),
            #[cfg(target_os = "windows")]
            large_fetch: AtomicBool::new(true),
        }
    }

    fn snapshot(&self) -> ProjectCrawlProgress {
        ProjectCrawlProgress {
            dirs_scanned: self.dirs_scanned.load(Ordering::Relaxed),
            items_scanned: self.items_scanned.load(Ordering::Relaxed),
            projects_found: self.projects_found.load(Ordering::Relaxed),
            bytes_found: self.bytes_found.load(Ordering::Relaxed),
            completed_units: self.completed_units.load(Ordering::Relaxed),
            total_units: self.total_units,
            current_path: self.current_path.lock().clone(),
        }
    }

    fn record_path(&self, path: &Path) {
        if let Some(mut cur) = self.current_path.try_lock() {
            cur.clone_from(&path.to_path_buf());
        }
    }
}

pub struct ProjectCrawler;

impl ProjectCrawler {
    /// Recursively crawls the provided root paths to discover developer projects and their build artifacts.
    pub fn crawl(
        roots: &[PathBuf],
        min_artifact_size: u64,
        cancel: &CancellationToken,
    ) -> Result<Vec<ProjectMatch>, CoreError> {
        Self::crawl_with_progress(roots, min_artifact_size, cancel, |_| {})
    }

    /// Parallel bounded-RAM work-stealing crawl with live 150 ms progress reporting.
    pub fn crawl_with_progress<F>(
        roots: &[PathBuf],
        min_artifact_size: u64,
        cancel: &CancellationToken,
        mut on_progress: F,
    ) -> Result<Vec<ProjectMatch>, CoreError>
    where
        F: FnMut(ProjectCrawlProgress),
    {
        let mut seed_dirs: Vec<(PathBuf, usize)> = Vec::new();
        #[cfg(target_os = "windows")]
        let init_large_fetch = AtomicBool::new(true);

        for root in roots {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }
            if !root.exists() {
                continue;
            }
            // If the root itself is a project folder, crawl it directly.
            if root.parent().is_some()
                && (root.join("package.json").exists()
                    || root.join("Cargo.toml").exists()
                    || root.join("pyproject.toml").exists())
            {
                seed_dirs.push((root.clone(), 0));
                continue;
            }

            #[cfg(target_os = "windows")]
            {
                let listing = crate::shared::paths::to_extended_path(root);
                let _ = freemydisk_platform::windows::win32_fast_scan::win32_list_dir(
                    &listing,
                    &init_large_fetch,
                    |entry| {
                        if !entry.is_dir || entry.is_link() || entry.is_reparse {
                            return;
                        }
                        let p = root.join(&entry.name);
                        if !should_skip_crawl_dir(&p, false, false) {
                            seed_dirs.push((p, 1));
                        }
                    },
                );
            }

            #[cfg(not(target_os = "windows"))]
            if let Ok(rd) = fs::read_dir(root) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if entry.file_type().is_ok_and(|ft| ft.is_dir())
                        && !should_skip_crawl_dir(&p, false, true)
                    {
                        seed_dirs.push((p, 1));
                    }
                }
            }
        }

        if seed_dirs.is_empty() {
            return Ok(Vec::new());
        }

        let total_units = seed_dirs.len();
        let shared = Arc::new(CrawlSharedState::new(total_units));

        // Reverse so pop() processes directories in natural order.
        let initial_tasks: Vec<CrawlTask> = seed_dirs
            .into_iter()
            .enumerate()
            .rev()
            .map(|(unit_id, (dir, depth))| CrawlTask {
                dir,
                depth,
                unit_id,
            })
            .collect();

        let shared_for_work = Arc::clone(&shared);
        let shared_for_ticks = Arc::clone(&shared);

        let crawl_res: Result<(), CoreError> = run_with_ticks(
            || {
                let worker_count = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .clamp(2, 6);

                let queue = Mutex::new(SharedCrawlQueue {
                    stack: initial_tasks,
                    active_workers: 0,
                    done: false,
                });
                let wake = Condvar::new();
                let idle_workers = AtomicUsize::new(0);

                std::thread::scope(|scope| {
                    for _ in 0..worker_count {
                        let shared = Arc::clone(&shared_for_work);
                        let queue = &queue;
                        let wake = &wake;
                        let idle_workers = &idle_workers;
                        scope.spawn(move || {
                            let mut local_stack: Vec<CrawlTask> = Vec::with_capacity(64);
                            let mut children: Vec<CrawlTask> = Vec::with_capacity(64);

                            loop {
                                if cancel.is_cancelled() {
                                    let mut q = queue.lock();
                                    q.done = true;
                                    q.stack.clear();
                                    wake.notify_all();
                                    return;
                                }

                                let task = if let Some(t) = local_stack.pop() {
                                    t
                                } else {
                                    let mut q = queue.lock();
                                    idle_workers.fetch_add(1, Ordering::Relaxed);
                                    loop {
                                        if cancel.is_cancelled() || q.done {
                                            idle_workers.fetch_sub(1, Ordering::Relaxed);
                                            q.done = true;
                                            wake.notify_all();
                                            return;
                                        }
                                        if let Some(t) = q.stack.pop() {
                                            idle_workers.fetch_sub(1, Ordering::Relaxed);
                                            q.active_workers += 1;
                                            break t;
                                        }
                                        if q.active_workers == 0 {
                                            idle_workers.fetch_sub(1, Ordering::Relaxed);
                                            q.done = true;
                                            wake.notify_all();
                                            return;
                                        }
                                        wake.wait(&mut q);
                                    }
                                };

                                children.clear();
                                let unit_id = task.unit_id;
                                let step_ok = Self::process_directory(
                                    &task,
                                    min_artifact_size,
                                    cancel,
                                    &shared,
                                    &mut children,
                                )
                                .is_ok();

                                if !step_ok || cancel.is_cancelled() {
                                    let mut q = queue.lock();
                                    q.done = true;
                                    q.stack.clear();
                                    wake.notify_all();
                                    return;
                                }

                                if !children.is_empty() {
                                    shared.unit_pending[unit_id]
                                        .fetch_add(children.len(), Ordering::AcqRel);

                                    if idle_workers.load(Ordering::Relaxed) > 0 {
                                        let mut q = queue.lock();
                                        if q.stack.len() < 48 {
                                            let share_n = (children.len() / 2).clamp(1, 16);
                                            let split_at = children.len().saturating_sub(share_n);
                                            q.stack.extend(children.drain(split_at..));
                                            wake.notify_all();
                                        }
                                    }
                                    local_stack.append(&mut children);
                                }

                                if shared.unit_pending[unit_id].fetch_sub(1, Ordering::AcqRel) == 1
                                {
                                    shared.completed_units.fetch_add(1, Ordering::Relaxed);
                                }

                                if local_stack.is_empty() {
                                    let mut q = queue.lock();
                                    q.active_workers = q.active_workers.saturating_sub(1);
                                    if q.active_workers == 0 && q.stack.is_empty() {
                                        q.done = true;
                                        wake.notify_all();
                                    }
                                }
                            }
                        });
                    }
                });

                if cancel.is_cancelled() {
                    Err(CoreError::Cancelled)
                } else {
                    Ok(())
                }
            },
            || {
                on_progress(shared_for_ticks.snapshot());
            },
        );

        crawl_res?;
        on_progress(shared.snapshot());

        let matches = std::mem::take(&mut *shared.results.lock());
        Ok(matches)
    }

    fn process_directory(
        task: &CrawlTask,
        min_artifact_size: u64,
        cancel: &CancellationToken,
        shared: &CrawlSharedState,
        out_children: &mut Vec<CrawlTask>,
    ) -> Result<(), CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let dir = &task.dir;
        let depth = task.depth;
        if depth > MAX_CRAWL_DEPTH {
            return Ok(());
        }

        shared.dirs_scanned.fetch_add(1, Ordering::Relaxed);
        shared.record_path(dir);

        let mut file_names = Vec::new();
        let mut subdir_names = Vec::new();
        let mut subdirs_to_recurse = Vec::new();

        #[cfg(target_os = "windows")]
        {
            let listing = crate::shared::paths::to_extended_path(dir);
            let res = freemydisk_platform::windows::win32_fast_scan::win32_list_dir(
                &listing,
                &shared.large_fetch,
                |entry| {
                    let Some(name) = entry.name.to_str() else {
                        return;
                    };
                    if entry.is_dir {
                        if !entry.is_link() && !entry.is_reparse {
                            let name_owned = name.to_string();
                            let path = dir.join(&name_owned);
                            subdir_names.push(name_owned);
                            subdirs_to_recurse.push(path);
                        }
                    } else {
                        file_names.push(name.to_string());
                    }
                },
            );
            if res.is_err() {
                return Ok(());
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            let entries = match fs::read_dir(dir) {
                Ok(iter) => iter,
                Err(_) => return Ok(()),
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_dir() {
                    subdir_names.push(name);
                    subdirs_to_recurse.push(path);
                } else if file_type.is_file() {
                    file_names.push(name);
                }
            }
        }

        // Check if this directory is a project root
        if let Some(rule) = ProjectDetector::detect_project(dir, &file_names, &subdir_names) {
            let project_name = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&rule.project.name)
                .to_string();

            let mut found_artifacts = Vec::new();
            let mut total_reclaimable = 0u64;
            let mut most_recent_mtime = 0u64;

            for art_rule in &rule.artifacts {
                let rel = &art_rule.relative_path;
                if !rel.contains('/') && !rel.contains('\\') {
                    let present = subdir_names.iter().any(|s| s.eq_ignore_ascii_case(rel))
                        || file_names.iter().any(|f| f.eq_ignore_ascii_case(rel));
                    if !present {
                        continue;
                    }
                } else if let Some((first_seg, _)) = rel.split_once(['/', '\\']) {
                    if !subdir_names
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(first_seg))
                    {
                        continue;
                    }
                }

                let art_path = dir.join(rel);
                if !art_path.exists() {
                    continue;
                }

                let (size, count, latest_mtime) = Self::measure_path(&art_path, cancel, shared)?;
                if size >= min_artifact_size {
                    let now_secs = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let staleness_days = if latest_mtime > 0 && now_secs > latest_mtime {
                        ((now_secs - latest_mtime) / 86400) as u32
                    } else {
                        0
                    };

                    if latest_mtime > most_recent_mtime {
                        most_recent_mtime = latest_mtime;
                    }

                    total_reclaimable += size;
                    found_artifacts.push(ProjectArtifact {
                        path: art_path,
                        relative_path: art_rule.relative_path.clone(),
                        category: art_rule.category.clone(),
                        size_bytes: size,
                        item_count: count,
                        risk: art_rule.risk.clone(),
                        verified_rebuildable: art_rule.verified_rebuildable,
                        rebuild_command: art_rule.rebuild_command.clone(),
                        staleness_days,
                        selected: art_rule.verified_rebuildable && art_rule.risk == "safe",
                    });
                }
            }

            if !found_artifacts.is_empty() {
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let last_modified_days_ago =
                    if most_recent_mtime > 0 && now_secs > most_recent_mtime {
                        ((now_secs - most_recent_mtime) / 86400) as u32
                    } else {
                        0
                    };

                shared.projects_found.fetch_add(1, Ordering::Relaxed);
                shared
                    .bytes_found
                    .fetch_add(total_reclaimable, Ordering::Relaxed);
                shared.results.lock().push(ProjectMatch {
                    project_root: dir.to_path_buf(),
                    project_type: rule.project.id.clone(),
                    project_name,
                    artifacts: found_artifacts,
                    total_reclaimable_bytes: total_reclaimable,
                    last_modified_days_ago,
                });
            }

            if depth < MAX_CRAWL_DEPTH {
                let artifact_set: HashSet<String> = rule
                    .artifacts
                    .iter()
                    .map(|a| a.relative_path.to_ascii_lowercase())
                    .collect();

                for subdir in subdirs_to_recurse {
                    let name = subdir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();

                    if !artifact_set.contains(&name)
                        && !should_skip_crawl_dir(&subdir, false, false)
                    {
                        out_children.push(CrawlTask {
                            dir: subdir,
                            depth: depth + 1,
                            unit_id: task.unit_id,
                        });
                    }
                }
            }
        } else if depth < MAX_CRAWL_DEPTH {
            for subdir in subdirs_to_recurse {
                if !should_skip_crawl_dir(&subdir, false, false) {
                    out_children.push(CrawlTask {
                        dir: subdir,
                        depth: depth + 1,
                        unit_id: task.unit_id,
                    });
                }
            }
        }

        Ok(())
    }

    /// Fast iterative size, count and modification timestamp evaluator for an artifact directory or file.
    fn measure_path(
        path: &Path,
        cancel: &CancellationToken,
        shared: &CrawlSharedState,
    ) -> Result<(u64, usize, u64), CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(_) => return Ok((0, 0, 0)),
        };

        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        if meta.is_file() {
            shared.items_scanned.fetch_add(1, Ordering::Relaxed);
            return Ok((meta.len(), 1, mtime));
        }

        if Self::is_link_or_cloud_placeholder(&meta) {
            return Ok((0, 0, mtime));
        }

        let mut total_size = 0u64;
        let mut total_count = 0usize;
        let mut max_mtime = mtime;

        let mut stack = vec![path.to_path_buf()];

        while let Some(current) = stack.pop() {
            if cancel.is_cancelled() {
                return Err(CoreError::Cancelled);
            }

            let mut dir_items = 0u64;

            #[cfg(target_os = "windows")]
            {
                let listing = crate::shared::paths::to_extended_path(&current);
                let _ = freemydisk_platform::windows::win32_fast_scan::win32_list_dir(
                    &listing,
                    &shared.large_fetch,
                    |entry| {
                        if entry.is_link()
                            || (entry.is_dir && entry.is_reparse)
                            || entry.is_cloud_placeholder()
                        {
                            return;
                        }
                        let entry_mtime = entry.modified_unix_nanos() / 1_000_000_000;
                        if entry_mtime > max_mtime {
                            max_mtime = entry_mtime;
                        }
                        if entry.is_dir {
                            stack.push(current.join(&entry.name));
                        } else {
                            total_size += entry.size_bytes;
                            total_count += 1;
                            dir_items += 1;
                        }
                    },
                );
            }

            #[cfg(not(target_os = "windows"))]
            if let Ok(entries) = fs::read_dir(&current) {
                for entry in entries.flatten() {
                    let m = match entry.metadata() {
                        Ok(meta) => meta,
                        Err(_) => continue,
                    };

                    if Self::is_link_or_cloud_placeholder(&m) {
                        continue;
                    }

                    let entry_mtime = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);

                    if entry_mtime > max_mtime {
                        max_mtime = entry_mtime;
                    }

                    if m.is_dir() {
                        stack.push(entry.path());
                    } else {
                        total_size += m.len();
                        total_count += 1;
                        dir_items += 1;
                    }
                }
            }

            if dir_items > 0 {
                shared.items_scanned.fetch_add(dir_items, Ordering::Relaxed);
            }
        }

        Ok((total_size, total_count, max_mtime))
    }

    fn is_link_or_cloud_placeholder(meta: &fs::Metadata) -> bool {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
            const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
            const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
            const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
            let attrs = meta.file_attributes();
            (attrs
                & (FILE_ATTRIBUTE_REPARSE_POINT
                    | FILE_ATTRIBUTE_OFFLINE
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN
                    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
                != 0
        }
        #[cfg(not(target_os = "windows"))]
        {
            meta.file_type().is_symlink()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crawler_allows_secondary_drive_roots_but_blocks_windows_system_dirs() {
        assert!(!should_skip_crawl_dir(Path::new(r"D:\"), true, false));
        assert!(!should_skip_crawl_dir(Path::new(r"G:\"), true, false));
        assert!(should_skip_crawl_dir(
            Path::new(r"C:\Windows"),
            false,
            false
        ));
        assert!(should_skip_crawl_dir(
            Path::new(r"C:\Program Files"),
            false,
            false
        ));
        assert!(should_skip_crawl_dir(
            Path::new(r"G:\$RECYCLE.BIN"),
            false,
            false
        ));
        assert!(should_skip_crawl_dir(
            Path::new(r"G:\System Volume Information"),
            false,
            false
        ));
    }

    #[test]
    fn crawl_with_progress_reports_units_and_finds_project_artifacts() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("demo-rust");
        let target = proj.join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(proj.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(target.join("artifact.bin"), vec![42u8; 4096]).unwrap();

        let cancel = CancellationToken::new();
        let mut ticks = Vec::new();
        let matches =
            ProjectCrawler::crawl_with_progress(&[tmp.path().to_path_buf()], 1024, &cancel, |p| {
                ticks.push(p)
            })
            .unwrap();

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].project_name, "demo-rust");
        assert_eq!(matches[0].artifacts.len(), 1);
        assert!(matches[0].total_reclaimable_bytes >= 4096);
        assert!(!ticks.is_empty());
        let last = ticks.last().unwrap();
        assert_eq!(last.completed_units, last.total_units);
        assert!(last.dirs_scanned >= 1);
    }
}
