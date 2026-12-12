use crate::cleanup::protected_paths::ProtectedPathRegistry;
use crate::shared::errors::CoreError;
use crate::shared::progress::CancellationToken;
use freemydisk_platform::traits::PlatformFilesystem;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub type StorageVolume = freemydisk_platform::traits::StorageVolumeInfo;

#[derive(Debug, Clone)]
pub struct StorageScanProgress {
    pub current_path: PathBuf,
    pub items_scanned: u64,
    pub bytes_found: u64,
    pub completed_roots: u64,
    pub total_roots: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageTreeNode {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub is_dir: bool,
    #[serde(default)]
    pub is_system_protected: bool,
    pub children: Vec<StorageTreeNode>,
}

struct DirChild {
    path: PathBuf,
    name: String,
    size_bytes: u64,
    is_dir: bool,
    is_link: bool,
}

struct ScanProgressTracker<'a, F: Fn(StorageScanProgress) + Sync> {
    items_scanned: AtomicU64,
    bytes_found: AtomicU64,
    completed_roots: AtomicU64,
    total_roots: AtomicU64,
    large_fetch: AtomicBool,
    last_emit: Mutex<Instant>,
    on_progress: &'a F,
}

impl<'a, F: Fn(StorageScanProgress) + Sync> ScanProgressTracker<'a, F> {
    fn new(on_progress: &'a F) -> Self {
        Self {
            items_scanned: AtomicU64::new(0),
            bytes_found: AtomicU64::new(0),
            completed_roots: AtomicU64::new(0),
            total_roots: AtomicU64::new(1),
            large_fetch: AtomicBool::new(true),
            last_emit: Mutex::new(
                Instant::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or_else(Instant::now),
            ),
            on_progress,
        }
    }

    fn record_batch(&self, items: u64, bytes: u64, current_path: &Path) {
        if items > 0 {
            self.items_scanned.fetch_add(items, Ordering::Relaxed);
        }
        if bytes > 0 {
            self.bytes_found.fetch_add(bytes, Ordering::Relaxed);
        }
        self.maybe_emit(current_path, false);
    }

    fn maybe_emit(&self, current_path: &Path, force: bool) {
        let should_emit = if let Ok(mut last) = self.last_emit.try_lock() {
            if force || last.elapsed() >= Duration::from_millis(150) {
                *last = Instant::now();
                true
            } else {
                false
            }
        } else {
            false
        };
        if should_emit {
            (self.on_progress)(StorageScanProgress {
                current_path: current_path.to_path_buf(),
                items_scanned: self.items_scanned.load(Ordering::Relaxed),
                bytes_found: self.bytes_found.load(Ordering::Relaxed),
                completed_roots: self.completed_roots.load(Ordering::Relaxed),
                total_roots: self.total_roots.load(Ordering::Relaxed),
            });
        }
    }
}

#[cfg(target_os = "windows")]
fn list_dir_fast(dir: &Path, large_fetch: &AtomicBool) -> std::io::Result<Vec<DirChild>> {
    use freemydisk_platform::windows::win32_fast_scan::win32_list_dir;

    let listing = crate::shared::paths::to_extended_path(dir);
    let mut out = Vec::new();
    win32_list_dir(&listing, large_fetch, |entry| {
        let is_link = entry.is_link() || (entry.is_dir && entry.is_reparse);
        let size_bytes = if entry.is_dir || is_link || entry.is_cloud_placeholder() {
            0
        } else {
            entry.size_bytes
        };
        let path = dir.join(&entry.name);
        let name = entry.name.to_string_lossy().into_owned();
        out.push(DirChild {
            path,
            name,
            size_bytes,
            is_dir: entry.is_dir,
            is_link,
        });
    })?;
    Ok(out)
}

#[cfg(not(target_os = "windows"))]
fn list_dir_fast(dir: &Path, _large_fetch: &AtomicBool) -> std::io::Result<Vec<DirChild>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let is_link = meta.file_type().is_symlink();
        let is_dir = !is_link && meta.is_dir();
        let size_bytes = if is_dir || is_link { 0 } else { meta.len() };
        out.push(DirChild {
            path,
            name,
            size_bytes,
            is_dir,
            is_link,
        });
    }
    Ok(out)
}

