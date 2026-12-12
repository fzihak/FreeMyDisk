use freemydisk_core::applications::{ApplicationService, InstalledAppInfo, ProcessController};
use freemydisk_core::cleanup::cleaners::{
    AiModelAnalyzer, AiModelInfo, CondaCacheInfo, CondaCleaner, RustToolchainCleaner,
    RustToolchainScanResult,
};
use freemydisk_core::cleanup::disposal::{DisposalEngine, DisposalItemResult, DisposalSummary};
use freemydisk_core::cleanup::plan::CleanupPlan;
use freemydisk_core::cleanup::rule_engine::{RuleEngine, RuleScanSummary};
use freemydisk_core::filesystem::journal::{CrashRecoveryJournal, JournalRecord};
use freemydisk_core::optimization::{OptimizationOverview, OptimizationService};
use freemydisk_core::privacy::{PrivacyScanResult, PrivacyService};
use freemydisk_core::shared::progress::AppScanProgress;
use freemydisk_core::startup::{StartupItem, StartupService};
use freemydisk_core::storage::analyzer::{StorageAnalyzer, StorageTreeNode};
use freemydisk_core::storage::duplicates::{
    DuplicateDetector, DuplicateGroup, DuplicateScanResult,
};
use freemydisk_core::storage::heavy_folders::{HeavyFoldersScanResult, HeavyFoldersScanner};
use freemydisk_core::storage::large_files::{LargeFilesScanResult, LargeFilesScanner};
use freemydisk_core::system_maintenance::{MaintenanceResult, MaintenanceService, MaintenanceTask};
use freemydisk_platform::{
    get_platform, PlatformApplications, PlatformFilesystem, PlatformRebootQueue, StorageVolumeInfo,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

mod services;
mod state;
use services::application_icon::{ApplicationIcon, ApplicationIconService};
use state::{JournalState, OperationGuard, OperationRegistry, RuleScanCache, PANIC_JOURNAL};

/// Trims the physical memory working set for both FreeMyDisk and any child processes
/// (such as WebView2 renderer/GPU processes), purging inactive pages back to Windows.
#[cfg(target_os = "windows")]
pub fn trim_process_working_set() {
    use std::collections::HashSet;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA,
    };

    unsafe {
        // 1. Trim host process working set
        let current_handle = GetCurrentProcess();
        K32EmptyWorkingSet(current_handle);

        // 2. Identify all descendant processes (WebView2 browser, renderers, GPU, etc.)
        let current_pid = std::process::id();
        let mut app_pids = HashSet::new();
        app_pids.insert(current_pid);

        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot != INVALID_HANDLE_VALUE {
            let mut entries = Vec::new();
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

            if Process32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    entries.push((entry.th32ProcessID, entry.th32ParentProcessID));
                    if Process32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);

            // Expand descendant PIDs (up to 3 levels)
            for _ in 0..3 {
                let mut added = false;
                for (pid, parent_pid) in &entries {
                    if app_pids.contains(parent_pid) && !app_pids.contains(pid) {
                        app_pids.insert(*pid);
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }

            // Trim working set for all child processes
            for pid in app_pids {
                if pid != current_pid {
                    let child_h =
                        OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
                    if !child_h.is_null() && child_h != INVALID_HANDLE_VALUE {
                        K32EmptyWorkingSet(child_h);
                        CloseHandle(child_h);
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn trim_process_working_set() {}

#[tauri::command]
fn trim_process_memory() {
    trim_process_working_set();
}

#[tauri::command]
fn get_virtualization_overview() -> freemydisk_core::virtualization::VirtualizationOverview {
    freemydisk_core::virtualization::get_virtualization_overview()
}

#[tauri::command]
#[allow(non_snake_case)]
async fn compact_wsl_distribution(
    distro_name: Option<String>,
    distroName: Option<String>,
    confirm_shutdown: Option<bool>,
    confirmShutdown: Option<bool>,
) -> Result<freemydisk_core::virtualization::CompactionResult, String> {
    let name = distro_name.or(distroName).unwrap_or_default();
    if name.trim().is_empty() {
        return Err("WSL distribution name cannot be empty".to_string());
    }
    // Compaction runs `wsl --shutdown`, which stops every distribution and
    // Docker Desktop's WSL engine. It only runs after the user confirmed that.
    if !confirm_shutdown.or(confirmShutdown).unwrap_or(false) {
        return Err(
            "Compacting shuts down all of WSL. Confirm the shutdown before compacting.".to_string(),
        );
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        freemydisk_core::virtualization::WslManager::compact_distribution(name.trim())
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn docker_prune(prune_type: String) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        freemydisk_core::virtualization::DockerManager::prune(&prune_type).map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

/// Leftover paths and registry keys returned by leftover scans in this session.
/// Cleanup only accepts these, so the webview cannot ask for arbitrary deletions.
#[derive(Default, Clone)]
pub struct LeftoverScanRegistry(Arc<Mutex<HashSet<String>>>);

impl LeftoverScanRegistry {
    fn record<'a>(&self, items: impl Iterator<Item = &'a str>) {
        let mut set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        set.extend(items.map(|i| i.trim().to_lowercase()));
    }

    fn record_groups(&self, groups: &[freemydisk_core::applications::LeftoverGroup]) {
        self.record(
            groups
                .iter()
                .flat_map(|g| g.items.iter().map(|i| i.path_or_key.as_str())),
        );
    }

    /// Splits requested items into those produced by a scan and the rest.
    fn partition(&self, requested: &[String]) -> (Vec<String>, Vec<String>) {
        let set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        requested
            .iter()
            .cloned()
            .partition(|r| set.contains(&r.trim().to_lowercase()))
    }

    fn forget<'a>(&self, items: impl Iterator<Item = &'a String>) {
        let mut set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for item in items {
            set.remove(&item.trim().to_lowercase());
        }
    }
}

/// Paths one kind of scan returned in this session. Commands that remove files
/// found by that scan only accept these, so the webview cannot ask for an
/// arbitrary path to be removed (and, if trashing it fails, deleted for good).
#[derive(Default, Clone)]
pub struct ScannedPathSet(Arc<Mutex<HashSet<String>>>);

impl ScannedPathSet {
    fn key(path: &Path) -> String {
        freemydisk_core::shared::paths::normalize_path(path)
            .to_string_lossy()
            .to_lowercase()
    }

    fn record<'a>(&self, paths: impl Iterator<Item = &'a Path>) {
        let mut set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        set.extend(paths.map(Self::key));
    }

    /// Splits requested paths into those a scan returned and the rest.
    fn partition(&self, requested: Vec<String>) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        requested
            .into_iter()
            .map(PathBuf::from)
            .partition(|p| set.contains(&Self::key(p)))
    }

    /// Drops paths that were removed, so they cannot be requested again.
    fn forget_removed<'a>(&self, results: impl Iterator<Item = &'a DisposalItemResult>) {
        let mut set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for r in results.filter(|r| r.success) {
            set.remove(&Self::key(&r.path));
        }
    }
}

/// Files returned by large-file scans.
#[derive(Default, Clone)]
pub struct LargeFileScanRegistry(ScannedPathSet);

/// Folders returned by project-artifact scans.
#[derive(Default, Clone)]
pub struct ArtifactScanRegistry(ScannedPathSet);

const NOT_IN_SCAN: &str = "Not found by the last scan. Scan again before removing it.";

/// Adds a "rejected" result for each path that no scan returned.
fn add_unscanned(summary: &mut DisposalSummary, unknown: Vec<PathBuf>) {
    if !unknown.is_empty() {
        log::warn!(
            "Rejected {} path(s) that were not produced by a scan",
            unknown.len()
        );
    }
    summary.total_requested_items += unknown.len();
    summary.failed_items += unknown.len();
    summary
        .results
        .extend(unknown.into_iter().map(|path| DisposalItemResult {
            path,
            success: false,
            bytes_freed: 0,
            route_used: "rejected".to_string(),
            error: Some(NOT_IN_SCAN.to_string()),
        }));
}

/// Paths whose move to the Recycle Bin failed during this session.
/// Permanent deletion is only accepted for these paths, so the webview cannot
/// request permanent deletion of an arbitrary location.
#[derive(Default, Clone)]
pub struct FailedTrashRegistry(Arc<Mutex<HashSet<PathBuf>>>);

impl FailedTrashRegistry {
    fn key(path: &Path) -> PathBuf {
        PathBuf::from(
            freemydisk_core::shared::paths::normalize_path(path)
                .to_string_lossy()
                .to_lowercase(),
        )
    }

    fn record_item(&self, result: &DisposalItemResult) {
        let mut set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let key = Self::key(&result.path);
        if result.success {
            set.remove(&key);
        } else if result.route_used == "trash" {
            set.insert(key);
        }
    }

    fn record_summary(&self, summary: &DisposalSummary) {
        for result in &summary.results {
            self.record_item(result);
        }
    }

    fn contains(&self, path: &Path) -> bool {
        let set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        set.contains(&Self::key(path))
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RecoveryStatus {
    pub has_interrupted: bool,
    pub interrupted_count: usize,
}

/// Converts an internal error into the message the UI shows. The full text goes to
/// the log; the user's name, profile path and machine name are removed from what is
/// returned, and crashes inside a task are reported without internal details.
fn ipc_error(e: impl std::fmt::Display) -> String {
    let raw = e.to_string();
    log::warn!("Command failed: {}", raw);
    if raw.starts_with("task ") && (raw.contains("panicked") || raw.contains("cancelled")) {
        return "An unexpected error occurred. Details were written to the log.".to_string();
    }
    freemydisk_core::filesystem::crash_report::sanitize_diagnostic_text(&raw)
}

fn get_journal(app: &AppHandle) -> Result<CrashRecoveryJournal, String> {
    app.state::<JournalState>().0.clone()
}

fn begin_operation(app: &AppHandle, kind: &str) -> OperationGuard {
    app.state::<OperationRegistry>().begin(kind)
}

fn get_lock_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let app_dir = app.path().app_data_dir().map_err(ipc_error)?;
    let lock_dir = app_dir.join("locks");
    let _ = std::fs::create_dir_all(&lock_dir);
    Ok(lock_dir)
}

const BUSY_MESSAGE: &str = "Another cleanup is running. Try again when it finishes.";

/// Takes the cross-process disposal lock shared with the CLI. `None` when another
/// process is disposing of files right now.
fn try_disposal_lock(app: &AppHandle) -> Option<Box<dyn std::any::Any + Send + Sync>> {
    let lock_path = get_lock_dir(app).ok()?.join("freemydisk_disposal.lock");
    get_platform().acquire_cross_process_lock(&lock_path).ok()
}

#[tauri::command]
fn get_recovery_status(app: AppHandle) -> Result<RecoveryStatus, String> {
    let journal = get_journal(&app)?;
    let in_flight = journal.list_in_flight().map_err(ipc_error)?;

    Ok(RecoveryStatus {
        has_interrupted: !in_flight.is_empty(),
        interrupted_count: in_flight.len(),
    })
}

#[tauri::command]
fn acknowledge_recovery_banner(app: AppHandle) -> Result<(), String> {
    let journal = get_journal(&app)?;
    journal.acknowledge_in_flight().map_err(ipc_error)?;
    Ok(())
}

#[tauri::command]
async fn get_cleanup_history(
    app: AppHandle,
    limit: Option<usize>,
) -> Result<Vec<JournalRecord>, String> {
    let journal = get_journal(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        journal
            .list_recent_history(limit.unwrap_or(100))
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn clear_cleanup_history(app: AppHandle) -> Result<usize, String> {
    let journal = get_journal(&app)?;
    tauri::async_runtime::spawn_blocking(move || journal.clear_history().map_err(ipc_error))
        .await
        .map_err(ipc_error)?
}

/// Writes the app's `log` output to `%LOCALAPPDATA%\FreeMyDisk\logs\freemydisk.log`,
/// next to `frontend_errors.log`, so a failed cleanup can be diagnosed from the
/// log instead of the journal database. The file is rotated at 2 MB and one old
/// file is kept. Debug builds also print to the terminal.
fn log_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

    let file_target = match std::env::var_os("LOCALAPPDATA") {
        Some(dir) => TargetKind::Folder {
            path: std::path::PathBuf::from(dir)
                .join("FreeMyDisk")
                .join("logs"),
            file_name: Some("freemydisk".to_string()),
        },
        None => TargetKind::LogDir {
            file_name: Some("freemydisk".to_string()),
        },
    };

    let mut builder = tauri_plugin_log::Builder::new()
        .clear_targets()
        .target(Target::new(file_target))
        .level(log::LevelFilter::Info)
        .max_file_size(2 * 1024 * 1024)
        .rotation_strategy(RotationStrategy::KeepOne);
    if cfg!(debug_assertions) {
        builder = builder.target(Target::new(TargetKind::Stdout));
    }
    builder.build()
}

#[tauri::command]
fn log_frontend_exception(error: String, stack: Option<String>) -> Result<(), String> {
    log::error!("Frontend Exception: {} | Stack: {:?}", error, stack);
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let log_dir = std::path::PathBuf::from(local_app_data)
            .join("FreeMyDisk")
            .join("logs");
        let _ = std::fs::create_dir_all(&log_dir);
        let log_file = log_dir.join("frontend_errors.log");
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_file)
        {
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(f, "[{}] Error: {} | Stack: {:?}", timestamp, error, stack);
        }
    }
    Ok(())
}

#[tauri::command]
async fn remediate_interrupted_session(
    app: AppHandle,
) -> Result<Vec<freemydisk_core::filesystem::journal::RemediationResult>, String> {
    let journal = get_journal(&app)?;
    let lock = try_disposal_lock(&app).ok_or_else(|| BUSY_MESSAGE.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = lock;
        journal.remediate_staged_crashes().map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

fn list_pending_reboot_deletions(
) -> Result<Vec<freemydisk_platform::traits::PendingRebootDeletion>, String> {
    let platform = get_platform();
    platform.list_pending_deletions().map_err(ipc_error)
}

fn cancel_pending_reboot_deletion(path: String) -> Result<(), String> {
    let platform = get_platform();
    platform
        .cancel_pending_deletion(&PathBuf::from(path))
        .map_err(ipc_error)
}

#[tauri::command]
async fn scan_cleanup_rules(app: AppHandle) -> Result<Vec<RuleScanSummary>, String> {
    let operation = begin_operation(&app, "cleanup");
    let cancel = operation.token();
    let scan_cache = app.state::<RuleScanCache>().inner().clone();
    let app_dir = app.path().app_data_dir().map_err(ipc_error)?;
    let app_emitter = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        let mut engine = RuleEngine::new();
        let custom_rules_dir = app_dir.join("custom_rules");
        let _ = engine.load_custom_rules_from_dir(&custom_rules_dir);

        let app_emit_cb = app_emitter.clone();
        let mut summaries = engine
            .scan_all_with_progress(&cancel, |rule_name, completed, total, bytes_found| {
                let pct = ((completed * 100) / total.max(1)).clamp(1, 100) as u8;
                let _ = app_emit_cb.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "cleanup".to_string(),
                        stage: format!("Scanning Rule {}/{}: {}", completed, total, rule_name),
                        percent: pct,
                        items_scanned: completed as u64,
                        current_path: rule_name.to_string(),
                        bytes_found,
                        is_complete: completed >= total,
                    },
                );
            })
            .map_err(ipc_error)?;

        // 1. Incorporate Windows Recycle Bin directly as a first-class system cleanup rule
        #[cfg(target_os = "windows")]
        {
            use freemydisk_platform::windows::maintenance::WindowsSystemMaintenanceHandler;
            if let Ok((bin_bytes, bin_count)) = WindowsSystemMaintenanceHandler::query_recycle_bin()
            {
                if bin_bytes > 0 || bin_count > 0 {
                    summaries.insert(
                        0,
                        RuleScanSummary {
                            rule_id: "windows_recycle_bin".to_string(),
                            rule_name: "Windows Recycle Bin".to_string(),
                            category: "system".to_string(),
                            risk: "safe".to_string(),
                            verified_rebuildable: true,
                            default_action: "permanent".to_string(),
                            // Emptying the Recycle Bin destroys files the user deleted
                            // earlier, so it is never selected automatically.
                            default_selected: false,
                            total_bytes: bin_bytes,
                            total_items: bin_count as usize,
                            candidates: Vec::new(),
                            is_locked_by_process: false,
                            locking_process_name: None,
                            locking_processes: Vec::new(),
                            all_candidates: Vec::new(),
                        },
                    );
                }
            }
        }

        // 2. Correlate with active running processes
        let platform = get_platform();
        if let Ok(procs) = platform.list_running_processes() {
            let proc_set: std::collections::HashSet<String> =
                procs.into_iter().map(|p| p.name.to_lowercase()).collect();
            for s in &mut summaries {
                if let Some(lock_name) = s
                    .locking_processes
                    .iter()
                    .find(|name| proc_set.contains(&name.to_lowercase()))
                {
                    s.is_locked_by_process = true;
                    s.locking_process_name = Some(lock_name.clone());
                }
            }
        }

        scan_cache.replace(
            summaries
                .iter_mut()
                .map(|s| (s.rule_id.clone(), std::mem::take(&mut s.all_candidates)))
                .collect(),
        );

        let total_bytes: u64 = summaries.iter().map(|s| s.total_bytes).sum();
        let _ = app_emitter.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "cleanup".to_string(),
                stage: "Cleanup scan completed".to_string(),
                percent: 100,
                items_scanned: summaries.len() as u64,
                current_path: String::new(),
                bytes_found: total_bytes,
                is_complete: true,
            },
        );

        trim_process_working_set();
        Ok(summaries)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn close_locking_process(
    process_name: Option<String>,
    processName: Option<String>,
) -> Result<bool, String> {
    let name = process_name
        .or(processName)
        .ok_or_else(|| "Missing process name".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        if let Ok(procs) = platform.list_running_processes() {
            let target = name.to_lowercase();
            let mut closed_any = false;
            for p in procs {
                if p.name.to_lowercase() == target
                    && ProcessController::graceful_terminate(p.pid, &p.name).unwrap_or(false)
                {
                    closed_any = true;
                }
            }
            Ok(closed_any)
        } else {
            Err("Failed to query running processes".to_string())
        }
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn close_all_locking_processes(
    process_names: Option<Vec<String>>,
    processNames: Option<Vec<String>>,
) -> Result<usize, String> {
    let targets = process_names.or(processNames).unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        if let Ok(procs) = platform.list_running_processes() {
            let target_set: std::collections::HashSet<String> =
                targets.into_iter().map(|n| n.to_lowercase()).collect();
            let mut closed_count = 0;
            for p in procs {
                if target_set.contains(&p.name.to_lowercase())
                    && ProcessController::graceful_terminate(p.pid, &p.name).unwrap_or(false)
                {
                    closed_count += 1;
                }
            }
            Ok(closed_count)
        } else {
            Err("Failed to query running processes".to_string())
        }
    })
    .await
    .map_err(ipc_error)?
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CleanupPlanInput {
    #[serde(alias = "rule_ids")]
    rule_ids: Option<Vec<String>>,
    #[serde(default, alias = "dry_run")]
    dry_run: Option<bool>,
    #[serde(default, alias = "force_permanent")]
    force_permanent: Option<bool>,
    #[serde(default, alias = "always_trash")]
    always_trash: Option<bool>,
    #[serde(default, alias = "close_locking_apps")]
    close_locking_apps: Option<bool>,
    /// Leave items that need administrator rights alone when the app is not
    /// elevated, reporting them as skipped instead of failed.
    #[serde(default, alias = "skip_admin_paths")]
    skip_admin_paths: Option<bool>,
}

/// Message shown for items left alone because they need administrator rights.
const NEEDS_ADMIN_REASON: &str = "needs_administrator";

#[tauri::command]
#[allow(non_snake_case)]
async fn execute_cleanup_rules(
    app: AppHandle,
    rule_ids: Option<Vec<String>>,
    ruleIds: Option<Vec<String>>,
    always_trash: Option<bool>,
    alwaysTrash: Option<bool>,
    plan: Option<CleanupPlanInput>,
) -> Result<DisposalSummary, String> {
    let operation = begin_operation(&app, "disposal");
    let cancel = operation.token();
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let scan_cache = app.state::<RuleScanCache>().inner().clone();
    let journal = get_journal(&app)?;

    let effective_rule_ids = if let Some(ids) = rule_ids.or(ruleIds) {
        ids
    } else if let Some(p) = &plan {
        p.rule_ids.clone().unwrap_or_default()
    } else {
        Vec::new()
    };
    if effective_rule_ids.is_empty() {
        return Err("Select at least one cleanup rule.".to_string());
    }

    let effective_always_trash = if let Some(at) = always_trash.or(alwaysTrash) {
        at
    } else if let Some(p) = &plan {
        if let Some(at) = p.always_trash {
            at
        } else if let Some(fp) = p.force_permanent {
            !fp
        } else {
            true
        }
    } else {
        true
    };

    let is_dry_run = plan.as_ref().and_then(|p| p.dry_run).unwrap_or(false);
    // Closing other apps can lose their unsaved work, so it only happens on request.
    let should_close_apps = !is_dry_run
        && plan
            .as_ref()
            .and_then(|p| p.close_locking_apps)
            .unwrap_or(false);

    // Dispose of exactly what the last scan found. Anything created since, or never
    // shown to the user, is left alone.
    let candidates = if is_dry_run {
        scan_cache.peek(&effective_rule_ids)
    } else {
        scan_cache.take(&effective_rule_ids).map_err(|missing| {
            format!(
                "Scan again before cleaning: {} selected rule(s) have no current scan results.",
                missing.len()
            )
        })?
    };
    // Without administrator rights, items under Windows folders can only fail
    // (Access is denied), so they are reported as needing administrator instead
    // of being tried. Callers may still ask for them explicitly.
    let skip_admin = plan
        .as_ref()
        .and_then(|p| p.skip_admin_paths)
        .unwrap_or(true)
        && !is_app_elevated();
    let (candidates, admin_skipped): (Vec<_>, Vec<_>) = if skip_admin {
        candidates.into_iter().partition(|c| {
            !freemydisk_core::system_maintenance::rescue::path_requires_admin(&c.path)
        })
    } else {
        (candidates, Vec::new())
    };
    let empty_recycle_bin = effective_rule_ids
        .iter()
        .any(|id| id == "windows_recycle_bin");
    let custom_rules_dir = app
        .path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("custom_rules"));

    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        let platform = get_platform();

        if is_dry_run {
            #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
            let mut results: Vec<DisposalItemResult> = candidates
                .iter()
                .map(|c| DisposalItemResult {
                    path: c.path.clone(),
                    success: true,
                    bytes_freed: c.size_bytes,
                    route_used: "dry_run".to_string(),
                    error: None,
                })
                .collect();

            #[cfg(target_os = "windows")]
            if empty_recycle_bin {
                use freemydisk_platform::windows::maintenance::WindowsSystemMaintenanceHandler;
                if let Ok((bin_bytes, _)) = WindowsSystemMaintenanceHandler::query_recycle_bin() {
                    results.insert(
                        0,
                        DisposalItemResult {
                            path: recycle_bin_path(),
                            success: true,
                            bytes_freed: bin_bytes,
                            route_used: "dry_run".to_string(),
                            error: None,
                        },
                    );
                }
            }

            let total_items = results.len();
            let total_bytes = results.iter().map(|r| r.bytes_freed).sum();
            trim_process_working_set();
            return Ok(DisposalSummary {
                session_id: "dry-run-simulation".to_string(),
                total_freed_bytes: total_bytes,
                successful_items: total_items,
                failed_items: 0,
                skipped_items: 0,
                recycled_bytes: 0,
                total_requested_items: total_items,
                results,
                failed_trash_paths: Vec::new(),
            });
        }

        if should_close_apps {
            let mut closed_any = false;
            let mut engine = RuleEngine::new();
            if let Some(dir) = &custom_rules_dir {
                let _ = engine.load_custom_rules_from_dir(dir);
            }
            let locking: std::collections::HashSet<String> = engine
                .rules()
                .iter()
                .filter(|r| effective_rule_ids.contains(&r.rule.id))
                .flat_map(|r| r.rule.locking_processes.iter().map(|n| n.to_lowercase()))
                .collect();
            if let Ok(procs) = platform.list_running_processes() {
                for p in procs
                    .iter()
                    .filter(|p| locking.contains(&p.name.to_lowercase()))
                {
                    if ProcessController::graceful_terminate(p.pid, &p.name).unwrap_or(false) {
                        closed_any = true;
                    }
                }
            }
            if closed_any {
                // Give Windows a moment to release locks on memory-mapped cache files.
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }

        // Emptying the bin is a disposal too: hold the shared lock so it never
        // runs while the CLI is cleaning. The lock is released before the plan
        // below takes it again.
        let recycle_bin_result = if empty_recycle_bin {
            let lock_path = lock_dir.join("freemydisk_disposal.lock");
            match platform.acquire_cross_process_lock(&lock_path) {
                Ok(_lock) => empty_recycle_bin_journaled(&journal),
                Err(_) => Some(DisposalItemResult {
                    path: recycle_bin_path(),
                    success: false,
                    bytes_freed: 0,
                    route_used: "permanent".to_string(),
                    error: Some("Another cleanup is running.".to_string()),
                }),
            }
        } else {
            None
        };

        let plan = CleanupPlan::from_candidates(candidates);
        let app_emit_cb = app.clone();
        let mut summary = DisposalEngine::execute_plan_with_progress(
            &plan.items,
            &platform,
            &journal,
            &lock_dir,
            effective_always_trash,
            &cancel,
            |idx, total, path, bytes_freed| {
                let pct = ((idx * 100) / total.max(1)).clamp(1, 100) as u8;
                let _ = app_emit_cb.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "disposal".to_string(),
                        stage: format!("Disposing item {} of {}", idx, total),
                        percent: pct,
                        items_scanned: idx as u64,
                        current_path: path.to_string_lossy().to_string(),
                        bytes_found: bytes_freed,
                        is_complete: idx >= total,
                    },
                );
            },
        )
        .map_err(ipc_error)?;

        if let Some(result) = recycle_bin_result {
            summary.total_freed_bytes += result.bytes_freed;
            summary.total_requested_items += 1;
            if result.success {
                summary.successful_items += 1;
            } else {
                summary.failed_items += 1;
            }
            summary.results.insert(0, result);
        }

        summary.total_requested_items += admin_skipped.len();
        summary.skipped_items += admin_skipped.len();
        summary
            .results
            .extend(admin_skipped.into_iter().map(|c| DisposalItemResult {
                path: c.path,
                success: false,
                bytes_freed: 0,
                route_used: "skipped".to_string(),
                error: Some(NEEDS_ADMIN_REASON.to_string()),
            }));

        // TRIM the drives that were actually cleaned, not only C:.
        if summary.total_freed_bytes >= 5 * 1024 * 1024 * 1024 {
            let drives: std::collections::BTreeSet<char> = summary
                .results
                .iter()
                .filter(|r| r.bytes_freed > 0)
                .filter_map(|r| freemydisk_platform::storage_optim::drive_letter_of(&r.path))
                .collect();
            for drive in drives {
                freemydisk_platform::storage_optim::trigger_background_trim_if_ssd(drive);
            }
        }
        let _ = platform.refresh_shell();

        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "disposal".to_string(),
                stage: "Disposal completed".to_string(),
                percent: 100,
                items_scanned: summary.successful_items as u64,
                current_path: String::new(),
                bytes_found: summary.total_freed_bytes,
                is_complete: true,
            },
        );

        trim_process_working_set();
        Ok(summary)
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref r) = res {
        failed_trash.record_summary(r);
    }
    res
}

