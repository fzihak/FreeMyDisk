//! Cross-drive & cross-profile package and cache duplicate detector (`C:` <-> `D:` <-> `G:`).
//!
//! Two complementary levels:
//! - Level 1 (Global Cache Duplicates): Detects the same toolchain cache duplicated across
//!   user profiles (including nested isolated profiles) and secondary drives, ignoring folders
//!   already consolidated via NTFS Junction.
//! - Level 2 (Project / Worktree Package Duplicates): Scans `node_modules` (`name@version`),
//!   Rust `target/`, and Python `.venv`/`venv` across user-selected drives/roots with honest
//!   NTFS hardlink deduplication via `(device_id, file_index)` so `pnpm`/`uv` hardlinks never
//!   inflate reclaimable byte counts.

use crate::shared::progress::CancellationToken;
use crate::storage::discovery::run_with_ticks;
use freemydisk_platform::{get_platform, is_link_or_reparse_point, PlatformFilesystem};
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct PackageDuplicateProgress {
    pub stage: String,
    pub percent: u8,
    pub items_scanned: u64,
    pub bytes_found: u64,
    pub current_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalCacheInstance {
    pub path: String,
    pub scope: String,
    pub size_bytes: u64,
    pub is_junction: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalCacheDuplicateGroup {
    pub tool_id: String,
    pub tool_name: String,
    pub instances: Vec<GlobalCacheInstance>,
    pub wasted_bytes: u64,
    pub recommendation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageCopy {
    pub path: String,
    pub project_root: String,
    pub drive: String,
    pub logical_bytes: u64,
    pub unique_physical_bytes: u64,
    pub hardlink_shared: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicatePackageGroup {
    pub key: String,
    pub ecosystem: String,
    pub display_name: String,
    pub copies: Vec<PackageCopy>,
    pub reclaimable_bytes: u64,
    pub all_hardlinked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageDuplicateReport {
    pub global_cache_groups: Vec<GlobalCacheDuplicateGroup>,
    pub project_package_groups: Vec<DuplicatePackageGroup>,
    pub total_global_wasted_bytes: u64,
    pub total_project_reclaimable_bytes: u64,
    pub scanned_roots: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackageCleanResult {
    pub cleaned_count: usize,
    pub skipped_count: usize,
    pub freed_bytes: u64,
    pub errors: Vec<String>,
}

struct GlobalCacheSpec {
    id: &'static str,
    name: &'static str,
    profile_rels: &'static [&'static str],
    drive_rels: &'static [&'static str],
    recommendation: &'static str,
}

const GLOBAL_CACHE_SPECS: &[GlobalCacheSpec] = &[
    GlobalCacheSpec {
        id: "cargo",
        name: "Rust Cargo (.cargo)",
        profile_rels: &[".cargo"],
        drive_rels: &[".cargo", r"FreeMyDisk-Caches\.cargo"],
        recommendation: "Set the CARGO_HOME environment variable or consolidate onto a single drive via NTFS Junction.",
    },
    GlobalCacheSpec {
        id: "rustup",
        name: "Rustup Toolchains (.rustup)",
        profile_rels: &[".rustup"],
        drive_rels: &[".rustup", r"FreeMyDisk-Caches\.rustup"],
        recommendation: "Set the RUSTUP_HOME environment variable or consolidate via NTFS Junction.",
    },
    GlobalCacheSpec {
        id: "pnpm",
        name: "pnpm Store",
        profile_rels: &[r"AppData\Local\pnpm\store"],
        drive_rels: &[".pnpm-store", "pnpm-store", r"FreeMyDisk-Caches\pnpm_store"],
        recommendation: "Configure a single store-dir per drive (`pnpm config set store-dir D:\\pnpm-store`) or link profiles via Junction.",
    },
    GlobalCacheSpec {
        id: "npm",
        name: "npm Cache",
        profile_rels: &[r"AppData\Local\npm-cache", r"AppData\Roaming\npm-cache"],
        drive_rels: &["npm-cache", ".npm-cache"],
        recommendation: "Set a single npm_config_cache directory and remove redundant copies.",
    },
    GlobalCacheSpec {
        id: "uv",
        name: "Python uv Cache",
        profile_rels: &[r"AppData\Local\uv\cache"],
        drive_rels: &["uv-cache", ".uv-cache", "uv_cache"],
        recommendation: "Set a single UV_CACHE_DIR environment variable on your data drive.",
    },
    GlobalCacheSpec {
        id: "pip",
        name: "Python pip Cache",
        profile_rels: &[r"AppData\Local\pip\Cache"],
        drive_rels: &["pip-cache"],
        recommendation: "Set PIP_CACHE_DIR and remove duplicate copies in other profiles.",
    },
    GlobalCacheSpec {
        id: "playwright",
        name: "Playwright Browsers (ms-playwright)",
        profile_rels: &[r"AppData\Local\ms-playwright"],
        drive_rels: &["ms-playwright", r"FreeMyDisk-Caches\Local_ms-playwright"],
        recommendation: "Set PLAYWRIGHT_BROWSERS_PATH globally so isolated profiles share one Chromium download.",
    },
    GlobalCacheSpec {
        id: "nuget",
        name: "NuGet Packages",
        profile_rels: &[r".nuget\packages"],
        drive_rels: &["nuget-packages"],
        recommendation: "Set NUGET_PACKAGES to a shared location on your secondary drive.",
    },
    GlobalCacheSpec {
        id: "gradle",
        name: "Gradle Caches",
        profile_rels: &[r".gradle\caches"],
        drive_rels: &[r".gradle\caches"],
        recommendation: "Set GRADLE_USER_HOME to a shared location on your secondary drive.",
    },
    GlobalCacheSpec {
        id: "huggingface",
        name: "Hugging Face Hub",
        profile_rels: &[r".cache\huggingface"],
        drive_rels: &["huggingface"],
        recommendation: "Set HF_HOME to a single drive with plenty of free space.",
    },
];

fn is_skipped_pkg_crawl_dir(lower: &str) -> bool {
    if lower.starts_with('$') {
        return true;
    }
    matches!(
        lower,
        "windows"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "system volume information"
            | "windowsapps"
            | ".git"
            | ".hg"
            | ".svn"
            | "appdata"
            | "recovery"
            | "perflogs"
            | "msocache"
            | "config.msi"
            | "research"
            | ".pnpm-store"
            | "pnpm-store"
            | ".npm-cache"
            | ".cargo"
            | ".rustup"
            | "uv_cache"
            | "pip-cache"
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
            | "playwright-report"
            | ".playwright"
            | "pods"
            | "deriveddata"
            | "__pycache__"
            | "site-packages"
            | "dist-packages"
    )
}

/// Fast iterative directory size using `FindFirstFileExW` on Windows, skipping links/junctions
/// and cloud placeholders, respecting cancellation.
fn dir_size_no_links_cancel(
    root: &Path,
    cancel: &CancellationToken,
    items_counter: Option<&AtomicU64>,
) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    #[cfg(target_os = "windows")]
    let large_fetch = AtomicBool::new(true);

    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        let mut dir_files = 0u64;

        #[cfg(target_os = "windows")]
        {
            let listing = crate::shared::paths::to_extended_path(&dir);
            let _ = freemydisk_platform::windows::win32_fast_scan::win32_list_dir(
                &listing,
                &large_fetch,
                |entry| {
                    if entry.is_link()
                        || (entry.is_dir && entry.is_reparse)
                        || entry.is_cloud_placeholder()
                    {
                        return;
                    }
                    if entry.is_dir {
                        stack.push(dir.join(&entry.name));
                    } else {
                        total = total.saturating_add(entry.size_bytes);
                        dir_files += 1;
                    }
                },
            );
        }

        #[cfg(not(target_os = "windows"))]
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    stack.push(entry.path());
                } else if ft.is_file() {
                    total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
                    dir_files += 1;
                }
            }
        }

        if let Some(counter) = items_counter {
            if dir_files > 0 {
                counter.fetch_add(dir_files, Ordering::Relaxed);
            }
        }
    }
    total
}