pub struct StorageAnalyzer;

impl StorageAnalyzer {
    /// Enumerate all mounted storage volumes on the system via platform abstraction.
    pub fn list_volumes(platform: &dyn PlatformFilesystem) -> Vec<StorageVolume> {
        platform.list_volumes().unwrap_or_default()
    }

    /// Scans a directory hierarchically up to `max_depth` to build a storage tree.
    pub fn scan_directory(
        root: &Path,
        max_depth: usize,
        platform: &dyn PlatformFilesystem,
        cancel: &CancellationToken,
    ) -> Result<StorageTreeNode, CoreError> {
        Self::scan_directory_with_progress(root, max_depth, platform, cancel, |_| {})
    }

    /// Scans a directory hierarchically up to `max_depth`, streaming live progress updates.
    pub fn scan_directory_with_progress<F>(
        root: &Path,
        max_depth: usize,
        platform: &dyn PlatformFilesystem,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<StorageTreeNode, CoreError>
    where
        F: Fn(StorageScanProgress) + Sync,
    {
        let tracker = ScanProgressTracker::new(&on_progress);
        let seen_identities = HashSet::new();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 6);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("fmd-tree-{}", i))
            .build()
            .map_err(|e| CoreError::Io {
                path: root.to_path_buf(),
                source: std::io::Error::other(e.to_string()),
            })?;
        pool.install(|| {
            Self::scan_recursive(
                root,
                0,
                max_depth,
                platform,
                &seen_identities,
                cancel,
                &tracker,
            )
        })
    }

    fn scan_recursive<F: Fn(StorageScanProgress) + Sync>(
        path: &Path,
        current_depth: usize,
        max_depth: usize,
        platform: &dyn PlatformFilesystem,
        seen_identities: &HashSet<(u64, u64)>,
        cancel: &CancellationToken,
        tracker: &ScanProgressTracker<'_, F>,
    ) -> Result<StorageTreeNode, CoreError> {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());

        let is_system_protected = ProtectedPathRegistry::is_protected_lexical(path);

        if current_depth == 0 {
            let meta = match std::fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(_) => {
                    return Ok(StorageTreeNode {
                        path: path.to_path_buf(),
                        name,
                        size_bytes: 0,
                        file_count: 0,
                        dir_count: 0,
                        is_dir: false,
                        is_system_protected,
                        children: Vec::new(),
                    });
                }
            };

            if !meta.is_dir() {
                let size = meta.len();
                return Ok(StorageTreeNode {
                    path: path.to_path_buf(),
                    name,
                    size_bytes: size,
                    file_count: 1,
                    dir_count: 0,
                    is_dir: false,
                    is_system_protected,
                    children: Vec::new(),
                });
            }
        }

        // Only check hardware identity cycle at depth 0/1 to avoid opening a kernel handle
        // on every deep directory; links and junctions are already excluded at entry level.
        let mut local_seen = seen_identities.clone();
        if current_depth <= 1 {
            if let Ok(id) = platform.get_file_identity(path) {
                if !local_seen.insert((id.device_id, id.file_index)) {
                    return Ok(StorageTreeNode {
                        path: path.to_path_buf(),
                        name,
                        size_bytes: 0,
                        file_count: 0,
                        dir_count: 0,
                        is_dir: true,
                        is_system_protected,
                        children: Vec::new(),
                    });
                }
            }
        }

        let mut children = Vec::new();
        let mut total_size = 0u64;
        let mut file_count = 0u64;
        let mut dir_count = 0u64;

        if let Ok(entry_list) = list_dir_fast(path, &tracker.large_fetch) {
            if current_depth == 0 {
                let top_dirs = entry_list.iter().filter(|e| e.is_dir && !e.is_link).count() as u64;
                tracker
                    .total_roots
                    .store(top_dirs.max(1), Ordering::Relaxed);
                tracker.maybe_emit(path, true);
            }

            // Parallelize top two levels so drives with few top-level folders
            // still utilize multiple cores across large subdirectories.
            if current_depth <= 1 && entry_list.len() > 1 {
                let results: Result<Vec<StorageTreeNode>, CoreError> = entry_list
                    .into_par_iter()
                    .map(|entry| {
                        if cancel.is_cancelled() {
                            return Err(CoreError::Cancelled);
                        }
                        let node = Self::process_child(
                            entry,
                            current_depth,
                            max_depth,
                            platform,
                            &local_seen,
                            cancel,
                            tracker,
                        )?;
                        if current_depth == 0 && node.is_dir {
                            tracker.completed_roots.fetch_add(1, Ordering::Relaxed);
                            tracker.maybe_emit(&node.path, true);
                        }
                        Ok(node)
                    })
                    .collect();

                for node in results? {
                    total_size += node.size_bytes;
                    file_count += node.file_count;
                    dir_count += node.dir_count;
                    if node.is_dir {
                        dir_count += 1;
                    }
                    children.push(node);
                }
            } else {
                for entry in entry_list {
                    if cancel.is_cancelled() {
                        return Err(CoreError::Cancelled);
                    }
                    let node = Self::process_child(
                        entry,
                        current_depth,
                        max_depth,
                        platform,
                        &local_seen,
                        cancel,
                        tracker,
                    )?;
                    total_size += node.size_bytes;
                    file_count += node.file_count;
                    dir_count += node.dir_count;
                    if node.is_dir {
                        dir_count += 1;
                    }
                    if current_depth < max_depth || node.is_dir {
                        children.push(node);
                    }
                }
            }
        }

        // Sort children by size descending for immediate display & treemap rendering
        children.sort_by_key(|n| std::cmp::Reverse(n.size_bytes));

        // Group excess small children (over 150 items) to prevent high memory serialization while keeping 100% exact space accounting
        const MAX_CHILDREN_PER_NODE: usize = 150;
        if children.len() > MAX_CHILDREN_PER_NODE {
            let mut truncated = Vec::with_capacity(MAX_CHILDREN_PER_NODE + 1);
            let mut other_size = 0u64;
            let mut other_files = 0u64;
            let mut other_dirs = 0u64;

            for (i, child) in children.into_iter().enumerate() {
                if i < MAX_CHILDREN_PER_NODE {
                    truncated.push(child);
                } else {
                    other_size += child.size_bytes;
                    other_files += child.file_count;
                    other_dirs += child.dir_count;
                    if child.is_dir {
                        other_dirs += 1;
                    }
                }
            }

            if other_size > 0 || other_files > 0 || other_dirs > 0 {
                truncated.push(StorageTreeNode {
                    path: path.join("[Other items]"),
                    name: format!("[Other {} items]", other_files + other_dirs),
                    size_bytes: other_size,
                    file_count: other_files,
                    dir_count: other_dirs,
                    is_dir: false,
                    is_system_protected: false,
                    children: Vec::new(),
                });
            }
            children = truncated;
        }

        Ok(StorageTreeNode {
            path: path.to_path_buf(),
            name,
            size_bytes: total_size,
            file_count,
            dir_count,
            is_dir: true,
            is_system_protected,
            children,
        })
    }

    fn process_child<F: Fn(StorageScanProgress) + Sync>(
        entry: DirChild,
        current_depth: usize,
        max_depth: usize,
        platform: &dyn PlatformFilesystem,
        seen_identities: &HashSet<(u64, u64)>,
        cancel: &CancellationToken,
        tracker: &ScanProgressTracker<'_, F>,
    ) -> Result<StorageTreeNode, CoreError> {
        let is_child_protected = ProtectedPathRegistry::is_protected_lexical(&entry.path);

        if entry.is_dir {
            if entry.is_link {
                return Ok(StorageTreeNode {
                    path: entry.path,
                    name: entry.name,
                    size_bytes: 0,
                    file_count: 0,
                    dir_count: 0,
                    is_dir: true,
                    is_system_protected: is_child_protected,
                    children: Vec::new(),
                });
            }

            if current_depth < max_depth {
                Self::scan_recursive(
                    &entry.path,
                    current_depth + 1,
                    max_depth,
                    platform,
                    seen_identities,
                    cancel,
                    tracker,
                )
            } else {
                let (s, f, d) = calculate_shallow_dir_fast(&entry.path, cancel, tracker)?;
                Ok(StorageTreeNode {
                    path: entry.path,
                    name: entry.name,
                    size_bytes: s,
                    file_count: f,
                    dir_count: d,
                    is_dir: true,
                    is_system_protected: is_child_protected,
                    children: Vec::new(),
                })
            }
        } else {
            tracker.record_batch(1, entry.size_bytes, &entry.path);
            Ok(StorageTreeNode {
                path: entry.path,
                name: entry.name,
                size_bytes: entry.size_bytes,
                file_count: 1,
                dir_count: 0,
                is_dir: false,
                is_system_protected: is_child_protected,
                children: Vec::new(),
            })
        }
    }

    /// Export the scanned storage tree to a JSON string.
    pub fn export_to_json(tree: &StorageTreeNode) -> Result<String, CoreError> {
        serde_json::to_string_pretty(tree).map_err(CoreError::Json)
    }

    /// Export the scanned storage tree to a CSV string.
    pub fn export_to_csv(tree: &StorageTreeNode) -> Result<String, CoreError> {
        let mut rows = Vec::new();
        rows.push("Path,Name,Size (Bytes),File Count,Directory Count,Protected,Type".to_string());
        Self::collect_csv_rows(tree, &mut rows);
        Ok(rows.join("\r\n"))
    }

    fn collect_csv_rows(node: &StorageTreeNode, rows: &mut Vec<String>) {
        let escaped_path = format!("\"{}\"", node.path.to_string_lossy().replace('\"', "\"\""));
        let escaped_name = format!("\"{}\"", node.name.replace('\"', "\"\""));
        let item_type = if node.is_dir { "Directory" } else { "File" };
        let prot = if node.is_system_protected {
            "Yes"
        } else {
            "No"
        };

        rows.push(format!(
            "{},{},{},{},{},{},{}",
            escaped_path,
            escaped_name,
            node.size_bytes,
            node.file_count,
            node.dir_count,
            prot,
            item_type
        ));

        for child in &node.children {
            Self::collect_csv_rows(child, rows);
        }
    }
}