/// Root of the Windows drive (for example `C:\`), the default scan target.
fn system_drive_root() -> String {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    format!(r"{}\", drive.trim_end_matches('\\'))
}

fn recycle_bin_path() -> PathBuf {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    PathBuf::from(format!(r"{}\$Recycle.Bin", drive.trim_end_matches('\\')))
}

/// Empties the Recycle Bin, records it in the journal and reports only the bytes
/// that actually left the bin.
#[cfg(target_os = "windows")]
fn empty_recycle_bin_journaled(journal: &CrashRecoveryJournal) -> Option<DisposalItemResult> {
    use freemydisk_platform::windows::maintenance::WindowsSystemMaintenanceHandler;

    let path = recycle_bin_path();
    let session_id = format!("recycle-bin-{}", uuid::Uuid::new_v4());
    let journal_id = journal
        .write_intent(&session_id, &path, None, "empty_recycle_bin")
        .ok();

    let before = WindowsSystemMaintenanceHandler::query_recycle_bin()
        .map(|(b, _)| b)
        .unwrap_or(0);
    let outcome = freemydisk_platform::windows::recycle_bin::empty_fast(|_| {});
    let after = WindowsSystemMaintenanceHandler::query_recycle_bin()
        .map(|(b, _)| b)
        .unwrap_or(before);
    let freed = before.saturating_sub(after);
    let success = outcome.is_ok() && after == 0;
    let hresult: i32 = if success { 0 } else { -1 };

    if let Some(id) = journal_id {
        let _ = if success {
            journal.mark_completed(id)
        } else {
            journal.mark_failed(id, &format!("hresult_0x{:08X}", hresult as u32))
        };
    }

    Some(DisposalItemResult {
        path,
        success,
        bytes_freed: freed,
        route_used: "permanent".to_string(),
        error: (!success).then(|| "The Recycle Bin could not be emptied.".to_string()),
    })
}

#[cfg(not(target_os = "windows"))]
fn empty_recycle_bin_journaled(_journal: &CrashRecoveryJournal) -> Option<DisposalItemResult> {
    None
}

#[tauri::command]
async fn retry_failed_trash(app: AppHandle, path: String) -> Result<DisposalItemResult, String> {
    let operation = begin_operation(&app, "disposal");
    let cancel = operation.token();
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let lock_dir = get_lock_dir(&app)?;
    let pb = PathBuf::from(&path);
    // Same rule as force_delete_permanently: only items whose trash failed.
    if !failed_trash.contains(&pb) {
        return Err(
            "Retry is only available for items that could not be moved to the Recycle Bin."
                .to_string(),
        );
    }
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();

        let is_dir = pb.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false);
        let size = freemydisk_core::cleanup::disposal::measure_size(&pb);
        let canon = freemydisk_core::shared::paths::normalize_path(&pb);

        let item = freemydisk_core::cleanup::plan::CleanupPlanItem {
            original_path: pb,
            canonical_path: canon,
            size_bytes: size,
            is_dir,
            matched_rules: vec!["retry_trash".to_string()],
            default_action: "trash".to_string(),
            verified_rebuildable: false,
            protect_subpaths: Vec::new(),
            risk: "safe".to_string(),
        };

        let summary =
            DisposalEngine::execute_plan(&[item], &platform, &journal, &lock_dir, true, &cancel)
                .map_err(ipc_error)?;

        summary
            .results
            .into_iter()
            .next()
            .ok_or_else(|| "Failed to execute retry".to_string())
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref r) = res {
        failed_trash.record_item(r);
    }
    res
}