fn dir_size_no_links(root: &Path) -> u64 {
    dir_size_no_links_cancel(root, &CancellationToken::new(), None)
}

type FileIdentitySize = ((u64, u64), u64);

const EXACT_IDENTITY_FILE_LIMIT: usize = 12;
const SAMPLE_IDENTITY_FILES: usize = 8;

/// Fast directory measurement that collects file identities only when needed for same-drive
/// NTFS hardlink deduplication AND only when the folder meets `min_identity_bytes` (skipping
/// `CreateFileW` completely on hundreds of tiny `< 1 MB` npm packages that will be filtered out).
/// For folders with `<= 12` files, checks every file's `(device_id, file_index)` exactly; for
/// larger folders, samples the 8 largest files so `pnpm`/`uv` hardlinks are detected in < 1 ms.
fn measure_dir_smart(
    root: &Path,
    platform: &dyn PlatformFilesystem,
    need_hardlink_check: bool,
    min_identity_bytes: u64,
    cancel: &CancellationToken,
    items_counter: Option<&AtomicU64>,
) -> (u64, Vec<FileIdentitySize>, bool) {
    if !need_hardlink_check {
        let size = dir_size_no_links_cancel(root, cancel, items_counter);
        return (size, Vec::new(), false);
    }

    let mut logical = 0u64;
    let mut all_files: Vec<(PathBuf, u64)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    #[cfg(target_os = "windows")]
    let large_fetch = AtomicBool::new(true);

    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        let mut dir_files = 0u64;

        #[cfg(target_os = "windows")]
        {
            let listing = crate::shared::paths::to_extended_path(&dir);
            let _ = freemydisk_platform::windows::win32_fast_scan::win32_list_dir(
                &listing,
                &large_fetch,
                |entry| {
                    if entry.is_link()
                        || (entry.is_dir && entry.is_reparse)
                        || entry.is_cloud_placeholder()
                    {
                        return;
                    }
                    if entry.is_dir {
                        stack.push(dir.join(&entry.name));
                    } else {
                        logical = logical.saturating_add(entry.size_bytes);
                        all_files.push((dir.join(&entry.name), entry.size_bytes));
                        dir_files += 1;
                    }
                },
            );
        }

        #[cfg(not(target_os = "windows"))]
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    stack.push(entry.path());
                } else if ft.is_file() {
                    let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    logical = logical.saturating_add(len);
                    all_files.push((entry.path(), len));
                    dir_files += 1;
                }
            }
        }

        if let Some(counter) = items_counter {
            if dir_files > 0 {
                counter.fetch_add(dir_files, Ordering::Relaxed);
            }
        }
    }

    if cancel.is_cancelled() || logical < min_identity_bytes {
        return (logical, Vec::new(), false);
    }

    let sampled = all_files.len() > EXACT_IDENTITY_FILE_LIMIT;
    if sampled {
        all_files.sort_by_key(|(_, len)| std::cmp::Reverse(*len));
        all_files.truncate(SAMPLE_IDENTITY_FILES);
    }

    let mut identities = Vec::with_capacity(all_files.len());
    for (p, len) in all_files {
        if cancel.is_cancelled() {
            break;
        }
        if let Ok(id) = platform.get_file_identity(&p) {
            if id.device_id != 0 || id.file_index != 0 {
                identities.push(((id.device_id, id.file_index), len));
            }
        }
    }
    (logical, identities, sampled)
}

