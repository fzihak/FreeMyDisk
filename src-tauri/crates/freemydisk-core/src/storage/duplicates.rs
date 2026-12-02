pub use super::folder_agg::{DuplicateFolderEntry, DuplicateFolderGroup, FolderAggregator};
pub use super::hash_cache::{CachedHash, HashCache};
use crate::cleanup::disposal::{DisposalEngine, DisposalItemResult, DisposalSummary};
use crate::cleanup::plan::CleanupPlanItem;
use crate::cleanup::protected_paths::ProtectedPathRegistry;
use crate::filesystem::journal::CrashRecoveryJournal;
use crate::shared::errors::CoreError;
use crate::shared::progress::CancellationToken;
use crate::storage::discovery::{
    discover_files, run_with_ticks, DiscoveredFile, DiscoveryProgress, ScanExclusions,
};
use freemydisk_platform::traits::{FileIdentity, PlatformFilesystem};
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateFileEntry {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_at: u64,
    pub device_id: u64,
    pub file_index: u64,
    pub is_hardlink_or_clone: bool,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub group_id: String,
    pub hash: String,
    pub file_size: u64,
    pub files: Vec<DuplicateFileEntry>,
    pub potential_savings_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateScanResult {
    pub total_groups: usize,
    pub total_folder_groups: usize,
    pub total_duplicate_files: usize,
    pub total_potential_savings: u64,
    pub groups: Vec<DuplicateGroup>,
    #[serde(default)]
    pub folder_groups: Vec<DuplicateFolderGroup>,
    #[serde(default)]
    pub cache_hits: usize,
    #[serde(default)]
    pub scan_duration_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SelectionHeuristic {
    KeepOldest,
    KeepNewest,
    KeepShortestPath,
    KeepLongestPath,
    UnselectAll,
}

pub struct DuplicateDetector;

impl DuplicateDetector {
    /// 4-phase deduplication engine:
    /// Phase 1: Size grouping
    /// Phase 2: Hardlink & clone identity check
    /// Phase 3: Partial hash (prefix + suffix sample)
    /// Phase 4: Full streaming BLAKE3 hash
    ///
    /// SAFETY INVARIANT: Files sharing physical disk blocks (same device_id and file_index)
    /// contribute 0 bytes to potential savings.
    pub fn scan_duplicates(
        roots: &[PathBuf],
        min_size: u64,
        platform: &dyn PlatformFilesystem,
        cancel: &CancellationToken,
    ) -> Result<DuplicateScanResult, CoreError> {
        Self::scan_duplicates_with_cache(roots, min_size, platform, None, cancel)
    }

    /// 4-phase deduplication engine with persistent hash caching and folder aggregation:
    /// Phase 1: Size grouping
    /// Phase 2: Hardlink & clone identity check
    /// Phase 3: Partial hash (prefix + suffix sample) with cache lookup
    /// Phase 4: Full streaming BLAKE3 hash with cache lookup
    /// Phase 5: Folder-level aggregation
    pub fn scan_duplicates_with_cache(
        roots: &[PathBuf],
        min_size: u64,
        platform: &dyn PlatformFilesystem,
        cache: Option<&HashCache>,
        cancel: &CancellationToken,
    ) -> Result<DuplicateScanResult, CoreError> {
        Self::scan_duplicates_with_progress(
            roots,
            min_size,
            platform,
            cache,
            cancel,
            |_, _, _, _, _| {},
        )
    }

    pub fn scan_duplicates_with_progress<F>(
        roots: &[PathBuf],
        min_size: u64,
        platform: &dyn PlatformFilesystem,
        cache: Option<&HashCache>,
        cancel: &CancellationToken,
        mut on_progress: F,
    ) -> Result<DuplicateScanResult, CoreError>
    where
        F: FnMut(&str, u8, u64, &Path, u64),
    {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        let start_time = Instant::now();

        // --- Phase 1: Gather and group by file size ---
        // All drives and folders are listed in parallel; system folders and OS files
        // are skipped, and cloud placeholders are dropped (reading them would
        // download them).
        let exclusions = ScanExclusions::new();
        let discovery = DiscoveryProgress::default();
        let size_groups: Mutex<HashMap<u64, Vec<DiscoveredFile>>> = Mutex::new(HashMap::new());
        // Overlapping roots (for example a folder and one of its subfolders) reach
        // the same file twice. Each path is kept once, or one file would look like
        // its own duplicate and its only copy could be removed.
        let seen_paths: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
        let roots: Vec<PathBuf> = roots.iter().filter(|r| r.exists()).cloned().collect();
        let found = run_with_ticks(
            || {
                discover_files(
                    &roots,
                    min_size.max(1),
                    &exclusions,
                    cancel,
                    &discovery,
                    |f| {
                        if !f.is_cloud_placeholder && seen_paths.lock().insert(path_key(&f.path)) {
                            size_groups.lock().entry(f.size).or_default().push(f);
                        }
                    },
                )
            },
            || {
                let items = discovery.items_scanned.load(Ordering::Relaxed);
                let pct = ((items % 29) + 1).min(29) as u8;
                let current = discovery.current_path.lock().clone();
                on_progress(
                    "Phase 1/4: Discovering candidate files...",
                    pct,
                    items,
                    &current,
                    0,
                );
            },
        );
        found?;
        let items_scanned = discovery.items_scanned.load(Ordering::Relaxed);

        // Only files that share their exact size with another file can be
        // duplicates; every other file is never opened.
        let size_collisions: Vec<DiscoveredFile> = size_groups
            .into_inner()
            .into_values()
            .filter(|files| files.len() > 1)
            .flatten()
            .collect();

        // Hashing reads file data, so it runs on a small dedicated pool: enough
        // parallel reads to keep SSDs and several drives busy without flooding a
        // single hard disk with random reads.
        let io_threads = freemydisk_platform::power::get_adaptive_concurrency_limit().clamp(1, 4);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(io_threads)
            .thread_name(|i| format!("fmd-hash-{}", i))
            .build()
            .map_err(|e| CoreError::Io {
                path: PathBuf::new(),
                source: std::io::Error::other(e.to_string()),
            })?;

        let current = Mutex::new(PathBuf::new());
        let processed = AtomicUsize::new(0);
        let cache_hit_count = AtomicUsize::new(0);

        // --- Phase 2: sampled hash (head, middle and tail) ---
        let total_cands = size_collisions.len();
        let sampled: Vec<Candidate> = run_with_ticks(
            || {
                pool.install(|| {
                    size_collisions
                        .into_par_iter()
                        .filter_map(|f| {
                            if cancel.is_cancelled() {
                                return None;
                            }
                            processed.fetch_add(1, Ordering::Relaxed);
                            if let Some(mut c) = current.try_lock() {
                                c.clone_from(&f.path);
                            }
                            if platform.is_cloud_placeholder(&f.path).unwrap_or(false) {
                                return None;
                            }
                            let cache_stamp = f.modified_nanos;
                            let cached = cache
                                .and_then(|c| c.lookup(&f.path, f.size, cache_stamp))
                                .filter(|c| c.sample_hash.starts_with(SAMPLE_HASH_PREFIX));
                            let (sample_hash, cached_full_hash) = match cached {
                                Some(hit) => {
                                    cache_hit_count.fetch_add(1, Ordering::Relaxed);
                                    (hit.sample_hash, Some(hit.full_hash))
                                }
                                None => (compute_partial_hash(&f.path, f.size).ok()?, None),
                            };
                            Some(Candidate {
                                modified_at: f.modified_nanos / 1_000_000_000,
                                size: f.size,
                                path: f.path,
                                cache_stamp,
                                sample_hash,
                                cached_full_hash,
                            })
                        })
                        .collect()
                })
            },
            || {
                let done = processed.load(Ordering::Relaxed);
                let pct = 30 + ((done * 30) / total_cands.max(1)).min(30) as u8;
                let path = current.lock().clone();
                on_progress(
                    "Phase 2/4: Computing fast sample hashes...",
                    pct,
                    items_scanned,
                    &path,
                    0,
                );
            },
        );
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        // --- Phase 3: full streaming BLAKE3 hash, only for sample collisions ---
        let to_hash: Vec<Candidate> = group_by_key(sampled, |c| (c.size, c.sample_hash.clone()))
            .into_iter()
            .flatten()
            .collect();
        let total_partial_cands = to_hash.len();
        processed.store(0, Ordering::Relaxed);
        let hashed: Vec<(Candidate, String)> = run_with_ticks(
            || {
                pool.install(|| {
                    to_hash
                        .into_par_iter()
                        .filter_map(|cand| {
                            if cancel.is_cancelled() {
                                return None;
                            }
                            processed.fetch_add(1, Ordering::Relaxed);
                            if let Some(mut c) = current.try_lock() {
                                c.clone_from(&cand.path);
                            }
                            let full_hash = match cand.cached_full_hash.clone() {
                                Some(fh) => fh,
                                None => {
                                    let fh = compute_full_hash(&cand.path).ok()?;
                                    if let Some(c) = cache {
                                        c.store(
                                            &cand.path,
                                            cand.size,
                                            cand.cache_stamp,
                                            &cand.sample_hash,
                                            &fh,
                                        );
                                    }
                                    fh
                                }
                            };
                            Some((cand, full_hash))
                        })
                        .collect()
                })
            },
            || {
                let done = processed.load(Ordering::Relaxed);
                let pct = 60 + ((done * 30) / total_partial_cands.max(1)).min(30) as u8;
                let path = current.lock().clone();
                on_progress(
                    "Phase 3/4: Computing streaming BLAKE3 hashes...",
                    pct,
                    items_scanned,
                    &path,
                    0,
                );
            },
        );
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let cache_hits = cache_hit_count.load(Ordering::Relaxed);

        // File identity (for hard links and clones) is only needed for confirmed
        // duplicates, so it is read for those files alone.
        let unknown_identities = AtomicU64::new(0);
        let full_hash_groups: Vec<HashGroup> = pool.install(|| {
            group_by_key(hashed, |(c, h)| (c.size, h.clone()))
                .into_par_iter()
                .map(|members| {
                    let size = members[0].0.size;
                    let hash = members[0].1.clone();
                    let mut with_identity: Vec<(Candidate, FileIdentity)> = members
                        .into_iter()
                        .map(|(cand, _)| {
                            // An unknown identity must never make two different
                            // files look like one physical file, so each gets a
                            // key no real file can share.
                            let identity =
                                platform.get_file_identity(&cand.path).unwrap_or_else(|_| {
                                    FileIdentity {
                                        device_id: u64::MAX,
                                        file_index: unknown_identities
                                            .fetch_add(1, Ordering::Relaxed)
                                            + 1,
                                        link_count: 1,
                                        is_reparse_or_symlink: false,
                                    }
                                });
                            (cand, identity)
                        })
                        .collect();
                    // A stable order: the first file is the copy kept by default.
                    with_identity.sort_by(|a, b| a.0.path.cmp(&b.0.path));
                    // One file reached through two paths (a subst or mapped drive
                    // pointing at a scanned disk) is not a duplicate of itself: keep
                    // its first path only. Hard links (more than one link) stay
                    // listed, flagged, and are never selected by default.
                    let mut seen_identities = HashSet::new();
                    with_identity.retain(|(_, id)| {
                        id.link_count > 1 || seen_identities.insert((id.device_id, id.file_index))
                    });
                    (size, hash, with_identity)
                })
                .collect()
        });

        // Build final DuplicateGroup list
        let mut groups = Vec::new();
        let mut total_duplicate_files = 0usize;
        let mut total_potential_savings = 0u64;

        for (size, hash, candidates) in full_hash_groups {
            if candidates.len() < 2 {
                continue;
            }
            // Check hardlinks / clone identity
            let mut identity_count_map: HashMap<(u64, u64), usize> = HashMap::new();
            for (_, identity) in &candidates {
                *identity_count_map
                    .entry((identity.device_id, identity.file_index))
                    .or_default() += 1;
            }
            let unique_identity_count = identity_count_map.len();

            let potential_savings_bytes = if unique_identity_count > 1 {
                (unique_identity_count as u64 - 1) * size
            } else {
                0
            };

            let mut files = Vec::new();
            for (idx, (cand, identity)) in candidates.into_iter().enumerate() {
                let key = (identity.device_id, identity.file_index);
                let is_hardlink_or_clone = identity.link_count > 1
                    || identity_count_map.get(&key).copied().unwrap_or(0) > 1;

                files.push(DuplicateFileEntry {
                    path: cand.path,
                    size_bytes: cand.size,
                    modified_at: cand.modified_at,
                    device_id: identity.device_id,
                    file_index: identity.file_index,
                    is_hardlink_or_clone,
                    // By default, select every copy except the first one. A hard link
                    // or clone shares its data with another entry, so removing it
                    // frees nothing and it is never selected automatically.
                    selected: idx > 0 && !is_hardlink_or_clone,
                });
            }

            total_duplicate_files += files.len();
            total_potential_savings += potential_savings_bytes;

            groups.push(DuplicateGroup {
                group_id: Uuid::new_v4().to_string(),
                hash,
                file_size: size,
                files,
                potential_savings_bytes,
            });
        }

        // Sort groups by potential savings descending
        groups.sort_by_key(|g| std::cmp::Reverse(g.potential_savings_bytes));

        let total_groups = groups.len();

        // --- Phase 5: Folder Aggregation ---
        on_progress(
            "Phase 4/4: Aggregating folder clusters...",
            95,
            items_scanned,
            Path::new(""),
            total_potential_savings,
        );

        let folder_groups = FolderAggregator::aggregate_folders(&groups);
        let total_folder_groups = folder_groups.len();
        let scan_duration_ms = start_time.elapsed().as_millis() as u64;

        on_progress(
            "Duplicate scan complete",
            100,
            items_scanned,
            Path::new(""),
            total_potential_savings,
        );

        #[cfg(target_os = "windows")]
        freemydisk_platform::memory::trim_working_set();

        Ok(DuplicateScanResult {
            total_groups,
            total_folder_groups,
            total_duplicate_files,
            total_potential_savings,
            groups,
            folder_groups,
            cache_hits,
            scan_duration_ms,
        })
    }

    /// Applies auto-selection heuristics across duplicate groups.
    pub fn apply_selection_heuristic(groups: &mut [DuplicateGroup], heuristic: SelectionHeuristic) {
        for group in groups.iter_mut() {
            if group.files.is_empty() {
                continue;
            }

            match heuristic {
                SelectionHeuristic::UnselectAll => {
                    for f in &mut group.files {
                        f.selected = false;
                    }
                }
                SelectionHeuristic::KeepOldest => {
                    let mut min_idx = 0;
                    for (i, f) in group.files.iter().enumerate() {
                        if f.modified_at < group.files[min_idx].modified_at {
                            min_idx = i;
                        }
                    }
                    for (i, f) in group.files.iter_mut().enumerate() {
                        f.selected = i != min_idx && !f.is_hardlink_or_clone;
                    }
                }
                SelectionHeuristic::KeepNewest => {
                    let mut max_idx = 0;
                    for (i, f) in group.files.iter().enumerate() {
                        if f.modified_at > group.files[max_idx].modified_at {
                            max_idx = i;
                        }
                    }
                    for (i, f) in group.files.iter_mut().enumerate() {
                        f.selected = i != max_idx && !f.is_hardlink_or_clone;
                    }
                }
                SelectionHeuristic::KeepShortestPath => {
                    let mut shortest_idx = 0;
                    for (i, f) in group.files.iter().enumerate() {
                        if f.path.as_os_str().len()
                            < group.files[shortest_idx].path.as_os_str().len()
                        {
                            shortest_idx = i;
                        }
                    }
                    for (i, f) in group.files.iter_mut().enumerate() {
                        f.selected = i != shortest_idx && !f.is_hardlink_or_clone;
                    }
                }
                SelectionHeuristic::KeepLongestPath => {
                    let mut longest_idx = 0;
                    for (i, f) in group.files.iter().enumerate() {
                        if f.path.as_os_str().len()
                            > group.files[longest_idx].path.as_os_str().len()
                        {
                            longest_idx = i;
                        }
                    }
                    for (i, f) in group.files.iter_mut().enumerate() {
                        f.selected = i != longest_idx && !f.is_hardlink_or_clone;
                    }
                }
            }
        }
    }

    /// Moves the selected copies of each group to the Recycle Bin.
    ///
    /// The groups come from the UI, so they are re-checked here: every group must
    /// keep at least one existing copy, and each selected file is re-hashed and must
    /// still match the kept copy. Files that fail either check are not touched.
    pub fn batch_trash_duplicates(
        groups: &[DuplicateGroup],
        platform: &dyn PlatformFilesystem,
        journal: &CrashRecoveryJournal,
        lock_dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<DisposalSummary, CoreError> {
        let mut items = Vec::new();
        let mut rejected = Vec::new();

        for group in groups {
            let selected: Vec<&DuplicateFileEntry> =
                group.files.iter().filter(|f| f.selected).collect();
            if selected.is_empty() {
                continue;
            }

            let keeper = group.files.iter().find(|f| !f.selected && f.path.is_file());
            let keeper_hash = keeper.and_then(|k| compute_full_hash(&k.path).ok());
            let Some(keeper_hash) = keeper_hash else {
                for file in &selected {
                    rejected.push(reject(&file.path, "At least one copy must be kept"));
                }
                continue;
            };

            // Every copy that stays, by path and by physical identity. A selected
            // path that is the same file as a kept copy (overlapping roots, a subst
            // or mapped drive, a hard link) is that copy: removing it removes the data.
            let kept: Vec<&DuplicateFileEntry> = group
                .files
                .iter()
                .filter(|f| !f.selected && f.path.is_file())
                .collect();
            let kept_paths: HashSet<String> = kept.iter().map(|f| path_key(&f.path)).collect();
            let kept_identities: HashSet<(u64, u64)> = kept
                .iter()
                .filter_map(|f| platform.get_file_identity(&f.path).ok())
                .map(|id| (id.device_id, id.file_index))
                .collect();

            for file in selected {
                if cancel.is_cancelled() {
                    break;
                }
                let same_as_kept = kept_paths.contains(&path_key(&file.path))
                    || platform
                        .get_file_identity(&file.path)
                        .is_ok_and(|id| kept_identities.contains(&(id.device_id, id.file_index)));
                if same_as_kept {
                    rejected.push(reject(&file.path, "Same file as the copy that is kept"));
                    continue;
                }
                match compute_full_hash(&file.path) {
                    Ok(hash) if hash == keeper_hash => {
                        let size = file
                            .path
                            .metadata()
                            .map(|m| m.len())
                            .unwrap_or(file.size_bytes);
                        items.push(CleanupPlanItem {
                            original_path: file.path.clone(),
                            canonical_path: dunce::canonicalize(&file.path)
                                .unwrap_or_else(|_| dunce::simplified(&file.path).to_path_buf()),
                            size_bytes: size,
                            is_dir: false,
                            matched_rules: vec!["duplicate_finder".to_string()],
                            default_action: "trash".to_string(),
                            verified_rebuildable: false,
                            protect_subpaths: Vec::new(),
                            risk: "safe".to_string(),
                        });
                    }
                    Ok(_) => rejected.push(reject(&file.path, "File changed since the scan")),
                    Err(_) => rejected.push(reject(&file.path, "File could not be read")),
                }
            }
        }

        let mut summary = DisposalEngine::execute_plan(
            &items, platform, journal, lock_dir,
            true, // Always Trash override for duplicate cleanup
            cancel,
        )?;
        summary.total_requested_items += rejected.len();
        summary.failed_items += rejected.len();
        summary.results.extend(rejected);
        Ok(summary)
    }

    /// Moves the selected directories of each duplicate folder group to the Recycle Bin.
    ///
    /// A folder group is built from the duplicate files a folder holds, so two
    /// folders can be grouped while one of them also holds files the other lacks.
    /// Every selected folder is therefore compared in full with a copy that stays
    /// (same relative paths, sizes and content hashes) right before it is removed,
    /// and each group must keep at least one existing copy.
    pub fn batch_trash_duplicate_folders(
        groups: &[DuplicateFolderGroup],
        platform: &dyn PlatformFilesystem,
        journal: &CrashRecoveryJournal,
        lock_dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<DisposalSummary, CoreError> {
        let mut items = Vec::new();
        let mut rejected = Vec::new();

        for group in groups {
            let selected: Vec<&DuplicateFolderEntry> =
                group.directories.iter().filter(|d| d.selected).collect();
            if selected.is_empty() {
                continue;
            }
            let kept: Vec<&DuplicateFolderEntry> = group
                .directories
                .iter()
                .filter(|d| !d.selected && d.path.is_dir())
                .collect();
            let Some(keeper) = kept.first() else {
                for dir in &selected {
                    rejected.push(reject(&dir.path, "At least one copy must be kept"));
                }
                continue;
            };
            let keeper_print = match folder_fingerprint(&keeper.path, cancel) {
                Ok(print) => print,
                Err(e) => {
                    for dir in &selected {
                        rejected.push(reject(&dir.path, &format!("Kept copy unreadable: {}", e)));
                    }
                    continue;
                }
            };
            let kept_keys: Vec<String> = kept.iter().map(|k| path_key(&k.path)).collect();

            for dir in selected {
                if cancel.is_cancelled() {
                    break;
                }
                let key = path_key(&dir.path);
                let overlaps = kept_keys.iter().any(|k| {
                    *k == key
                        || k.starts_with(&format!("{}\\", key))
                        || key.starts_with(&format!("{}\\", k))
                });
                if overlaps {
                    rejected.push(reject(&dir.path, "Overlaps the copy that is kept"));
                    continue;
                }
                if !dir.path.is_dir() || ProtectedPathRegistry::is_protected(&dir.path) {
                    rejected.push(reject(&dir.path, "Folder cannot be removed"));
                    continue;
                }
                match folder_fingerprint(&dir.path, cancel) {
                    Ok(print) if print == keeper_print => {
                        let size = print.values().map(|(size, _)| *size).sum();
                        items.push(CleanupPlanItem {
                            original_path: dir.path.clone(),
                            canonical_path: dunce::canonicalize(&dir.path)
                                .unwrap_or_else(|_| dunce::simplified(&dir.path).to_path_buf()),
                            size_bytes: size,
                            is_dir: true,
                            matched_rules: vec!["duplicate_folder_finder".to_string()],
                            default_action: "trash".to_string(),
                            verified_rebuildable: false,
                            protect_subpaths: Vec::new(),
                            risk: "safe".to_string(),
                        });
                    }
                    Ok(_) => rejected.push(reject(
                        &dir.path,
                        "Folder contents differ from the copy that is kept",
                    )),
                    Err(e) => rejected.push(reject(&dir.path, &e)),
                }
            }
        }

        let mut summary = DisposalEngine::execute_plan(
            &items, platform, journal, lock_dir, true, // Always OS Recycle Bin
            cancel,
        )?;
        summary.total_requested_items += rejected.len();
        summary.failed_items += rejected.len();
        summary.results.extend(rejected);
        Ok(summary)
    }
}

/// Every file under `dir` by relative path (lower-cased, `\` separators) with
/// its size and content hash. Folders holding links or reparse points are
/// refused: their contents cannot be compared safely.
fn folder_fingerprint(
    dir: &Path,
    cancel: &CancellationToken,
) -> Result<std::collections::BTreeMap<String, (u64, String)>, String> {
    let mut out = std::collections::BTreeMap::new();
    for entry in walkdir::WalkDir::new(dir).min_depth(1).follow_links(false) {
        if cancel.is_cancelled() {
            return Err("Cancelled".to_string());
        }
        let entry = entry.map_err(|e| format!("Folder could not be read: {}", e))?;
        if entry.path_is_symlink() || ProtectedPathRegistry::is_reparse_point(entry.path()) {
            return Err("Folder contains a link and cannot be compared".to_string());
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(dir)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('/', "\\")
            .to_lowercase();
        let size = entry.metadata().map_err(|e| e.to_string())?.len();
        let hash = compute_full_hash(entry.path())
            .map_err(|e| format!("File could not be read: {}", e))?;
        out.insert(rel, (size, hash));
    }
    Ok(out)
}

/// Case-insensitive, separator-neutral key for comparing two spellings of a path.
fn path_key(path: &Path) -> String {
    dunce::simplified(path)
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Size, full hash and the files (with their identity) of one duplicate group.
type HashGroup = (u64, String, Vec<(Candidate, FileIdentity)>);

/// A file that shares its size with at least one other file.
struct Candidate {
    path: PathBuf,
    size: u64,
    modified_at: u64,
    /// Modification time in nanoseconds; part of the hash-cache key.
    cache_stamp: u64,
    sample_hash: String,
    cached_full_hash: Option<String>,
}

/// Splits `items` into groups that share a key and keeps only the groups with at
/// least two members: a value seen once cannot have a duplicate.
fn group_by_key<T, K, F>(items: Vec<T>, key: F) -> Vec<Vec<T>>
where
    K: std::hash::Hash + Eq,
    F: Fn(&T) -> K,
{
    let mut map: HashMap<K, Vec<T>> = HashMap::new();
    for item in items {
        map.entry(key(&item)).or_default().push(item);
    }
    map.into_values().filter(|g| g.len() >= 2).collect()
}

fn reject(path: &Path, reason: &str) -> DisposalItemResult {
    DisposalItemResult {
        path: path.to_path_buf(),
        success: false,
        bytes_freed: 0,
        route_used: "rejected".to_string(),
        error: Some(reason.to_string()),
    }
}

/// Marks sample hashes made by [`compute_partial_hash`]. Cached samples from the
/// older head-and-tail scheme lack it and are recomputed, so samples from both
/// schemes are never compared with each other.
const SAMPLE_HASH_PREFIX: &str = "s3:";

/// Bytes read at each sample point.
const SAMPLE_CHUNK: u64 = 16 * 1024;

/// Hashes three samples of the file (start, middle and end) together with its
/// size. Files up to four samples long are hashed whole. Two files with different
/// samples cannot be equal, so only files whose samples collide are read in full.
fn compute_partial_hash(path: &Path, size: u64) -> Result<String, std::io::Error> {
    let mut file = File::open(crate::shared::paths::to_extended_path(path))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());

    if size <= SAMPLE_CHUNK * 4 {
        let mut buf = Vec::with_capacity(size as usize);
        file.read_to_end(&mut buf)?;
        hasher.update(&buf);
    } else {
        let mut chunk = vec![0u8; SAMPLE_CHUNK as usize];
        for offset in [0, size / 2 - SAMPLE_CHUNK / 2, size - SAMPLE_CHUNK] {
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut chunk)?;
            hasher.update(&chunk);
        }
    }

    Ok(format!(
        "{}{}",
        SAMPLE_HASH_PREFIX,
        hasher.finalize().to_hex()
    ))
}

/// Streams the file through BLAKE3 with buffered reads. Memory-mapping is avoided:
/// if another process truncates a mapped file, Windows raises an in-page error
/// that would crash the app.
fn compute_full_hash(path: &Path) -> Result<String, std::io::Error> {
    let file = File::open(crate::shared::paths::to_extended_path(path))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(std::io::BufReader::with_capacity(1 << 20, file))?;
    Ok(hasher.finalize().to_hex().to_string())
}