#[tauri::command]
async fn force_delete_permanently(
    app: AppHandle,
    path: String,
) -> Result<DisposalItemResult, String> {
    let _operation = begin_operation(&app, "disposal");
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let pb = PathBuf::from(path);
    if !failed_trash.contains(&pb) {
        return Err(
            "Permanent delete is only available for items that could not be moved to the Recycle Bin."
                .to_string(),
        );
    }

    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();

        DisposalEngine::execute_manual_permanent_delete(&pb, &journal, &platform, &lock_dir)
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref r) = res {
        failed_trash.record_item(r);
    }
    res
}

#[tauri::command]
fn get_storage_volumes() -> Result<Vec<StorageVolumeInfo>, String> {
    let platform = get_platform();
    Ok(StorageAnalyzer::list_volumes(&platform))
}

#[tauri::command]
fn cancel_active_scan(ops: State<'_, OperationRegistry>, kind: Option<String>) -> bool {
    ops.cancel(kind.as_deref()) > 0
}

#[tauri::command]
async fn get_application_icons(paths: Vec<String>) -> Result<Vec<ApplicationIcon>, String> {
    tauri::async_runtime::spawn_blocking(move || ApplicationIconService::load_icons(paths))
        .await
        .map_err(ipc_error)
}

#[allow(non_snake_case)]
async fn scan_storage_tree(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    path: String,
    max_depth: Option<usize>,
    maxDepth: Option<usize>,
) -> Result<StorageTreeNode, String> {
    let effective_depth = max_depth.or(maxDepth).unwrap_or(3);
    let operation = ops.begin("storage");
    let cancel = operation.token();
    let cancel_for_task = cancel.clone();

    let _ = app.emit(
        "scan-progress",
        AppScanProgress {
            scan_type: "storage".to_string(),
            stage: format!("Scanning storage hierarchy: {}", path),
            percent: 25,
            items_scanned: 1,
            current_path: path.clone(),
            bytes_found: 0,
            is_complete: false,
        },
    );

    let path_clone = path.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        let pb = PathBuf::from(path_clone);
        StorageAnalyzer::scan_directory(&pb, effective_depth, &platform, &cancel_for_task)
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;

    if let Ok(ref tree) = res {
        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "storage".to_string(),
                stage: "Storage hierarchy scan completed".to_string(),
                percent: 100,
                items_scanned: tree.file_count + tree.dir_count,
                current_path: path,
                bytes_found: tree.size_bytes,
                is_complete: true,
            },
        );
    }

    trim_process_working_set();
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn scan_directory_storage(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    path: String,
    max_depth: Option<usize>,
    maxDepth: Option<usize>,
) -> Result<StorageTreeNode, String> {
    scan_storage_tree(app, ops, path, max_depth, maxDepth).await
}

