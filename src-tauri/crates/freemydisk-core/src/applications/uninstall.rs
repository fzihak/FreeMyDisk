use super::leftovers::clues::{clean_publisher, executable_folder, AppClues};
use super::leftovers::models::LeftoverGroup;
use super::leftovers::scanner::LeftoverScanner;
use super::process_control::ProcessController;
use super::InstalledAppInfo;
use freemydisk_platform::{get_platform, PlatformApplications, UninstallerOutcome};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallResult {
    pub app_id: String,
    pub app_name: String,
    pub success: bool,
    pub message: String,
    pub leftovers: Option<LeftoverGroup>,
}

/// How long to wait for an uninstaller and for its registration to disappear.
#[derive(Debug, Clone, Copy)]
pub struct UninstallWait {
    /// Longest wait for the uninstaller process to exit.
    pub process_timeout: Duration,
    /// After the process exits, how long the app's uninstall registration may take
    /// to disappear. Some uninstallers (NSIS, for example) start a copy of
    /// themselves and exit at once, so the registration outlives the process.
    /// Office Click-to-Run hands the work to its service and can take several
    /// minutes. The user can stop waiting at any time.
    pub registration_grace: Duration,
    pub poll_interval: Duration,
}

impl Default for UninstallWait {
    fn default() -> Self {
        Self {
            process_timeout: Duration::from_secs(30 * 60),
            registration_grace: Duration::from_secs(10 * 60),
            poll_interval: Duration::from_secs(2),
        }
    }
}

/// The step Uninstall & Hunt is on, reported so the UI can say what it waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UninstallStage {
    /// Closing the app's running processes.
    ClosingApp,
    /// Starting the uninstaller; Windows may ask for permission.
    StartingUninstaller,
    /// The uninstaller is open; the user finishes it in its window.
    UninstallerRunning,
    /// The uninstaller exited; waiting for Windows to drop the app from the
    /// installed apps list (Office can take minutes).
    ConfirmingRemoval,
    /// Looking for leftover files and registry keys.
    ScanningLeftovers,
}

/// One progress report: the step, and while waiting for the removal, how much
/// of the app's install folder is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallProgress {
    pub stage: UninstallStage,
    /// Size of the install folder before the uninstaller started, when it
    /// could be measured.
    pub total_bytes: Option<u64>,
    /// How much of that is gone so far.
    pub removed_bytes: Option<u64>,
    /// True when nothing has been removed for a while: the uninstaller may be
    /// waiting for an answer, or it was cancelled.
    pub stalled: bool,
}

impl UninstallProgress {
    fn stage(stage: UninstallStage) -> Self {
        Self {
            stage,
            total_bytes: None,
            removed_bytes: None,
            stalled: false,
        }
    }
}

/// How long the install folder may stay unchanged before the wait counts as stalled.
const STALL_AFTER: Duration = Duration::from_secs(60);
/// How often the install folder is measured while waiting.
const MEASURE_EVERY: Duration = Duration::from_secs(3);
/// Folders with more entries than this are not measured (too slow to repeat).
const MEASURE_MAX_ENTRIES: usize = 300_000;

/// True for apps registered for all users (under HKLM), whose uninstallers
/// need administrator rights.
fn needs_admin(app: &InstalledAppInfo) -> bool {
    app.id.starts_with("hklm")
}

/// Exit codes that mean success: 0, and the Windows Installer codes for
/// "success, restart required" (3010) and "restart started" (1641).
fn is_success_code(code: u32) -> bool {
    matches!(code, 0 | 1641 | 3010)
}

/// How long the registration may outlive an uninstaller that failed. A failed
/// uninstaller rarely hands its work to another process, so the long wait is
/// skipped.
const FAILED_UNINSTALLER_GRACE: Duration = Duration::from_secs(15);