fn drive_label(path: &Path) -> String {
    let s = path.to_string_lossy();
    let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        if let Some(ch) = trimmed.chars().next() {
            return format!("{}:", ch.to_ascii_uppercase());
        }
    }
    "Local".to_string()
}

fn discover_user_profiles() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |label: String, p: PathBuf| {
        if !p.is_dir() {
            return;
        }
        let k = p.to_string_lossy().to_ascii_lowercase();
        if seen.insert(k) {
            out.push((label, p));
        }
    };

    if let Ok(up) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(&up);
        if let Some(parent) = p.parent() {
            if parent.file_name().is_some_and(|n| {
                n.to_string_lossy()
                    .eq_ignore_ascii_case("AntigravityProfiles")
            }) {
                if let Some(real_home) = parent.parent() {
                    let uname = real_home
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "User".to_string());
                    add(uname, real_home.to_path_buf());
                    if let Ok(rd) = std::fs::read_dir(parent) {
                        for e in rd.flatten() {
                            if e.path().is_dir() {
                                let acc = e.file_name().to_string_lossy().to_string();
                                add(format!("Profile/{}", acc), e.path());
                            }
                        }
                    }
                }
            }
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "User".to_string());
        add(name, p.clone());
        let ag = p.join("AntigravityProfiles");
        if ag.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&ag) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        let acc = e.file_name().to_string_lossy().to_string();
                        add(format!("Profile/{}", acc), e.path());
                    }
                }
            }
        }
    }
    out
}

/// Level 1 scanner (testable with explicit profiles and extra drive roots).
pub fn scan_global_cache_duplicates_in(
    profiles: &[(String, PathBuf)],
    drive_roots: &[PathBuf],
    min_bytes: u64,
) -> Vec<GlobalCacheDuplicateGroup> {
    scan_global_cache_duplicates_cancel(
        profiles,
        drive_roots,
        min_bytes,
        &CancellationToken::new(),
        None,
    )
}

fn scan_global_cache_duplicates_cancel(
    profiles: &[(String, PathBuf)],
    drive_roots: &[PathBuf],
    min_bytes: u64,
    cancel: &CancellationToken,
    tracker: Option<&PkgScanState>,
) -> Vec<GlobalCacheDuplicateGroup> {
    let total_specs = GLOBAL_CACHE_SPECS.len().max(1);
    let done_specs = AtomicUsize::new(0);
    let groups_out: Mutex<Vec<GlobalCacheDuplicateGroup>> = Mutex::new(Vec::new());

    if let Some(t) = tracker {
        t.set_stage(
            "Checking global caches across profiles and drives...".to_string(),
            3,
        );
    }

    let next_spec = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers = total_specs.min(4);
        for _ in 0..workers {
            let next_spec = &next_spec;
            let done_specs = &done_specs;
            let groups_out = &groups_out;
            scope.spawn(move || loop {
                if cancel.is_cancelled() {
                    return;
                }
                let idx = next_spec.fetch_add(1, Ordering::Relaxed);
                if idx >= GLOBAL_CACHE_SPECS.len() {
                    return;
                }
                let spec = &GLOBAL_CACHE_SPECS[idx];
                let mut instances: Vec<GlobalCacheInstance> = Vec::new();
                let mut seen_paths: HashSet<String> = HashSet::new();

                for (label, home) in profiles {
                    for rel in spec.profile_rels {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let p = home.join(rel);
                        if !p.exists() {
                            continue;
                        }
                        let key = p.to_string_lossy().to_ascii_lowercase();
                        if !seen_paths.insert(key) {
                            continue;
                        }
                        if let Some(t) = tracker {
                            t.record_path(&p);
                        }
                        let is_junction = is_link_or_reparse_point(&p);
                        let size_bytes = if is_junction {
                            0
                        } else {
                            dir_size_no_links_cancel(&p, cancel, tracker.map(|t| &t.items_scanned))
                        };
                        if is_junction || size_bytes >= min_bytes {
                            instances.push(GlobalCacheInstance {
                                path: p.to_string_lossy().to_string(),
                                scope: label.clone(),
                                size_bytes,
                                is_junction,
                            });
                        }
                    }
                }

                for root in drive_roots {
                    for rel in spec.drive_rels {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let p = root.join(rel);
                        if !p.exists() {
                            continue;
                        }
                        let key = p.to_string_lossy().to_ascii_lowercase();
                        if !seen_paths.insert(key) {
                            continue;
                        }
                        if let Some(t) = tracker {
                            t.record_path(&p);
                        }
                        let is_junction = is_link_or_reparse_point(&p);
                        let size_bytes = if is_junction {
                            0
                        } else {
                            dir_size_no_links_cancel(&p, cancel, tracker.map(|t| &t.items_scanned))
                        };
                        if is_junction || size_bytes >= min_bytes {
                            instances.push(GlobalCacheInstance {
                                path: p.to_string_lossy().to_string(),
                                scope: format!("Drive {}", drive_label(root)),
                                size_bytes,
                                is_junction,
                            });
                        }
                    }
                }

                // Only report when there are >= 2 real (non-junction) physical copies.
                let real_copies: Vec<u64> = instances
                    .iter()
                    .filter(|i| !i.is_junction && i.size_bytes > 0)
                    .map(|i| i.size_bytes)
                    .collect();
                if real_copies.len() >= 2 {
                    instances.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
                    let total: u64 = real_copies.iter().sum();
                    let max_one: u64 = real_copies.iter().copied().max().unwrap_or(0);
                    let wasted_bytes = total.saturating_sub(max_one);
                    if let Some(t) = tracker {
                        t.bytes_found.fetch_add(wasted_bytes, Ordering::Relaxed);
                    }
                    groups_out.lock().push(GlobalCacheDuplicateGroup {
                        tool_id: spec.id.to_string(),
                        tool_name: spec.name.to_string(),
                        instances,
                        wasted_bytes,
                        recommendation: spec.recommendation.to_string(),
                    });
                }

                let done = done_specs.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(t) = tracker {
                    t.set_stage(
                        format!("Checking global caches ({}/{})...", done, total_specs),
                        (3 + (done * 15) / total_specs) as u8,
                    );
                }
            });
        }
    });

    let mut groups = groups_out.into_inner();
    groups.sort_by_key(|g| std::cmp::Reverse(g.wasted_bytes));
    groups
}