#[tauri::command]
#[allow(non_snake_case)]
async fn scan_heavy_folders(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    root: String,
    min_size_bytes: Option<u64>,
    minSizeBytes: Option<u64>,
) -> Result<HeavyFoldersScanResult, String> {
    let effective_min = min_size_bytes
        .or(minSizeBytes)
        .unwrap_or(1024 * 1024 * 1024);
    let operation = ops.begin("heavy_folders");
    let cancel = operation.token();
    let cancel_for_task = cancel.clone();
    let app_emitter = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let pb = PathBuf::from(root);
        let app_emit_cb = app_emitter.clone();
        HeavyFoldersScanner::scan_heavy_folders_with_progress(
            &pb,
            effective_min,
            6,
            &cancel_for_task,
            |current_path, items_scanned, bytes_found| {
                let pct = ((items_scanned % 99) + 1).min(99) as u8;
                let _ = app_emit_cb.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "heavy_folders".to_string(),
                        stage: format!("Analyzing directory weights ({} scanned)", items_scanned),
                        percent: pct,
                        items_scanned,
                        current_path: current_path.to_string_lossy().to_string(),
                        bytes_found,
                        is_complete: false,
                    },
                );
            },
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;

    if let Ok(ref result) = res {
        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "heavy_folders".to_string(),
                stage: "Heavy folder analysis completed".to_string(),
                percent: 100,
                items_scanned: result.total_scanned_files,
                current_path: String::new(),
                bytes_found: result.total_scanned_bytes,
                is_complete: true,
            },
        );
    }

    trim_process_working_set();
    res
}

#[tauri::command]
#[allow(non_snake_case, clippy::too_many_arguments)]
async fn scan_large_files(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    roots: Option<Vec<String>>,
    root: Option<String>,
    root_path: Option<String>,
    rootPath: Option<String>,
    min_size_bytes: Option<u64>,
    minSizeBytes: Option<u64>,
) -> Result<LargeFilesScanResult, String> {
    let mut targets = roots.unwrap_or_default();
    if targets.is_empty() {
        if let Some(r) = root.or(root_path).or(rootPath) {
            targets.push(r);
        }
    }
    if targets.is_empty() {
        targets.push(system_drive_root());
    }

    let effective_min = min_size_bytes.or(minSizeBytes).unwrap_or(100 * 1024 * 1024);
    let operation = ops.begin("large_files");
    let cancel = operation.token();
    let cancel_for_task = cancel.clone();
    let app_emitter = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let pbs: Vec<PathBuf> = targets.into_iter().map(PathBuf::from).collect();
        let app_emit_cb = app_emitter.clone();
        LargeFilesScanner::scan_large_files_with_progress(
            &pbs,
            effective_min,
            &cancel_for_task,
            |current_path, items_scanned, bytes_found| {
                let pct = ((items_scanned % 99) + 1).min(99) as u8;
                let _ = app_emit_cb.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "large_files".to_string(),
                        stage: format!("Scanning large files ({} scanned)", items_scanned),
                        percent: pct,
                        items_scanned,
                        current_path: current_path.to_string_lossy().to_string(),
                        bytes_found,
                        is_complete: false,
                    },
                );
            },
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;

    if let Ok(ref result) = res {
        app.state::<LargeFileScanRegistry>()
            .0
            .record(result.files.iter().map(|f| f.path.as_path()));
        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "large_files".to_string(),
                stage: "Large files scan completed".to_string(),
                percent: 100,
                items_scanned: result.total_files as u64,
                current_path: String::new(),
                bytes_found: result.total_bytes,
                is_complete: true,
            },
        );
    }

    trim_process_working_set();
    res
}

#[tauri::command]
async fn trash_large_file(app: AppHandle, path: String) -> Result<DisposalItemResult, String> {
    let _operation = begin_operation(&app, "disposal");
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let scanned = app.state::<LargeFileScanRegistry>().inner().clone();
    let (known, _) = scanned.0.partition(vec![path]);
    let Some(pb) = known.into_iter().next() else {
        return Err(NOT_IN_SCAN.to_string());
    };
    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        LargeFilesScanner::trash_large_file(&pb, &platform, &journal, &lock_dir).map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref r) = res {
        failed_trash.record_item(r);
        scanned.0.forget_removed(std::iter::once(r));
    }
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn trash_large_files(
    app: AppHandle,
    paths: Option<Vec<String>>,
    file_paths: Option<Vec<String>>,
    filePaths: Option<Vec<String>>,
) -> Result<DisposalSummary, String> {
    let _operation = begin_operation(&app, "disposal");
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let effective_paths = paths.or(file_paths).or(filePaths).unwrap_or_default();
    let scanned = app.state::<LargeFileScanRegistry>().inner().clone();
    let (pbs, unknown) = scanned.0.partition(effective_paths);
    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        let app_clone = app.clone();
        LargeFilesScanner::trash_large_files_with_progress(
            &pbs,
            &platform,
            &journal,
            &lock_dir,
            move |idx, total, path, freed| {
                let pct = if total > 0 {
                    ((idx as f32 / total as f32) * 100.0) as u8
                } else {
                    100
                };
                let _ = app_clone.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "disposal".to_string(),
                        stage: format!("Recycling large files ({}/{})", idx, total),
                        percent: pct.min(100),
                        items_scanned: idx as u64,
                        current_path: path.to_string_lossy().to_string(),
                        bytes_found: freed,
                        is_complete: idx >= total,
                    },
                );
            },
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    let mut res = res;
    if let Ok(ref mut r) = res {
        failed_trash.record_summary(r);
        scanned.0.forget_removed(r.results.iter());
        add_unscanned(r, unknown);
    }
    res
}