/// The app's own install folder, when it can stand for the app's files: an
/// existing folder that is not a drive root or a shared system folder.
fn removal_folder(app: &InstalledAppInfo) -> Option<PathBuf> {
    let raw = app.install_location.as_deref()?.trim().trim_matches('"');
    let path = PathBuf::from(raw);
    if !path.is_absolute() || !path.is_dir() || path.components().count() < 3 {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    const SHARED: [&str; 10] = [
        "program files",
        "program files (x86)",
        "programdata",
        "windows",
        "users",
        "appdata",
        "local",
        "roaming",
        "programs",
        "common files",
    ];
    (!SHARED.contains(&name.as_str())).then_some(path)
}

/// Total size of the files under `path`; 0 once it is gone. None when the
/// folder is too large to measure repeatedly.
fn folder_bytes(path: &Path) -> Option<u64> {
    if !path.exists() {
        return Some(0);
    }
    let mut total = 0u64;
    for (count, entry) in walkdir::WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .enumerate()
    {
        if count > MEASURE_MAX_ENTRIES {
            return None;
        }
        if entry.file_type().is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Some(total)
}

/// Follows how much of the install folder the uninstaller has removed.
struct RemovalTracker {
    folder: PathBuf,
    total: u64,
    remaining: u64,
    last_change: Instant,
    last_measure: Instant,
}

impl RemovalTracker {
    fn start(app: &InstalledAppInfo) -> Option<Self> {
        let folder = removal_folder(app)?;
        let total = folder_bytes(&folder).filter(|b| *b > 0)?;
        let now = Instant::now();
        Some(Self {
            folder,
            total,
            remaining: total,
            last_change: now,
            last_measure: now,
        })
    }

    /// Measures again when due, and returns the progress to report.
    fn poll(&mut self, stage: UninstallStage) -> UninstallProgress {
        if self.last_measure.elapsed() >= MEASURE_EVERY {
            self.last_measure = Instant::now();
            if let Some(now) = folder_bytes(&self.folder) {
                if now != self.remaining {
                    self.remaining = now;
                    self.last_change = Instant::now();
                }
            }
        }
        UninstallProgress {
            stage,
            total_bytes: Some(self.total),
            removed_bytes: Some(self.total.saturating_sub(self.remaining)),
            stalled: self.last_change.elapsed() >= STALL_AFTER,
        }
    }
}

pub struct UninstallOrchestrator;

impl UninstallOrchestrator {
    /// Full uninstallation pipeline:
    /// 1. Gracefully terminates any running processes belonging to the application
    /// 2. Runs the application's native uninstaller and waits for it to finish
    /// 3. Confirms the application is no longer registered as installed
    /// 4. Only then scans for residual files, directories and registry keys
    ///
    /// When the app is still installed afterwards (the uninstaller was cancelled,
    /// failed or is still running), no leftover scan runs: its install folder and
    /// registry keys would otherwise be reported as leftovers of a live app.
    ///
    /// Setting `stop` ends the wait early; nothing is scanned then.
    pub fn uninstall_and_scan(
        app: &InstalledAppInfo,
        stop: &AtomicBool,
        progress: &dyn Fn(UninstallProgress),
    ) -> Result<UninstallResult, String> {
        Self::uninstall_and_scan_with(
            &get_platform(),
            app,
            UninstallWait::default(),
            stop,
            progress,
        )
    }

    pub fn uninstall_and_scan_with(
        platform: &dyn PlatformApplications,
        app: &InstalledAppInfo,
        wait: UninstallWait,
        stop: &AtomicBool,
        progress: &dyn Fn(UninstallProgress),
    ) -> Result<UninstallResult, String> {
        let uninst_cmd = app.uninstall_string.as_deref().ok_or_else(|| {
            format!(
                "No registered uninstall command found for application '{}'",
                app.name
            )
        })?;

        if app.is_running {
            progress(UninstallProgress::stage(UninstallStage::ClosingApp));
            let _ = ProcessController::terminate_app(app);
        }

        progress(UninstallProgress::stage(
            UninstallStage::StartingUninstaller,
        ));
        // Measured before the uninstaller runs, so progress can be shown as the
        // share of the install folder that is gone.
        let tracker = RemovalTracker::start(app);
        let outcome = platform
            .run_uninstaller_and_wait(
                uninst_cmd,
                needs_admin(app),
                wait.process_timeout,
                stop,
                &|| progress(UninstallProgress::stage(UninstallStage::UninstallerRunning)),
            )
            .map_err(|e| e.to_string())?;
        log::info!("Uninstaller of '{}' finished: {:?}", app.name, outcome);

        Ok(Self::finish(
            platform, app, outcome, wait, stop, progress, tracker,
        ))
    }

    /// Silent variant with engine-tailored switches (MSI, Inno, NSIS, InstallShield,
    /// Squirrel). The silent launcher gives no process to wait for, so the app's
    /// registration is watched for the whole process timeout instead.
    pub fn uninstall_and_scan_silent(app: &InstalledAppInfo) -> Result<UninstallResult, String> {
        let platform = get_platform();
        let uninst_cmd = app.uninstall_string.as_deref().ok_or_else(|| {
            format!(
                "No registered uninstall command found for application '{}'",
                app.name
            )
        })?;

        if app.is_running {
            let _ = ProcessController::terminate_app(app);
        }

        platform
            .launch_silent_uninstaller(uninst_cmd, app.install_location.as_deref())
            .map_err(|e| e.to_string())?;

        let defaults = UninstallWait::default();
        let wait = UninstallWait {
            registration_grace: defaults.process_timeout,
            ..defaults
        };
        Ok(Self::finish(
            &platform,
            app,
            UninstallerOutcome::Unobserved,
            wait,
            &AtomicBool::new(false),
            &|_| {},
            None,
        ))
    }

    fn finish(
        platform: &dyn PlatformApplications,
        app: &InstalledAppInfo,
        outcome: UninstallerOutcome,
        wait: UninstallWait,
        stop: &AtomicBool,
        progress: &dyn Fn(UninstallProgress),
        mut tracker: Option<RemovalTracker>,
    ) -> UninstallResult {
        let mut report = || {
            progress(match tracker.as_mut() {
                Some(t) => t.poll(UninstallStage::ConfirmingRemoval),
                None => UninstallProgress::stage(UninstallStage::ConfirmingRemoval),
            })
        };
        report();
        let wait = match outcome {
            UninstallerOutcome::Exited(code) if !is_success_code(code) => UninstallWait {
                registration_grace: wait.registration_grace.min(FAILED_UNINSTALLER_GRACE),
                ..wait
            },
            _ => wait,
        };
        if !Self::wait_until_unregistered(platform, &app.id, wait, stop, &mut report) {
            let message = match outcome {
                _ if stop.load(Ordering::SeqCst) => format!(
                    "Stopped waiting for the uninstaller of '{}'. If it is still open, finish it, then scan for leftovers in Leftover Hunter.",
                    app.name
                ),
                UninstallerOutcome::Exited(code) if !is_success_code(code) => format!(
                    "'{}' is still installed: its uninstaller ended with code {}. Nothing was cleaned.",
                    app.name, code
                ),
                _ => format!(
                    "'{}' is still installed: its uninstaller was cancelled or is still running. Scan for leftovers after it finishes.",
                    app.name
                ),
            };
            return UninstallResult {
                app_id: app.id.clone(),
                app_name: app.name.clone(),
                success: false,
                message,
                leftovers: None,
            };
        }

        progress(UninstallProgress::stage(UninstallStage::ScanningLeftovers));
        let leftovers = LeftoverScanner::scan_for_app(&Self::clues_for(platform, app));

        UninstallResult {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            success: true,
            message: format!("'{}' was uninstalled", app.name),
            leftovers: (!leftovers.items.is_empty()).then_some(leftovers),
        }
    }

    /// What the leftover scan needs to know about the removed app and about
    /// the apps that are still installed.
    fn clues_for(platform: &dyn PlatformApplications, app: &InstalledAppInfo) -> AppClues {
        let mut clues = AppClues::new(
            &app.name,
            app.publisher.as_deref(),
            app.install_location.as_deref(),
        );
        clues.app_folders = [app.uninstall_string.as_deref(), app.display_icon.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(executable_folder)
            .collect();
        clues.remaining_publishers = platform
            .list_installed_apps()
            .map(|apps| {
                apps.iter()
                    .filter_map(|a| a.publisher.as_deref().and_then(clean_publisher))
                    .collect()
            })
            .unwrap_or_default();
        clues
    }

    /// True once no installed app with `app_id` is registered. A listing error
    /// counts as still installed, so leftovers are never scanned on a guess.
    fn wait_until_unregistered(
        platform: &dyn PlatformApplications,
        app_id: &str,
        wait: UninstallWait,
        stop: &AtomicBool,
        on_poll: &mut dyn FnMut(),
    ) -> bool {
        let deadline = Instant::now() + wait.registration_grace;
        loop {
            let registered = platform
                .list_installed_apps()
                .map(|apps| apps.iter().any(|a| a.id == app_id))
                .unwrap_or(true);
            if !registered {
                return true;
            }
            if Instant::now() >= deadline || stop.load(Ordering::SeqCst) {
                return false;
            }
            on_poll();
            std::thread::sleep(wait.poll_interval);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_at(dir: &Path) -> InstalledAppInfo {
        InstalledAppInfo {
            id: "test".to_string(),
            name: "Test".to_string(),
            publisher: None,
            display_version: None,
            install_location: Some(dir.to_string_lossy().to_string()),
            uninstall_string: None,
            estimated_size_bytes: None,
            install_date: None,
            is_running: false,
            display_icon: None,
            icon_data: None,
        }
    }

    #[test]
    fn tracker_reports_the_removed_share_of_the_install_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("SomeApp");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 3000]).unwrap();
        std::fs::write(dir.join("b.bin"), vec![0u8; 1000]).unwrap();

        let mut tracker = RemovalTracker::start(&app_at(&dir)).unwrap();
        assert_eq!(tracker.total, 4000);

        std::fs::remove_file(dir.join("a.bin")).unwrap();
        tracker.last_measure -= MEASURE_EVERY;
        let p = tracker.poll(UninstallStage::ConfirmingRemoval);
        assert_eq!(p.total_bytes, Some(4000));
        assert_eq!(p.removed_bytes, Some(3000));
        assert!(!p.stalled);

        std::fs::remove_dir_all(&dir).unwrap();
        tracker.last_measure -= MEASURE_EVERY;
        let p = tracker.poll(UninstallStage::ConfirmingRemoval);
        assert_eq!(p.removed_bytes, Some(4000));
    }

    #[test]
    fn tracker_reports_a_stall_when_nothing_changes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("SomeApp");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 10]).unwrap();

        let mut tracker = RemovalTracker::start(&app_at(&dir)).unwrap();
        tracker.last_change -= STALL_AFTER;
        assert!(tracker.poll(UninstallStage::ConfirmingRemoval).stalled);
    }

    #[test]
    fn shared_folders_are_never_tracked() {
        let mut app = app_at(Path::new(r"C:\Program Files"));
        assert!(removal_folder(&app).is_none());
        app.install_location = Some(r"C:\".to_string());
        assert!(removal_folder(&app).is_none());
        app.install_location = None;
        assert!(removal_folder(&app).is_none());
    }
}