fn read_package_name_version(pkg_dir: &Path) -> Option<(String, String)> {
    let pj = pkg_dir.join("package.json");
    let text = std::fs::read_to_string(&pj).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let name = v.get("name")?.as_str()?.trim();
    let version = v.get("version")?.as_str()?.trim();
    if name.is_empty() || version.is_empty() {
        return None;
    }
    Some((name.to_string(), version.to_string()))
}

fn read_cargo_crate_name(project_dir: &Path) -> String {
    let toml_path = project_dir.join("Cargo.toml");
    if let Ok(text) = std::fs::read_to_string(&toml_path) {
        let mut in_pkg = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                in_pkg = t == "[package]";
                continue;
            }
            if in_pkg {
                if let Some((k, v)) = t.split_once('=') {
                    if k.trim() == "name" {
                        let clean = v.trim().trim_matches('"').trim_matches('\'');
                        if !clean.is_empty() {
                            return clean.to_string();
                        }
                    }
                }
            }
        }
    }
    project_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "rust-workspace".to_string())
}

struct PkgScanState {
    stage: Mutex<String>,
    percent: AtomicU64,
    items_scanned: AtomicU64,
    bytes_found: AtomicU64,
    current_path: Mutex<PathBuf>,
    #[cfg(target_os = "windows")]
    large_fetch: AtomicBool,
}

impl PkgScanState {
    fn new() -> Self {
        Self {
            stage: Mutex::new("Preparing package duplicate scan...".to_string()),
            percent: AtomicU64::new(2),
            items_scanned: AtomicU64::new(0),
            bytes_found: AtomicU64::new(0),
            current_path: Mutex::new(PathBuf::new()),
            #[cfg(target_os = "windows")]
            large_fetch: AtomicBool::new(true),
        }
    }

    fn set_stage(&self, stage: String, pct: u8) {
        *self.stage.lock() = stage;
        let prev = self.percent.load(Ordering::Relaxed);
        if u64::from(pct) > prev {
            self.percent.store(u64::from(pct), Ordering::Relaxed);
        }
    }

    fn record_path(&self, path: &Path) {
        if let Some(mut cur) = self.current_path.try_lock() {
            cur.clone_from(&path.to_path_buf());
        }
    }

    fn snapshot(&self) -> PackageDuplicateProgress {
        PackageDuplicateProgress {
            stage: self.stage.lock().clone(),
            percent: self.percent.load(Ordering::Relaxed).clamp(2, 98) as u8,
            items_scanned: self.items_scanned.load(Ordering::Relaxed),
            bytes_found: self.bytes_found.load(Ordering::Relaxed),
            current_path: self.current_path.lock().clone(),
        }
    }
}

struct RawHit {
    ecosystem: &'static str,
    display_name: String,
    path: PathBuf,
    project_root: PathBuf,
}

struct PkgCrawlTask {
    dir: PathBuf,
    depth: usize,
}

struct PkgCrawlQueue {
    stack: Vec<PkgCrawlTask>,
    active_workers: usize,
    done: bool,
}

/// Level 2 scanner: finds duplicate `node_modules` packages (`name@version`), Rust `target/`
/// build trees, and Python `.venv` folders across roots with NTFS hardlink deduplication.
pub fn scan_project_package_duplicates_in(
    roots: &[PathBuf],
    platform: &dyn PlatformFilesystem,
    min_pkg_bytes: u64,
    max_depth: usize,
) -> Vec<DuplicatePackageGroup> {
    scan_project_package_duplicates_parallel(
        roots,
        platform,
        min_pkg_bytes,
        max_depth,
        &CancellationToken::new(),
        None,
    )
}