#[tauri::command]
#[allow(non_snake_case, clippy::too_many_arguments)]
async fn scan_duplicate_files(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    roots: Option<Vec<String>>,
    root: Option<String>,
    root_path: Option<String>,
    rootPath: Option<String>,
    min_size_bytes: Option<u64>,
    minSizeBytes: Option<u64>,
) -> Result<DuplicateScanResult, String> {
    let mut targets = roots.unwrap_or_default();
    if targets.is_empty() {
        if let Some(r) = root.or(root_path).or(rootPath) {
            targets.push(r);
        }
    }
    if targets.is_empty() {
        targets.push(system_drive_root());
    }

    let app_data = app.path().app_data_dir().ok();
    let effective_min = min_size_bytes.or(minSizeBytes).unwrap_or(1024 * 1024);
    let operation = ops.begin("duplicates");
    let cancel = operation.token();
    let cancel_for_task = cancel.clone();
    let app_emitter = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        let pbs: Vec<PathBuf> = targets.into_iter().map(PathBuf::from).collect();
        let cache = app_data.as_ref().and_then(|p| {
            freemydisk_core::storage::duplicates::HashCache::open(&p.join("hash_cache.db")).ok()
        });

        let app_emit_cb = app_emitter.clone();
        DuplicateDetector::scan_duplicates_with_progress(
            &pbs,
            effective_min,
            &platform,
            cache.as_ref(),
            &cancel_for_task,
            |stage, pct, items_scanned, current_path, bytes_found| {
                let _ = app_emit_cb.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "duplicates".to_string(),
                        stage: stage.to_string(),
                        percent: pct,
                        items_scanned,
                        current_path: current_path.to_string_lossy().to_string(),
                        bytes_found,
                        is_complete: pct >= 100,
                    },
                );
            },
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;

    if let Ok(ref result) = res {
        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "duplicates".to_string(),
                stage: "Duplicate scan complete".to_string(),
                percent: 100,
                items_scanned: result.total_duplicate_files as u64,
                current_path: String::new(),
                bytes_found: result.total_potential_savings,
                is_complete: true,
            },
        );
    }

    trim_process_working_set();
    res
}

