use super::leftovers::models::LeftoverGroup;
use super::leftovers::scanner::LeftoverScanner;
use super::process_control::ProcessController;
use super::InstalledAppInfo;
use freemydisk_platform::{get_platform, PlatformApplications, UninstallerOutcome};
use serde::{Deserialize, Serialize};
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
        progress: &dyn Fn(UninstallStage),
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
        progress: &dyn Fn(UninstallStage),
    ) -> Result<UninstallResult, String> {
        let uninst_cmd = app.uninstall_string.as_deref().ok_or_else(|| {
            format!(
                "No registered uninstall command found for application '{}'",
                app.name
            )
        })?;

        if app.is_running {
            progress(UninstallStage::ClosingApp);
            let _ = ProcessController::terminate_app(app);
        }

        progress(UninstallStage::StartingUninstaller);
        let outcome = platform
            .run_uninstaller_and_wait(uninst_cmd, wait.process_timeout, stop, &|| {
                progress(UninstallStage::UninstallerRunning)
            })
            .map_err(|e| e.to_string())?;

        Ok(Self::finish(platform, app, outcome, wait, stop, progress))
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
        ))
    }

    fn finish(
        platform: &dyn PlatformApplications,
        app: &InstalledAppInfo,
        outcome: UninstallerOutcome,
        wait: UninstallWait,
        stop: &AtomicBool,
        progress: &dyn Fn(UninstallStage),
    ) -> UninstallResult {
        progress(UninstallStage::ConfirmingRemoval);
        if !Self::wait_until_unregistered(platform, &app.id, wait, stop) {
            let message = match outcome {
                _ if stop.load(Ordering::SeqCst) => format!(
                    "Stopped waiting for the uninstaller of '{}'. If it is still open, finish it, then scan for leftovers in Leftover Hunter.",
                    app.name
                ),
                UninstallerOutcome::Exited(code) if code != 0 => format!(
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

        progress(UninstallStage::ScanningLeftovers);
        let leftovers = LeftoverScanner::scan_for_app(
            &app.name,
            app.publisher.as_deref(),
            app.install_location.as_deref(),
        );

        UninstallResult {
            app_id: app.id.clone(),
            app_name: app.name.clone(),
            success: true,
            message: format!("'{}' was uninstalled", app.name),
            leftovers: (!leftovers.items.is_empty()).then_some(leftovers),
        }
    }

    /// True once no installed app with `app_id` is registered. A listing error
    /// counts as still installed, so leftovers are never scanned on a guess.
    fn wait_until_unregistered(
        platform: &dyn PlatformApplications,
        app_id: &str,
        wait: UninstallWait,
        stop: &AtomicBool,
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
            std::thread::sleep(wait.poll_interval);
        }
    }
}