fn collect_node_modules_hits(nm_path: &Path, project_root: &Path, out: &mut Vec<(String, RawHit)>) {
    let Ok(entries) = std::fs::read_dir(nm_path) else {
        return;
    };
    for pkg_entry in entries.flatten() {
        let p = pkg_entry.path();
        if !pkg_entry.file_type().is_ok_and(|ft| ft.is_dir()) || is_link_or_reparse_point(&p) {
            continue;
        }
        let pname = pkg_entry.file_name().to_string_lossy().to_string();
        if pname.starts_with('.') {
            continue;
        }
        if pname.starts_with('@') {
            if let Ok(scoped) = std::fs::read_dir(&p) {
                for sub in scoped.flatten() {
                    let sp = sub.path();
                    if sub.file_type().is_ok_and(|ft| ft.is_dir()) && !is_link_or_reparse_point(&sp)
                    {
                        if let Some((n, v)) = read_package_name_version(&sp) {
                            let key = format!("npm:{}@{}", n, v);
                            out.push((
                                key,
                                RawHit {
                                    ecosystem: "Node.js",
                                    display_name: format!("{}@{}", n, v),
                                    path: sp,
                                    project_root: project_root.to_path_buf(),
                                },
                            ));
                        }
                    }
                }
            }
        } else if let Some((n, v)) = read_package_name_version(&p) {
            let key = format!("npm:{}@{}", n, v);
            out.push((
                key,
                RawHit {
                    ecosystem: "Node.js",
                    display_name: format!("{}@{}", n, v),
                    path: p,
                    project_root: project_root.to_path_buf(),
                },
            ));
        }
    }
}