/// Takes whole folder groups (with their selection) so the backend can check
/// that each group keeps a copy and that removed folders match it in full.
#[tauri::command]
async fn trash_duplicate_folders(
    app: AppHandle,
    groups: Vec<freemydisk_core::storage::duplicates::DuplicateFolderGroup>,
) -> Result<DisposalSummary, String> {
    let operation = begin_operation(&app, "disposal");
    let cancel = operation.token();
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        DuplicateDetector::batch_trash_duplicate_folders(
            &groups, &platform, &journal, &lock_dir, &cancel,
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref r) = res {
        failed_trash.record_summary(r);
    }
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn scan_project_artifacts(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    roots: Option<Vec<String>>,
    min_size_bytes: Option<u64>,
    minSizeBytes: Option<u64>,
) -> Result<freemydisk_core::cleanup::project_artifacts::ProjectArtifactScanResult, String> {
    let effective_min = min_size_bytes.or(minSizeBytes);
    let target_roots: Vec<PathBuf> = roots
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();

    let operation = ops.begin("projects");
    let cancel = operation.token();
    let cancel_for_task = cancel.clone();

    let _ = app.emit(
        "scan-progress",
        AppScanProgress {
            scan_type: "projects".to_string(),
            stage: "Scanning developer artifacts (node_modules, target, build)...".to_string(),
            percent: 25,
            items_scanned: 0,
            current_path: String::new(),
            bytes_found: 0,
            is_complete: false,
        },
    );

    let res = tauri::async_runtime::spawn_blocking(move || {
        freemydisk_core::cleanup::project_artifacts::ProjectArtifactScanner::scan(
            &target_roots,
            effective_min,
            &cancel_for_task,
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;

    if let Ok(ref result) = res {
        app.state::<ArtifactScanRegistry>().0.record(
            result
                .projects
                .iter()
                .flat_map(|p| p.artifacts.iter().map(|a| a.path.as_path())),
        );
        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "projects".to_string(),
                stage: "Project artifact scan completed".to_string(),
                percent: 100,
                items_scanned: result.total_artifacts as u64,
                current_path: String::new(),
                bytes_found: result.total_reclaimable_bytes,
                is_complete: true,
            },
        );
    }

    trim_process_working_set();
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn clean_project_artifacts(
    app: AppHandle,
    artifact_paths: Option<Vec<String>>,
    artifactPaths: Option<Vec<String>>,
) -> Result<DisposalSummary, String> {
    let operation = begin_operation(&app, "disposal");
    let cancel = operation.token();
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let paths = artifact_paths.or(artifactPaths).unwrap_or_default();
    let scanned = app.state::<ArtifactScanRegistry>().inner().clone();
    let (path_bufs, unknown) = scanned.0.partition(paths);
    let lock_dir = get_lock_dir(&app)?;

    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        freemydisk_core::cleanup::project_artifacts::ProjectArtifactScanner::clean_artifacts(
            &path_bufs, &platform, &journal, &lock_dir, &cancel,
        )
        .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    let mut res = res;
    if let Ok(ref mut r) = res {
        failed_trash.record_summary(r);
        scanned.0.forget_removed(r.results.iter());
        add_unscanned(r, unknown);
    }
    res
}

#[tauri::command]
async fn trash_duplicate_files(
    app: AppHandle,
    groups: Vec<DuplicateGroup>,
) -> Result<DisposalSummary, String> {
    let operation = begin_operation(&app, "disposal");
    let cancel = operation.token();
    let journal = get_journal(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        DuplicateDetector::batch_trash_duplicates(&groups, &platform, &journal, &lock_dir, &cancel)
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref r) = res {
        failed_trash.record_summary(r);
    }
    res
}

#[tauri::command]
fn get_startup_items() -> Result<Vec<StartupItem>, String> {
    StartupService::new().list_startup_items()
}

#[tauri::command]
#[allow(non_snake_case)]
async fn toggle_startup_item(
    id: Option<String>,
    item_id: Option<String>,
    itemId: Option<String>,
    enable: bool,
) -> Result<bool, String> {
    let target_id = id
        .or(item_id)
        .or(itemId)
        .ok_or_else(|| "Missing startup item id".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        StartupService::new()
            .toggle_startup_item(&target_id, enable)
            .map(|_| true)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn delete_startup_item(
    id: Option<String>,
    item_id: Option<String>,
    itemId: Option<String>,
) -> Result<bool, String> {
    let target_id = id
        .or(item_id)
        .or(itemId)
        .ok_or_else(|| "Missing startup item id".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        StartupService::new()
            .delete_startup_item(&target_id)
            .map(|_| true)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn get_installed_applications() -> Result<Vec<InstalledAppInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| ApplicationService::new().list_applications())
        .await
        .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn launch_uninstaller(app_id: Option<String>, appId: Option<String>) -> Result<(), String> {
    let id = app_id
        .or(appId)
        .ok_or_else(|| "Missing application id".to_string())?;
    tauri::async_runtime::spawn_blocking(move || ApplicationService::new().launch_uninstaller(&id))
        .await
        .map_err(ipc_error)?
}

#[tauri::command]
async fn get_uwp_applications() -> Result<Vec<freemydisk_core::applications::UwpAppInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| ApplicationService::new().list_uwp_applications())
        .await
        .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn uninstall_uwp_application(
    package_full_name: Option<String>,
    packageFullName: Option<String>,
) -> Result<bool, String> {
    let pkg_name = package_full_name
        .or(packageFullName)
        .ok_or_else(|| "Missing package full name".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        ApplicationService::new().uninstall_uwp_application(&pkg_name)
    })
    .await
    .map_err(ipc_error)?
    .map(|_| true)
}

#[tauri::command]
async fn scan_deep_leftovers(
    app: AppHandle,
) -> Result<Vec<freemydisk_core::applications::LeftoverGroup>, String> {
    let scanned = app.state::<LeftoverScanRegistry>().inner().clone();
    let res = tauri::async_runtime::spawn_blocking(|| {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        ApplicationService::new().scan_deep_leftovers()
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref groups) = res {
        scanned.record_groups(groups);
    }
    trim_process_working_set();
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn clean_leftovers_safe(
    app: AppHandle,
    paths: Vec<String>,
    include_registry: Option<bool>,
    includeRegistry: Option<bool>,
) -> Result<freemydisk_core::applications::LeftoverCleanSummary, String> {
    let _operation = begin_operation(&app, "disposal");
    let journal = get_journal(&app)?;
    let incl_reg = include_registry.or(includeRegistry).unwrap_or(true);
    let scanned = app.state::<LeftoverScanRegistry>().inner().clone();
    let (known, unknown) = scanned.partition(&paths);
    if !unknown.is_empty() {
        log::warn!(
            "Rejected {} leftover item(s) that were not produced by a scan",
            unknown.len()
        );
    }
    if known.is_empty() {
        return Err("Run a leftover scan before cleaning.".to_string());
    }

    let lock_dir = get_lock_dir(&app)?;
    let res = tauri::async_runtime::spawn_blocking(move || {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        let platform = get_platform();
        freemydisk_core::applications::LeftoverScanner::clean_items(
            &known, incl_reg, &platform, &journal, &lock_dir,
        )
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(ref summary) = res {
        let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
        for refused in &summary.refused_by_trash {
            failed_trash.record_item(refused);
        }
        let failed: HashSet<String> = summary.failed.iter().map(|f| f.to_lowercase()).collect();
        scanned.forget(paths.iter().filter(|p| !failed.contains(&p.to_lowercase())));
    }
    trim_process_working_set();
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn terminate_app_processes(
    app_id: Option<String>,
    appId: Option<String>,
) -> Result<usize, String> {
    let id = app_id
        .or(appId)
        .ok_or_else(|| "Missing application id".to_string())?;
    tauri::async_runtime::spawn_blocking(move || ApplicationService::new().terminate_app(&id))
        .await
        .map_err(ipc_error)?
}

/// Set by "Stop waiting" while Uninstall & Hunt waits for an uninstaller.
#[derive(Default, Clone)]
struct UninstallStop(Arc<std::sync::atomic::AtomicBool>);

#[tauri::command]
fn stop_waiting_for_uninstaller(stop: State<'_, UninstallStop>) {
    stop.0.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[tauri::command]
#[allow(non_snake_case)]
async fn uninstall_and_scan(
    app: AppHandle,
    app_id: Option<String>,
    appId: Option<String>,
) -> Result<freemydisk_core::applications::UninstallResult, String> {
    let target = app_id
        .or(appId)
        .ok_or_else(|| "Missing app id".to_string())?;
    let scanned = app.state::<LeftoverScanRegistry>().inner().clone();
    let stop = app.state::<UninstallStop>().inner().clone();
    stop.0.store(false, std::sync::atomic::Ordering::SeqCst);
    let emitter = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        // Each step goes to the UI, so it can say what the wait is for.
        let last_stage = std::sync::Mutex::new(None);
        let progress = |p: freemydisk_core::applications::UninstallProgress| {
            // Log each step once, not every progress tick.
            if let Ok(mut last) = last_stage.lock() {
                if *last != Some(p.stage) {
                    log::info!("Uninstall & Hunt {}: {:?}", target, p.stage);
                    *last = Some(p.stage);
                }
            }
            let _ = emitter.emit(
                "uninstall-progress",
                serde_json::json!({
                    "appId": target,
                    "stage": p.stage,
                    "totalBytes": p.total_bytes,
                    "removedBytes": p.removed_bytes,
                    "stalled": p.stalled,
                }),
            );
        };
        ApplicationService::new().uninstall_and_scan(&target, &stop.0, &progress)
    })
    .await
    .map_err(ipc_error)?;
    if let Ok(freemydisk_core::applications::UninstallResult {
        leftovers: Some(ref group),
        ..
    }) = res
    {
        scanned.record_groups(std::slice::from_ref(group));
    }
    res
}

#[tauri::command]
fn get_maintenance_tasks() -> Vec<MaintenanceTask> {
    MaintenanceService::new().list_tasks()
}

async fn execute_maintenance_task(task_id: String) -> MaintenanceResult {
    let tid = task_id.clone();
    tauri::async_runtime::spawn_blocking(move || MaintenanceService::new().execute_task(&tid))
        .await
        .unwrap_or_else(|e| MaintenanceResult {
            task_id,
            success: false,
            message: format!("Execution failed: {}", e),
            duration_ms: 0,
        })
}

#[tauri::command]
#[allow(non_snake_case)]
async fn run_maintenance_task(
    task_id: Option<String>,
    taskId: Option<String>,
) -> MaintenanceResult {
    let tid = task_id.or(taskId).unwrap_or_default();
    execute_maintenance_task(tid).await
}

#[tauri::command]
fn get_pending_reboot_deletions(
) -> Result<Vec<freemydisk_platform::traits::PendingRebootDeletion>, String> {
    list_pending_reboot_deletions()
}

#[tauri::command]
fn cancel_reboot_deletion(path: String) -> Result<(), String> {
    cancel_pending_reboot_deletion(path)
}

fn is_app_elevated() -> bool {
    use freemydisk_platform::PlatformElevation;
    get_platform().is_elevated()
}

/// Runs Emergency Rescue step by step. Each step is reported on the
/// `scan-progress` event with scan type `rescue`: `stage` is the step id,
/// `items_scanned` its 1-based number and `bytes_found` the bytes freed so far.
#[tauri::command]
async fn execute_emergency_rescue(
    app: AppHandle,
) -> Result<freemydisk_core::system_maintenance::EmergencyRescueReport, String> {
    use freemydisk_core::system_maintenance::rescue;

    let operation = begin_operation(&app, "disposal");
    let cancel = operation.token();
    let journal = get_journal(&app)?;
    let lock_dir = get_lock_dir(&app)?;
    let emitter = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let _bg_guard = freemydisk_platform::io_priority::BackgroundExecutionGuard::enter();
        let platform = get_platform();
        let ctx = rescue::RescueContext {
            platform: &platform,
            journal: &journal,
            lock_dir: &lock_dir,
            cancel: &cancel,
            is_elevated: is_app_elevated(),
        };
        // Built-in rules only: a custom rule must not widen what Rescue deletes.
        let engine = RuleEngine::new();
        let report = rescue::run_emergency_rescue(engine.rules(), &ctx, |p| {
            let base = ((p.step_index - 1) * 100) / p.total_steps.max(1);
            let percent = if p.is_complete { 100 } else { base.max(1) };
            let _ = emitter.emit(
                "scan-progress",
                AppScanProgress {
                    scan_type: "rescue".to_string(),
                    stage: p.step.to_string(),
                    percent: percent as u8,
                    items_scanned: p.step_index as u64,
                    current_path: p.detail,
                    bytes_found: p.bytes_so_far,
                    is_complete: p.is_complete,
                },
            );
        });
        let _ = platform.refresh_shell();
        trim_process_working_set();
        report
    })
    .await
    .map_err(ipc_error);
    if res.is_err() {
        // Never leave the dialog waiting: close the progress stream on failure.
        let _ = app.emit(
            "scan-progress",
            AppScanProgress {
                scan_type: "rescue".to_string(),
                stage: "failed".to_string(),
                percent: 100,
                items_scanned: 0,
                current_path: String::new(),
                bytes_found: 0,
                is_complete: true,
            },
        );
    }
    res
}

#[derive(Debug, Clone, Serialize)]
pub struct RuleAdminRequirement {
    pub rule_id: String,
    /// Bytes from the last scan that need administrator rights to remove.
    pub admin_bytes: u64,
    pub admin_items: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuickCleanRequirements {
    pub is_elevated: bool,
    /// Rules with at least one item that needs administrator rights. Empty when
    /// the app is elevated.
    pub rules: Vec<RuleAdminRequirement>,
}

/// Tells the Dashboard which parts of the last cleanup scan need administrator
/// rights, so one-click cleaning only counts what it can actually remove.
#[tauri::command]
#[allow(non_snake_case)]
async fn get_quick_clean_requirements(
    app: AppHandle,
    rule_ids: Option<Vec<String>>,
    ruleIds: Option<Vec<String>>,
) -> Result<QuickCleanRequirements, String> {
    let ids = rule_ids.or(ruleIds).unwrap_or_default();
    let scan_cache = app.state::<RuleScanCache>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let is_elevated = is_app_elevated();
        if is_elevated {
            return QuickCleanRequirements {
                is_elevated,
                rules: Vec::new(),
            };
        }
        let mut by_rule: std::collections::BTreeMap<String, (u64, usize)> = Default::default();
        for c in scan_cache.peek(&ids) {
            if freemydisk_core::system_maintenance::rescue::path_requires_admin(&c.path) {
                let entry = by_rule.entry(c.rule_id).or_default();
                entry.0 += c.size_bytes;
                entry.1 += 1;
            }
        }
        QuickCleanRequirements {
            is_elevated,
            rules: by_rule
                .into_iter()
                .map(
                    |(rule_id, (admin_bytes, admin_items))| RuleAdminRequirement {
                        rule_id,
                        admin_bytes,
                        admin_items,
                    },
                )
                .collect(),
        }
    })
    .await
    .map_err(ipc_error)
}

#[derive(Debug, Clone, Serialize)]
pub struct CleanupSelectionTotal {
    /// Bytes the selected rules would remove, with every path counted once.
    pub bytes: u64,
    pub items: usize,
}

/// Size of a cleanup selection from the last scan, with paths that several rules
/// match (or that lie inside a folder another rule matches) counted once. Summing
/// the per-rule totals double-counts those. With `skip_admin_paths` and the app
/// not elevated, items that need administrator rights are left out, as the
/// cleanup itself does.
#[tauri::command]
#[allow(non_snake_case)]
async fn get_cleanup_selection_total(
    app: AppHandle,
    rule_ids: Option<Vec<String>>,
    ruleIds: Option<Vec<String>>,
    skip_admin_paths: Option<bool>,
    skipAdminPaths: Option<bool>,
) -> Result<CleanupSelectionTotal, String> {
    let ids = rule_ids.or(ruleIds).unwrap_or_default();
    let skip_admin = skip_admin_paths.or(skipAdminPaths).unwrap_or(false);
    let scan_cache = app.state::<RuleScanCache>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut candidates = scan_cache.peek(&ids);
        if skip_admin && !is_app_elevated() {
            candidates.retain(|c| {
                !freemydisk_core::system_maintenance::rescue::path_requires_admin(&c.path)
            });
        }
        let (bytes, items) = freemydisk_core::cleanup::plan::deduped_candidate_total(&candidates);
        CleanupSelectionTotal { bytes, items }
    })
    .await
    .map_err(ipc_error)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecycleBinStatus {
    pub total_bytes: u64,
    pub item_count: u64,
}

#[tauri::command]
#[allow(non_snake_case)]
async fn get_recycle_bin_status(
    drive: Option<String>,
    drivePath: Option<String>,
) -> Result<RecycleBinStatus, String> {
    let target = drive.or(drivePath);
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            use freemydisk_platform::windows::maintenance::WindowsSystemMaintenanceHandler;
            let (total_bytes, item_count) =
                WindowsSystemMaintenanceHandler::query_recycle_bin_for_drive(target.as_deref())
                    .unwrap_or((0, 0));
            Ok(RecycleBinStatus {
                total_bytes,
                item_count,
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = target;
            Ok(RecycleBinStatus {
                total_bytes: 0,
                item_count: 0,
            })
        }
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn empty_recycle_bin(
    app: tauri::AppHandle,
    drive: Option<String>,
    drivePath: Option<String>,
) -> Result<u64, String> {
    let target = drive.or(drivePath);
    // A cleanup running now may still be moving items into the bin; emptying it
    // at the same time would delete them for good.
    let lock = try_disposal_lock(&app).ok_or_else(|| BUSY_MESSAGE.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = lock;
        #[cfg(target_os = "windows")]
        {
            use freemydisk_platform::windows::maintenance::WindowsSystemMaintenanceHandler;
            use freemydisk_platform::windows::recycle_bin;
            if target.is_some() {
                return WindowsSystemMaintenanceHandler::empty_recycle_bin_for_drive(
                    target.as_deref(),
                )
                .map_err(ipc_error);
            }
            let emit = |p: recycle_bin::EmptyProgress, done: bool| {
                let percent = if done {
                    100
                } else {
                    (p.files_deleted * 100)
                        .checked_div(p.files_total)
                        .unwrap_or(1)
                        .clamp(1, 99)
                };
                let _ = app.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "recycle_bin".to_string(),
                        stage: "emptying".to_string(),
                        percent: percent as u8,
                        items_scanned: p.files_deleted,
                        // Total file count, so the UI can show "N of M files".
                        current_path: p.files_total.to_string(),
                        bytes_found: p.bytes_deleted,
                        is_complete: done,
                    },
                );
            };
            let result = recycle_bin::empty_fast(|p| emit(p, false));
            emit(recycle_bin::EmptyProgress::default(), true);
            result.map(|o| o.bytes_freed).map_err(ipc_error)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = target;
            Ok(0)
        }
    })
    .await
    .map_err(ipc_error)?
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecycleBinContents {
    pub files: u64,
    pub bytes: u64,
}

/// Real number of files in the current user's Recycle Bin. The shell's item
/// count treats a deleted folder as one item however many files it holds.
#[tauri::command]
async fn get_recycle_bin_contents() -> Result<RecycleBinContents, String> {
    tauri::async_runtime::spawn_blocking(|| {
        #[cfg(target_os = "windows")]
        {
            let c = freemydisk_platform::windows::recycle_bin::contents();
            RecycleBinContents {
                files: c.files,
                bytes: c.bytes,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            RecycleBinContents { files: 0, bytes: 0 }
        }
    })
    .await
    .map_err(ipc_error)
}

/// Removes Recycle Bin files that only an administrator may delete (for
/// example folders whose permissions were locked down by an installer). Runs
/// the elevated helper, which shows the Windows UAC prompt. Returns what is left.
#[tauri::command]
async fn empty_recycle_bin_elevated(app: AppHandle) -> Result<RecycleBinContents, String> {
    let lock = try_disposal_lock(&app).ok_or_else(|| BUSY_MESSAGE.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = lock;
        #[cfg(target_os = "windows")]
        {
            use freemydisk_core::system_maintenance::ElevatedClient;
            use freemydisk_platform::windows::recycle_bin;
            let sid = recycle_bin::current_user_sid()
                .ok_or_else(|| "Could not read the current user's SID".to_string())?;
            let response = ElevatedClient::execute_action("empty_user_recycle_bin", &sid)
                .map_err(ipc_error)?;
            let left = recycle_bin::contents();
            if !response.success && left.files > 0 {
                return Err(response.message);
            }
            Ok(RecycleBinContents {
                files: left.files,
                bytes: left.bytes,
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err("Not supported on this platform".to_string())
        }
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn scan_privacy_data(app: tauri::AppHandle) -> Result<PrivacyScanResult, String> {
    let res = tauri::async_runtime::spawn_blocking(move || {
        let app_clone = app.clone();
        PrivacyService::new().scan_privacy_items_with_progress(move |progress| {
            let _ = app_clone.emit("scan-progress", progress);
        })
    })
    .await
    .map_err(ipc_error)?;
    trim_process_working_set();
    res
}

#[tauri::command]
#[allow(non_snake_case)]
async fn clean_privacy_data(
    app: tauri::AppHandle,
    item_ids: Option<Vec<String>>,
    itemIds: Option<Vec<String>>,
    whitelist_domains: Option<Vec<String>>,
    whitelistDomains: Option<Vec<String>>,
) -> Result<freemydisk_core::privacy::PrivacyCleanResult, String> {
    let ids = item_ids.or(itemIds).unwrap_or_default();
    let domains = whitelist_domains.or(whitelistDomains).unwrap_or_default();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let app_clone = app.clone();
        PrivacyService::new().clean_privacy_items_with_progress(&ids, &domains, move |progress| {
            let _ = app_clone.emit("scan-progress", progress);
        })
    })
    .await
    .map_err(ipc_error)?;
    trim_process_working_set();
    res
}

#[tauri::command]
async fn close_running_browsers() -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let platform = get_platform();
        let target_exes = [
            "chrome.exe",
            "msedge.exe",
            "brave.exe",
            "vivaldi.exe",
            "arc.exe",
            "chromium.exe",
            "firefox.exe",
            "librewolf.exe",
            "floorp.exe",
            "waterfox.exe",
            "opera.exe",
            "operagx.exe",
        ];
        if let Ok(procs) = platform.list_running_processes() {
            let mut closed = 0;
            for p in procs {
                let p_name = p.name.to_lowercase();
                if target_exes.iter().any(|&t| t == p_name)
                    && ProcessController::graceful_terminate(p.pid, &p.name).unwrap_or(false)
                {
                    closed += 1;
                }
            }
            Ok(closed)
        } else {
            Err("Failed to query running processes".to_string())
        }
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
fn get_optimization_overview() -> Result<OptimizationOverview, String> {
    OptimizationService::new().get_overview()
}

#[tauri::command]
async fn toggle_hibernation(enable: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || OptimizationService::new().set_hibernation(enable))
        .await
        .map_err(ipc_error)?
}

#[tauri::command]
async fn toggle_storage_sense(enable: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        OptimizationService::new().set_storage_sense(enable)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn clean_delivery_cache() -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(|| OptimizationService::new().clean_delivery_cache())
        .await
        .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn set_explorer_setting(
    setting_key: Option<String>,
    settingKey: Option<String>,
    enable: bool,
) -> Result<(), String> {
    let key = setting_key
        .or(settingKey)
        .ok_or_else(|| "Missing explorer setting key".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        OptimizationService::new().set_explorer_setting(&key, enable)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
fn get_system_vitals() -> Result<freemydisk_platform::traits::SystemVitals, String> {
    let platform = get_platform();
    platform.get_system_vitals().map_err(ipc_error)
}

#[tauri::command]
async fn scan_ai_models() -> Result<Vec<AiModelInfo>, String> {
    let res = tauri::async_runtime::spawn_blocking(AiModelAnalyzer::scan)
        .await
        .map_err(ipc_error)?;
    trim_process_working_set();
    Ok(res)
}

#[tauri::command]
async fn clean_ai_model(app: AppHandle, path: String) -> Result<DisposalItemResult, String> {
    let _operation = begin_operation(&app, "disposal");
    let journal = get_journal(&app)?;
    let lock_dir = get_lock_dir(&app)?;
    let failed_trash = app.state::<FailedTrashRegistry>().inner().clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        AiModelAnalyzer::clean_model(&path, &platform, &journal, &lock_dir).map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?;
    // A model the bin refused may then be retried or deleted permanently.
    if let Ok(ref r) = res {
        failed_trash.record_item(r);
    }
    res
}

#[tauri::command]
async fn scan_rust_toolchains() -> Result<RustToolchainScanResult, String> {
    let res = tauri::async_runtime::spawn_blocking(RustToolchainCleaner::scan)
        .await
        .map_err(ipc_error)?
        .map_err(ipc_error)?;
    trim_process_working_set();
    Ok(res)
}

#[tauri::command]
async fn clean_rust_toolchain(toolchain: String, force: Option<bool>) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        let force_active = force.unwrap_or(false);
        RustToolchainCleaner::clean_toolchain(&toolchain, force_active, &platform)
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn scan_conda_cache() -> Result<CondaCacheInfo, String> {
    let res = tauri::async_runtime::spawn_blocking(CondaCleaner::scan)
        .await
        .map_err(ipc_error)?;
    trim_process_working_set();
    Ok(res)
}

#[tauri::command]
async fn clean_conda_cache() -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let platform = get_platform();
        CondaCleaner::clean_cache(&platform).map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
#[allow(non_snake_case)]
async fn move_wsl_distribution(
    distro_name: Option<String>,
    distroName: Option<String>,
    dest_dir: Option<String>,
    destDir: Option<String>,
    confirm_shutdown: Option<bool>,
    confirmShutdown: Option<bool>,
) -> Result<freemydisk_core::virtualization::wsl::WslMoveResult, String> {
    let name = distro_name.or(distroName).unwrap_or_default();
    let dest = dest_dir.or(destDir).unwrap_or_default();
    if !confirm_shutdown.or(confirmShutdown).unwrap_or(false) {
        return Err(
            "Moving WSL shuts down all distributions. Confirm the shutdown before moving."
                .to_string(),
        );
    }
    tauri::async_runtime::spawn_blocking(move || {
        freemydisk_core::virtualization::WslManager::move_distribution(name.trim(), dest.trim())
            .map_err(ipc_error)
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn scan_relocatable_caches() -> freemydisk_core::optimization::CacheRelocationOverview {
    tauri::async_runtime::spawn_blocking(freemydisk_core::optimization::scan_relocatable_caches)
        .await
        .unwrap_or(freemydisk_core::optimization::CacheRelocationOverview {
            caches: Vec::new(),
            target_drives: Vec::new(),
            total_on_system_drive_bytes: 0,
        })
}

#[tauri::command]
#[allow(non_snake_case)]
async fn relocate_cache_to_drive(
    source_path: Option<String>,
    sourcePath: Option<String>,
    target_drive: Option<String>,
    targetDrive: Option<String>,
) -> Result<freemydisk_core::optimization::RelocateResult, String> {
    let src = source_path.or(sourcePath).unwrap_or_default();
    let dst = target_drive.or(targetDrive).unwrap_or_default();
    if src.trim().is_empty() || dst.trim().is_empty() {
        return Err("Source path and target drive are required.".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        freemydisk_core::optimization::relocate_cache_to_drive(
            std::path::Path::new(src.trim()),
            std::path::Path::new(dst.trim()),
        )
    })
    .await
    .map_err(ipc_error)?
}

#[tauri::command]
async fn scan_package_duplicates(
    app: AppHandle,
    ops: State<'_, OperationRegistry>,
    roots: Vec<String>,
) -> Result<freemydisk_core::storage::package_duplicates::PackageDuplicateReport, String> {
    let operation = ops.begin("package_duplicates");
    let cancel = operation.token();
    let cancel_for_task = cancel.clone();

    let _ = app.emit(
        "scan-progress",
        AppScanProgress {
            scan_type: "package_duplicates".to_string(),
            stage: "Scanning global caches and package duplicates...".to_string(),
            percent: 2,
            items_scanned: 0,
            current_path: roots.first().cloned().unwrap_or_default(),
            bytes_found: 0,
            is_complete: false,
        },
    );

    let app_emitter = app.clone();
    let report = tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<std::path::PathBuf> = roots
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .map(std::path::PathBuf::from)
            .collect();
        freemydisk_core::storage::package_duplicates::scan_package_duplicates_with_progress(
            &paths,
            &cancel_for_task,
            |prog| {
                let _ = app_emitter.emit(
                    "scan-progress",
                    AppScanProgress {
                        scan_type: "package_duplicates".to_string(),
                        stage: prog.stage,
                        percent: prog.percent,
                        items_scanned: prog.items_scanned,
                        current_path: prog.current_path.to_string_lossy().to_string(),
                        bytes_found: prog.bytes_found,
                        is_complete: false,
                    },
                );
            },
        )
    })
    .await
    .unwrap_or_default();

    let _ = app.emit(
        "scan-progress",
        AppScanProgress {
            scan_type: "package_duplicates".to_string(),
            stage: "Package duplicate scan complete".to_string(),
            percent: 100,
            items_scanned: (report.global_cache_groups.len() + report.project_package_groups.len())
                as u64,
            current_path: String::new(),
            bytes_found: report
                .total_global_wasted_bytes
                .saturating_add(report.total_project_reclaimable_bytes),
            is_complete: true,
        },
    );
    trim_process_working_set();
    Ok(report)
}

#[tauri::command]
async fn clean_duplicate_package_paths(
    paths: Vec<String>,
) -> freemydisk_core::storage::package_duplicates::PackageCleanResult {
    tauri::async_runtime::spawn_blocking(move || {
        freemydisk_core::storage::package_duplicates::clean_duplicate_package_paths(&paths)
    })
    .await
    .unwrap_or_default()
}

/// Hides the window, cancels running scans and disposals, waits for them to stop
/// at an item boundary, flushes the journal and exits.
fn shut_down_gracefully(app: &AppHandle) {
    static SHUTTING_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SHUTTING_DOWN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }

    for window in app.webview_windows().values() {
        let _ = window.hide();
    }
    let ops = app.state::<OperationRegistry>().inner().clone();
    ops.cancel(None);

    let app = app.clone();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while ops.active_count() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if let Ok(journal) = get_journal(&app) {
            let _ = journal.checkpoint_wal();
        }
        app.exit(0);
    });
}

pub fn run() {
    // 0. Install Global Panic Hook for Crash Recovery and symbolicated diagnostics (§12.1)
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "Unknown panic".to_string()
        };
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());

        // 1. Emergency flush of the WAL journal the app is actually using
        if let Some(journal) = PANIC_JOURNAL.get() {
            let _ = journal.emergency_flush();
        }

        // 2. Save structured symbolicated crash dump report to %LOCALAPPDATA%\FreeMyDisk\crash_reports
        let report = freemydisk_core::filesystem::crash_report::CrashDumpReport::new(
            payload,
            location,
            format!("{:#?}", backtrace),
        );
        let _ = report.save_to_disk();

        default_hook(panic_info);
    }));

    // 1. Cap worker threads (1..=4) to prevent CPU starvation and thread stack bloat on low-spec/4GB machines
    freemydisk_core::init_performance_profile();

    // 2. Configure WebView2 for a small footprint. The JavaScript heap is left at
    //    its default size: large scan results (duplicates, large files) need it, and
    //    a fixed 128 MB cap crashed the UI to a blank window.
    if std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_err() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--renderer-process-limit=1 \
             --js-flags=\"--optimize-for-size\" \
             --disable-gpu-shader-disk-cache \
             --disable-features=Translate,OptimizationHints,MediaRouter,CalculateNativeWinOcclusion \
             --disable-background-networking \
             --disable-component-update",
        );
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(log_plugin())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            // One line per start, so the log always shows which version ran
            // and with which rights, even when nothing else was logged.
            log::info!(
                "FreeMyDisk {} started (administrator: {}, architecture: {})",
                app.package_info().version,
                is_app_elevated(),
                std::env::consts::ARCH
            );
            let journal = app
                .path()
                .app_data_dir()
                .map_err(ipc_error)
                .and_then(|dir| {
                    CrashRecoveryJournal::open(&dir.join("journal.db")).map_err(ipc_error)
                });
            match &journal {
                Ok(j) => {
                    let _ = PANIC_JOURNAL.set(j.clone());
                }
                Err(e) => log::error!("Crash recovery journal unavailable: {}", e),
            }
            app.manage(JournalState(journal));

            // Self-Healing on Boot (§12.3):
            // Check dirty shutdown and auto-remediate stranded staging files
            // Skipped while another process (the CLI) holds the disposal lock:
            // its in-flight rows belong to a cleanup that is still running.
            if let (Ok(journal), Some(_lock)) =
                (get_journal(app.handle()), try_disposal_lock(app.handle()))
            {
                if let Ok(results) = journal.self_heal_on_boot() {
                    if !results.is_empty() {
                        log::info!(
                            "Boot self-healing restored {} stranded files",
                            results.len()
                        );
                    }
                }
                let recycle = |p: &std::path::Path| get_platform().trash_path(p).map_err(ipc_error);
                match journal.release_unresolved_staging(&recycle) {
                    Ok(0) => {}
                    Ok(n) => log::info!("Settled {} staged copies left from earlier runs", n),
                    Err(e) => log::warn!("Could not settle staged copies: {}", e),
                }
            }
            if let Some(window) = app.get_webview_window("main") {
                if let Some(icon) = app.default_window_icon() {
                    let _ = window.set_icon(icon.clone());
                }
                let _ = window.show();
                let _ = window.set_focus();

                // Close stops running work cleanly; blur trims the working set.
                let handle = app.handle().clone();
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        shut_down_gracefully(&handle);
                    }
                    tauri::WindowEvent::Focused(false) => {
                        trim_process_working_set();
                    }
                    _ => {}
                });

                // Spawn periodic background working-set trimmer every 60s
                std::thread::spawn(|| loop {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    trim_process_working_set();
                });

                // Initial working-set trim 3 seconds after startup once UI has loaded
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    trim_process_working_set();
                });
            }
            Ok(())
        })
        .manage(OperationRegistry::default())
        .manage(RuleScanCache::default())
        .manage(FailedTrashRegistry::default())
        .manage(LeftoverScanRegistry::default())
        .manage(UninstallStop::default())
        .manage(LargeFileScanRegistry::default())
        .manage(ArtifactScanRegistry::default())
        .invoke_handler(tauri::generate_handler![
            trim_process_memory,
            get_virtualization_overview,
            compact_wsl_distribution,
            docker_prune,
            get_recovery_status,
            acknowledge_recovery_banner,
            scan_cleanup_rules,
            execute_cleanup_rules,
            retry_failed_trash,
            force_delete_permanently,
            get_storage_volumes,
            scan_heavy_folders,
            cancel_active_scan,
            get_application_icons,
            scan_large_files,
            trash_large_file,
            trash_large_files,
            scan_duplicate_files,
            trash_duplicate_files,
            trash_duplicate_folders,
            scan_project_artifacts,
            clean_project_artifacts,
            get_startup_items,
            toggle_startup_item,
            delete_startup_item,
            get_installed_applications,
            get_uwp_applications,
            uninstall_uwp_application,
            scan_deep_leftovers,
            clean_leftovers_safe,
            terminate_app_processes,
            uninstall_and_scan,
            stop_waiting_for_uninstaller,
            launch_uninstaller,
            get_maintenance_tasks,
            execute_emergency_rescue,
            get_recycle_bin_contents,
            empty_recycle_bin_elevated,
            get_quick_clean_requirements,
            get_cleanup_selection_total,
            scan_privacy_data,
            clean_privacy_data,
            close_running_browsers,
            get_optimization_overview,
            toggle_hibernation,
            toggle_storage_sense,
            clean_delivery_cache,
            set_explorer_setting,
            get_system_vitals,
            get_cleanup_history,
            clear_cleanup_history,
            scan_directory_storage,
            run_maintenance_task,
            get_pending_reboot_deletions,
            cancel_reboot_deletion,
            close_locking_process,
            close_all_locking_processes,
            get_recycle_bin_status,
            empty_recycle_bin,
            log_frontend_exception,
            scan_ai_models,
            clean_ai_model,
            scan_rust_toolchains,
            clean_rust_toolchain,
            scan_conda_cache,
            clean_conda_cache,
            remediate_interrupted_session,
            move_wsl_distribution,
            scan_relocatable_caches,
            relocate_cache_to_drive,
            scan_package_duplicates,
            clean_duplicate_package_paths,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FreeMyDisk application");
}

#[cfg(test)]
mod scanned_path_tests {
    use super::{add_unscanned, DisposalItemResult, DisposalSummary, ScannedPathSet};
    use std::path::Path;

    #[test]
    fn only_scanned_paths_are_accepted_and_removed_ones_are_forgotten() {
        let dir = std::env::temp_dir().join(format!("fmd_scanned_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let found = dir.join("big.iso");
        std::fs::write(&found, b"x").unwrap();

        let set = ScannedPathSet::default();
        set.record(std::iter::once(found.as_path()));

        // Same file, different spelling: accepted. Anything else: rejected.
        let other_spelling = found.to_string_lossy().to_uppercase();
        let (known, unknown) = set.partition(vec![
            other_spelling,
            r"C:\Users\Someone\Documents\thesis.docx".to_string(),
        ]);
        assert_eq!(known.len(), 1);
        assert_eq!(unknown.len(), 1);

        let removed = DisposalItemResult {
            path: found.clone(),
            success: true,
            bytes_freed: 1,
            route_used: "trash".to_string(),
            error: None,
        };
        set.forget_removed(std::iter::once(&removed));
        let (known, _) = set.partition(vec![found.to_string_lossy().to_string()]);
        assert!(known.is_empty());

        let mut summary = DisposalSummary {
            session_id: String::new(),
            total_requested_items: 0,
            successful_items: 0,
            failed_items: 0,
            skipped_items: 0,
            total_freed_bytes: 0,
            recycled_bytes: 0,
            results: Vec::new(),
            failed_trash_paths: Vec::new(),
        };
        add_unscanned(&mut summary, unknown);
        assert_eq!(
            (summary.failed_items, summary.total_requested_items),
            (1, 1)
        );
        assert_eq!(summary.results[0].route_used, "rejected");

        let _ = std::fs::remove_dir_all(Path::new(&dir));
    }
}
