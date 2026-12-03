//! The uninstall flow only scans for leftovers once the app is really gone.

use freemydisk_core::applications::uninstall::{
    UninstallOrchestrator, UninstallStage, UninstallWait,
};
use freemydisk_core::applications::InstalledAppInfo;
use freemydisk_platform::{
    PlatformApplications, PlatformError, RawInstalledApp, RawRunningProcess, RawUwpApp,
    UninstallerOutcome,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

const APP_ID: &str = "HKCU\\Uninstall\\FmdTestApp";

/// Reports the app as installed for the first `installed_for` listings.
struct FakePlatform {
    outcome: Result<UninstallerOutcome, ()>,
    installed_for: usize,
    listings: AtomicUsize,
}

impl FakePlatform {
    fn new(outcome: Result<UninstallerOutcome, ()>, installed_for: usize) -> Self {
        Self {
            outcome,
            installed_for,
            listings: AtomicUsize::new(0),
        }
    }
}

impl PlatformApplications for FakePlatform {
    fn list_installed_apps(&self) -> Result<Vec<RawInstalledApp>, PlatformError> {
        let n = self.listings.fetch_add(1, Ordering::SeqCst);
        if n >= self.installed_for {
            return Ok(Vec::new());
        }
        Ok(vec![RawInstalledApp {
            id: APP_ID.to_string(),
            name: "FMD Test App".to_string(),
            publisher: None,
            display_version: None,
            install_location: None,
            uninstall_string: Some("uninstall.exe".to_string()),
            estimated_size_bytes: None,
            install_date: None,
            display_icon: None,
            icon_data: None,
        }])
    }
    fn list_running_processes(&self) -> Result<Vec<RawRunningProcess>, PlatformError> {
        Ok(Vec::new())
    }
    fn terminate_process(&self, _pid: u32) -> Result<(), PlatformError> {
        Ok(())
    }
    fn launch_uninstaller(&self, _uninstall_string: &str) -> Result<(), PlatformError> {
        Ok(())
    }
    fn run_uninstaller_and_wait(
        &self,
        _uninstall_string: &str,
        _elevate: bool,
        _timeout: Duration,
        _stop: &AtomicBool,
        started: &dyn Fn(),
    ) -> Result<UninstallerOutcome, PlatformError> {
        if self.outcome.is_ok() {
            started();
        }
        self.outcome.map_err(|()| {
            PlatformError::PermissionDenied("the administrator prompt was cancelled".to_string())
        })
    }
    fn list_uwp_apps(&self) -> Result<Vec<RawUwpApp>, PlatformError> {
        Ok(Vec::new())
    }
    fn uninstall_uwp_app(&self, _package_full_name: &str) -> Result<(), PlatformError> {
        Ok(())
    }
}

fn app() -> InstalledAppInfo {
    InstalledAppInfo {
        id: APP_ID.to_string(),
        // A name no real folder or registry key matches, so the scan finds nothing.
        name: "FmdNoSuchAppForUninstallTest".to_string(),
        publisher: None,
        display_version: None,
        install_location: None,
        uninstall_string: Some("uninstall.exe".to_string()),
        estimated_size_bytes: None,
        install_date: None,
        is_running: false,
        display_icon: None,
        icon_data: None,
    }
}

fn quick_wait() -> UninstallWait {
    UninstallWait {
        process_timeout: Duration::from_millis(10),
        registration_grace: Duration::from_millis(60),
        poll_interval: Duration::from_millis(5),
    }
}

#[test]
fn app_still_installed_after_uninstaller_is_not_scanned() {
    let platform = FakePlatform::new(Ok(UninstallerOutcome::Exited(0)), usize::MAX);
    let res = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        quick_wait(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(!res.success);
    assert!(res.leftovers.is_none());
    assert!(res.message.contains("still installed"));
}

#[test]
fn failed_uninstaller_reports_its_exit_code() {
    let platform = FakePlatform::new(Ok(UninstallerOutcome::Exited(1602)), usize::MAX);
    let res = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        quick_wait(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(!res.success);
    assert!(res.leftovers.is_none());
    assert!(res.message.contains("1602"));
}

#[test]
fn cancelled_elevation_is_an_error() {
    let platform = FakePlatform::new(Err(()), usize::MAX);
    let err = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        quick_wait(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap_err();
    assert!(err.contains("cancelled"));
}

#[test]
fn registration_that_disappears_later_counts_as_uninstalled() {
    // The uninstaller hands off to a child process: the entry goes away a few
    // polls after the launched process exits.
    let platform = FakePlatform::new(Ok(UninstallerOutcome::Exited(0)), 3);
    let res = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        UninstallWait {
            registration_grace: Duration::from_secs(5),
            ..quick_wait()
        },
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(res.success);
}

#[test]
fn stop_ends_the_wait_without_scanning() {
    // The app stays registered and the grace period is long; a set stop flag
    // must end the wait at once and report it, with no leftover scan.
    let platform = FakePlatform::new(Ok(UninstallerOutcome::Unobserved), usize::MAX);
    let started = std::time::Instant::now();
    let res = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        UninstallWait {
            registration_grace: Duration::from_secs(60),
            ..quick_wait()
        },
        &AtomicBool::new(true),
        &|_| {},
    )
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!res.success);
    assert!(res.leftovers.is_none());
    assert!(res.message.contains("Stopped waiting"));
}

#[test]
fn reports_each_step_in_order() {
    let platform = FakePlatform::new(Ok(UninstallerOutcome::Exited(0)), 0);
    let stages = std::sync::Mutex::new(Vec::new());
    let res = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        quick_wait(),
        &AtomicBool::new(false),
        &|p| {
            let mut s = stages.lock().unwrap();
            if s.last() != Some(&p.stage) {
                s.push(p.stage);
            }
        },
    )
    .unwrap();
    assert!(res.success);
    assert_eq!(
        *stages.lock().unwrap(),
        vec![
            UninstallStage::StartingUninstaller,
            UninstallStage::UninstallerRunning,
            UninstallStage::ConfirmingRemoval,
            UninstallStage::ScanningLeftovers,
        ]
    );
}

#[test]
fn failed_uninstaller_does_not_wait_the_full_grace_period() {
    // Office Click-to-Run exits with 17001 at once when it lacks rights; the
    // app stays registered. The wait must end after the short failure grace.
    let platform = FakePlatform::new(Ok(UninstallerOutcome::Exited(17001)), usize::MAX);
    let started = std::time::Instant::now();
    let res = UninstallOrchestrator::uninstall_and_scan_with(
        &platform,
        &app(),
        UninstallWait {
            registration_grace: Duration::from_secs(600),
            ..quick_wait()
        },
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!res.success);
    assert!(res.message.contains("17001"));
}