fn scan_project_package_duplicates_parallel(
    roots: &[PathBuf],
    platform: &dyn PlatformFilesystem,
    min_pkg_bytes: u64,
    max_depth: usize,
    cancel: &CancellationToken,
    tracker: Option<&PkgScanState>,
) -> Vec<DuplicatePackageGroup> {
    if let Some(t) = tracker {
        t.set_stage(
            "Searching node_modules, target/ and .venv across drives...".to_string(),
            20,
        );
    }

    let initial_tasks: Vec<PkgCrawlTask> = roots
        .iter()
        .filter(|r| r.is_dir())
        .rev()
        .map(|r| PkgCrawlTask {
            dir: r.clone(),
            depth: 0,
        })
        .collect();

    if initial_tasks.is_empty() {
        return Vec::new();
    }

    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 6);

    let queue = Mutex::new(PkgCrawlQueue {
        stack: initial_tasks,
        active_workers: 0,
        done: false,
    });
    let wake = Condvar::new();
    let idle_workers = AtomicUsize::new(0);
    let dirs_crawled = AtomicU64::new(0);
    let hits_by_key: Mutex<HashMap<String, Vec<RawHit>>> = Mutex::new(HashMap::new());
    #[cfg(target_os = "windows")]
    let local_large_fetch = AtomicBool::new(true);

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let queue = &queue;
            let wake = &wake;
            let idle_workers = &idle_workers;
            let dirs_crawled = &dirs_crawled;
            let hits_by_key = &hits_by_key;
            #[cfg(target_os = "windows")]
            let lf_ref = tracker
                .map(|t| &t.large_fetch)
                .unwrap_or(&local_large_fetch);

            scope.spawn(move || {
                let mut local_stack: Vec<PkgCrawlTask> = Vec::with_capacity(64);
                let mut children: Vec<PkgCrawlTask> = Vec::with_capacity(64);
                let mut local_hits: Vec<(String, RawHit)> = Vec::new();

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

                    let n_dirs = dirs_crawled.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Some(t) = tracker {
                        t.items_scanned.fetch_add(1, Ordering::Relaxed);
                        t.record_path(&task.dir);
                        if n_dirs % 64 == 0 {
                            let pct = (20
                                + ((n_dirs.saturating_mul(38)) / n_dirs.saturating_add(40_000)))
                            .clamp(20, 58) as u8;
                            t.set_stage(
                                format!("Scanning packages across drives ({} folders)...", n_dirs),
                                pct,
                            );
                        }
                    }

                    children.clear();
                    let mut has_package_json = false;
                    let mut has_cargo_toml = false;
                    let mut dir_entries: Vec<(String, PathBuf)> = Vec::new();

                    #[cfg(target_os = "windows")]
                    {
                        let listing = crate::shared::paths::to_extended_path(&task.dir);
                        let _ = freemydisk_platform::windows::win32_fast_scan::win32_list_dir(
                            &listing,
                            lf_ref,
                            |entry| {
                                let Some(name) = entry.name.to_str() else {
                                    return;
                                };
                                if entry.is_dir {
                                    if !entry.is_link() && !entry.is_reparse {
                                        dir_entries.push((name.to_string(), task.dir.join(name)));
                                    }
                                } else if name.eq_ignore_ascii_case("package.json") {
                                    has_package_json = true;
                                } else if name.eq_ignore_ascii_case("Cargo.toml") {
                                    has_cargo_toml = true;
                                }
                            },
                        );
                    }

                    #[cfg(not(target_os = "windows"))]
                    if let Ok(rd) = std::fs::read_dir(&task.dir) {
                        for entry in rd.flatten() {
                            let Ok(ft) = entry.file_type() else { continue };
                            if ft.is_symlink() {
                                continue;
                            }
                            let Ok(name) = entry.file_name().into_string() else {
                                continue;
                            };
                            if ft.is_dir() {
                                dir_entries.push((name, entry.path()));
                            } else if name.eq_ignore_ascii_case("package.json") {
                                has_package_json = true;
                            } else if name.eq_ignore_ascii_case("Cargo.toml") {
                                has_cargo_toml = true;
                            }
                        }
                    }

                    for (name, sub_path) in dir_entries {
                        let lower = name.to_ascii_lowercase();
                        if lower == "node_modules" {
                            if has_package_json {
                                collect_node_modules_hits(&sub_path, &task.dir, &mut local_hits);
                            }
                            continue;
                        }
                        if lower == "target" && has_cargo_toml {
                            let crate_name = read_cargo_crate_name(&task.dir);
                            let key = format!("rust-target:{}", crate_name.to_ascii_lowercase());
                            local_hits.push((
                                key,
                                RawHit {
                                    ecosystem: "Rust target/",
                                    display_name: format!("{} (target/)", crate_name),
                                    path: sub_path,
                                    project_root: task.dir.clone(),
                                },
                            ));
                            continue;
                        }
                        if matches!(lower.as_str(), ".venv" | "venv")
                            && sub_path.join("pyvenv.cfg").is_file()
                        {
                            let proj = task
                                .dir
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "python".to_string());
                            let key = format!("py-venv:{}", proj.to_ascii_lowercase());
                            local_hits.push((
                                key,
                                RawHit {
                                    ecosystem: "Python .venv",
                                    display_name: format!("{} ({})", proj, name),
                                    path: sub_path,
                                    project_root: task.dir.clone(),
                                },
                            ));
                            continue;
                        }
                        if task.depth + 1 < max_depth && !is_skipped_pkg_crawl_dir(&lower) {
                            children.push(PkgCrawlTask {
                                dir: sub_path,
                                depth: task.depth + 1,
                            });
                        }
                    }

                    if !local_hits.is_empty() {
                        let mut map = hits_by_key.lock();
                        for (k, h) in local_hits.drain(..) {
                            map.entry(k).or_default().push(h);
                        }
                    }

                    if !children.is_empty() && idle_workers.load(Ordering::Relaxed) > 0 {
                        let mut q = queue.lock();
                        if q.stack.len() < 48 {
                            let share_n = (children.len() / 2).clamp(1, 16);
                            let split_at = children.len().saturating_sub(share_n);
                            q.stack.extend(children.drain(split_at..));
                            wake.notify_all();
                        }
                    }
                    local_stack.append(&mut children);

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
        return Vec::new();
    }

    let dup_candidates: Vec<(String, Vec<RawHit>)> = hits_by_key
        .into_inner()
        .into_iter()
        .filter(|(_, hits)| hits.len() >= 2)
        .collect();

    let total_groups = dup_candidates.len();
    if total_groups == 0 {
        return Vec::new();
    }

    if let Some(t) = tracker {
        t.set_stage(
            format!(
                "Evaluating {} duplicate groups and NTFS hardlinks...",
                total_groups
            ),
            60,
        );
    }

    let next_idx = AtomicUsize::new(0);
    let done_groups = AtomicUsize::new(0);
    let out_groups: Mutex<Vec<DuplicatePackageGroup>> = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let dup_candidates = &dup_candidates;
            let next_idx = &next_idx;
            let done_groups = &done_groups;
            let out_groups = &out_groups;

            scope.spawn(move || loop {
                if cancel.is_cancelled() {
                    return;
                }
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= dup_candidates.len() {
                    return;
                }
                let (key, raw_hits) = &dup_candidates[idx];
                let ecosystem = raw_hits[0].ecosystem;
                let display_name = raw_hits[0].display_name.clone();

                // NTFS hardlinks only exist between copies on the same drive and never inside Cargo target/.
                let need_hardlink_check = if ecosystem == "Rust target/" {
                    false
                } else {
                    let mut drives = HashSet::new();
                    raw_hits
                        .iter()
                        .any(|h| !drives.insert(drive_label(&h.path)))
                };

                let mut seen_physical: HashSet<(u64, u64)> = HashSet::new();
                let mut copies: Vec<PackageCopy> = Vec::with_capacity(raw_hits.len());

                for hit in raw_hits {
                    if cancel.is_cancelled() {
                        return;
                    }
                    if let Some(t) = tracker {
                        t.record_path(&hit.path);
                    }
                    let (logical_bytes, identities, sampled) = measure_dir_smart(
                        &hit.path,
                        platform,
                        need_hardlink_check,
                        min_pkg_bytes,
                        cancel,
                        tracker.map(|t| &t.items_scanned),
                    );

                    let (unique_physical, hardlink_shared) =
                        if !need_hardlink_check || identities.is_empty() {
                            (logical_bytes, false)
                        } else if sampled {
                            let mut unique_sample_bytes = 0u64;
                            let mut total_sample_bytes = 0u64;
                            let mut shared_count = 0usize;
                            for (id, len) in &identities {
                                total_sample_bytes = total_sample_bytes.saturating_add(*len);
                                if seen_physical.insert(*id) {
                                    unique_sample_bytes = unique_sample_bytes.saturating_add(*len);
                                } else {
                                    shared_count += 1;
                                }
                            }
                            if shared_count == identities.len() {
                                (0, true)
                            } else if shared_count == 0 || total_sample_bytes == 0 {
                                (logical_bytes, false)
                            } else {
                                let scaled = ((logical_bytes as u128)
                                    .saturating_mul(unique_sample_bytes as u128)
                                    / (total_sample_bytes as u128))
                                    as u64;
                                (scaled, false)
                            }
                        } else {
                            let mut unique_physical = 0u64;
                            let mut shared_count = 0usize;
                            for (id, len) in &identities {
                                if seen_physical.insert(*id) {
                                    unique_physical = unique_physical.saturating_add(*len);
                                } else {
                                    shared_count += 1;
                                }
                            }
                            let shared = shared_count == identities.len();
                            (unique_physical, shared)
                        };

                    copies.push(PackageCopy {
                        path: hit.path.to_string_lossy().to_string(),
                        project_root: hit.project_root.to_string_lossy().to_string(),
                        drive: drive_label(&hit.path),
                        logical_bytes,
                        unique_physical_bytes: unique_physical,
                        hardlink_shared,
                    });
                }

                let total_physical: u64 = copies.iter().map(|c| c.unique_physical_bytes).sum();
                let kept_physical = copies.first().map(|c| c.unique_physical_bytes).unwrap_or(0);
                let reclaimable_bytes = total_physical.saturating_sub(kept_physical);
                let max_logical = copies.iter().map(|c| c.logical_bytes).max().unwrap_or(0);
                if max_logical >= min_pkg_bytes || reclaimable_bytes >= min_pkg_bytes {
                    let all_hardlinked =
                        reclaimable_bytes == 0 && copies.iter().skip(1).all(|c| c.hardlink_shared);
                    if let Some(t) = tracker {
                        t.bytes_found
                            .fetch_add(reclaimable_bytes, Ordering::Relaxed);
                    }
                    out_groups.lock().push(DuplicatePackageGroup {
                        key: key.clone(),
                        ecosystem: ecosystem.to_string(),
                        display_name,
                        copies,
                        reclaimable_bytes,
                        all_hardlinked,
                    });
                }

                let done = done_groups.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(t) = tracker {
                    let pct = (60 + ((done * 37) / total_groups)).clamp(60, 97) as u8;
                    t.set_stage(
                        format!(
                            "Evaluating package duplicates ({}/{})...",
                            done, total_groups
                        ),
                        pct,
                    );
                }
            });
        }
    });

    let mut groups = out_groups.into_inner();
    groups.sort_by(|a, b| {
        b.reclaimable_bytes
            .cmp(&a.reclaimable_bytes)
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    // Cap returned groups to top 150 heaviest so UI stays snappy.
    groups.truncate(150);
    groups
}

/// Full cross-drive scan combining Level 1 (Global Caches across profiles/drives)
/// and Level 2 (Project/Worktree duplicate packages with NTFS hardlink deduplication).
pub fn scan_package_duplicates(roots: &[PathBuf]) -> PackageDuplicateReport {
    scan_package_duplicates_with_progress(roots, &CancellationToken::new(), |_| {})
}

/// Streaming, cancellable version of [`scan_package_duplicates`] with 150 ms live progress ticks.
pub fn scan_package_duplicates_with_progress<F>(
    roots: &[PathBuf],
    cancel: &CancellationToken,
    mut on_progress: F,
) -> PackageDuplicateReport
where
    F: FnMut(PackageDuplicateProgress),
{
    let tracker = Arc::new(PkgScanState::new());
    let tracker_work = Arc::clone(&tracker);
    let tracker_tick = Arc::clone(&tracker);
    let roots_owned = roots.to_vec();

    let report = run_with_ticks(
        move || {
            let platform = get_platform();
            let profiles = discover_user_profiles();
            let drive_roots: Vec<PathBuf> = platform
                .list_volumes()
                .unwrap_or_default()
                .into_iter()
                .filter(|v| !v.is_removable)
                .map(|v| PathBuf::from(v.mount_point))
                .collect();

            let scan_roots: Vec<PathBuf> = if roots_owned.is_empty() {
                drive_roots.clone()
            } else {
                roots_owned
            };

            let global_cache_groups = scan_global_cache_duplicates_cancel(
                &profiles,
                &drive_roots,
                5 * 1024 * 1024,
                cancel,
                Some(&tracker_work),
            );
            let project_package_groups = if cancel.is_cancelled() {
                Vec::new()
            } else {
                scan_project_package_duplicates_parallel(
                    &scan_roots,
                    &platform,
                    1024 * 1024,
                    5,
                    cancel,
                    Some(&tracker_work),
                )
            };

            let total_global_wasted_bytes =
                global_cache_groups.iter().map(|g| g.wasted_bytes).sum();
            let total_project_reclaimable_bytes = project_package_groups
                .iter()
                .map(|g| g.reclaimable_bytes)
                .sum();

            PackageDuplicateReport {
                global_cache_groups,
                project_package_groups,
                total_global_wasted_bytes,
                total_project_reclaimable_bytes,
                scanned_roots: scan_roots
                    .into_iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect(),
            }
        },
        || {
            on_progress(tracker_tick.snapshot());
        },
    );

    on_progress(tracker.snapshot());
    report
}

/// Moves validated duplicate package/cache folders safely to the OS Recycle Bin.
pub fn clean_duplicate_package_paths(paths: &[String]) -> PackageCleanResult {
    let platform = get_platform();
    let mut res = PackageCleanResult::default();
    for raw in paths {
        let p = PathBuf::from(raw);
        if !p.exists() || is_link_or_reparse_point(&p) {
            res.skipped_count += 1;
            continue;
        }
        if crate::cleanup::protected_paths::ProtectedPathRegistry::is_protected_lexical(&p) {
            res.skipped_count += 1;
            res.errors.push(format!("Refused protected path: {}", raw));
            continue;
        }
        let lower = raw.to_ascii_lowercase();
        let allowed = lower.contains("node_modules")
            || lower.ends_with("\\target")
            || lower.ends_with("\\.venv")
            || lower.ends_with("\\venv")
            || lower.contains("npm-cache")
            || lower.contains("pnpm")
            || lower.contains("ms-playwright")
            || lower.contains("uv\\cache")
            || lower.contains("uv_cache")
            || lower.contains("pip\\cache")
            || lower.contains(".cargo")
            || lower.contains(".gradle\\caches")
            || lower.contains(".nuget\\packages");
        if !allowed {
            res.skipped_count += 1;
            res.errors.push(format!(
                "Path is not a recognised package/cache duplicate: {}",
                raw
            ));
            continue;
        }
        let size = dir_size_no_links(&p);
        match platform.trash_path(&p) {
            Ok(()) => {
                res.cleaned_count += 1;
                res.freed_bytes = res.freed_bytes.saturating_add(size);
            }
            Err(e) => {
                res.skipped_count += 1;
                res.errors.push(format!("{}: {}", raw, e));
            }
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_duplicated_global_caches_across_profiles_and_drives() {
        let tmp = tempfile::tempdir().unwrap();
        let p1 = tmp.path().join("UserMain");
        let p2 = tmp.path().join("Profile_acc1");
        let drive_g = tmp.path().join("DriveG");

        std::fs::create_dir_all(p1.join(".cargo")).unwrap();
        std::fs::create_dir_all(p2.join(".cargo")).unwrap();
        std::fs::create_dir_all(drive_g.join(".cargo")).unwrap();
        std::fs::write(p1.join(".cargo/a.crate"), vec![0u8; 4096]).unwrap();
        std::fs::write(p2.join(".cargo/b.crate"), vec![0u8; 2048]).unwrap();
        std::fs::write(drive_g.join(".cargo/c.crate"), vec![0u8; 1024]).unwrap();

        let profiles = vec![
            ("MainUser".to_string(), p1),
            ("Profile/acc1".to_string(), p2),
        ];
        let groups = scan_global_cache_duplicates_in(&profiles, &[drive_g], 512);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].tool_id, "cargo");
        assert_eq!(groups[0].instances.len(), 3);
        // Wasted = (4096 + 2048 + 1024) - max(4096) = 3072
        assert_eq!(groups[0].wasted_bytes, 3072);
    }

    #[test]
    fn detects_duplicate_node_modules_and_rust_targets_and_deduplicates_hardlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_a = tmp.path().join("worktree-a");
        let proj_b = tmp.path().join("worktree-b");

        // 1. Real duplicated npm package (distinct physical files)
        let lodash_a = proj_a.join("node_modules/lodash");
        let lodash_b = proj_b.join("node_modules/lodash");
        std::fs::create_dir_all(&lodash_a).unwrap();
        std::fs::create_dir_all(&lodash_b).unwrap();
        std::fs::write(proj_a.join("package.json"), r#"{"name":"a"}"#).unwrap();
        std::fs::write(proj_b.join("package.json"), r#"{"name":"b"}"#).unwrap();
        std::fs::write(
            lodash_a.join("package.json"),
            r#"{"name":"lodash","version":"4.17.21"}"#,
        )
        .unwrap();
        std::fs::write(
            lodash_b.join("package.json"),
            r#"{"name":"lodash","version":"4.17.21"}"#,
        )
        .unwrap();
        std::fs::write(lodash_a.join("index.js"), vec![1u8; 8192]).unwrap();
        std::fs::write(lodash_b.join("index.js"), vec![1u8; 8192]).unwrap();

        // 2. Hardlinked npm package (like pnpm store hardlinks -> 0 reclaimable bytes!)
        let hl_a = proj_a.join("node_modules/zod");
        let hl_b = proj_b.join("node_modules/zod");
        std::fs::create_dir_all(&hl_a).unwrap();
        std::fs::create_dir_all(&hl_b).unwrap();
        std::fs::write(
            hl_a.join("package.json"),
            r#"{"name":"zod","version":"3.23.0"}"#,
        )
        .unwrap();
        std::fs::write(hl_a.join("lib.js"), vec![2u8; 8192]).unwrap();
        std::fs::hard_link(hl_a.join("package.json"), hl_b.join("package.json")).unwrap();
        std::fs::hard_link(hl_a.join("lib.js"), hl_b.join("lib.js")).unwrap();

        // 3. Duplicate Rust target/ across two worktrees of the same crate
        std::fs::write(
            proj_a.join("Cargo.toml"),
            "[package]\nname = \"demo-app\"\n",
        )
        .unwrap();
        std::fs::write(
            proj_b.join("Cargo.toml"),
            "[package]\nname = \"demo-app\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(proj_a.join("target/debug")).unwrap();
        std::fs::create_dir_all(proj_b.join("target/debug")).unwrap();
        std::fs::write(proj_a.join("target/debug/app.exe"), vec![3u8; 16384]).unwrap();
        std::fs::write(proj_b.join("target/debug/app.exe"), vec![3u8; 16384]).unwrap();

        let platform = get_platform();
        let groups =
            scan_project_package_duplicates_in(&[tmp.path().to_path_buf()], &platform, 1024, 5);

        let lodash = groups
            .iter()
            .find(|g| g.display_name == "lodash@4.17.21")
            .unwrap();
        assert!(lodash.reclaimable_bytes >= 8192);
        assert!(!lodash.all_hardlinked);

        let zod = groups
            .iter()
            .find(|g| g.display_name == "zod@3.23.0")
            .unwrap();
        assert_eq!(
            zod.reclaimable_bytes, 0,
            "hardlinked copies must report 0 reclaimable bytes"
        );
        assert!(zod.all_hardlinked);

        let rust_target = groups
            .iter()
            .find(|g| g.ecosystem == "Rust target/")
            .unwrap();
        assert_eq!(rust_target.reclaimable_bytes, 16384);
    }
}