/// Fast link-safe iterative DFS directory aggregation using Win32 `FindFirstFileExW` on Windows.
/// Strictly iterative (no recursive `par_iter` explosion) so RAM stays O(depth) (< 2 MB/worker).
fn calculate_shallow_dir_fast<F: Fn(StorageScanProgress) + Sync>(
    dir: &Path,
    cancel: &CancellationToken,
    tracker: &ScanProgressTracker<'_, F>,
) -> Result<(u64, u64, u64), CoreError> {
    let mut size = 0u64;
    let mut files = 0u64;
    let mut dirs = 0u64;
    let mut stack = vec![dir.to_path_buf()];

    while let Some(current) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let Ok(entries) = list_dir_fast(&current, &tracker.large_fetch) else {
            continue;
        };

        let mut dir_bytes = 0u64;
        let mut dir_files = 0u64;
        let mut pushed_dirs = 0u64;

        for entry in entries {
            if entry.is_dir {
                dirs += 1;
                if !entry.is_link {
                    pushed_dirs += 1;
                    stack.push(entry.path);
                }
            } else {
                dir_files += 1;
                dir_bytes += entry.size_bytes;
            }
        }

        size += dir_bytes;
        files += dir_files;
        tracker.record_batch(dir_files + pushed_dirs, dir_bytes, &current);
    }

    Ok((size, files, dirs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use freemydisk_platform::get_platform;
    use std::fs;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn scan_directory_with_progress_streams_updates_and_sums_sizes() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("alpha");
        let b = tmp.path().join("beta").join("nested");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("one.bin"), vec![1u8; 4096]).unwrap();
        fs::write(b.join("two.bin"), vec![2u8; 8192]).unwrap();

        let platform = get_platform();
        let cancel = CancellationToken::new();
        let ticks = AtomicUsize::new(0);
        let tree = StorageAnalyzer::scan_directory_with_progress(
            tmp.path(),
            2,
            &platform,
            &cancel,
            |_| {
                ticks.fetch_add(1, Ordering::Relaxed);
            },
        )
        .unwrap();

        assert_eq!(tree.size_bytes, 4096 + 8192);
        assert_eq!(tree.file_count, 2);
        assert!(ticks.load(Ordering::Relaxed) >= 1);
    }
}
