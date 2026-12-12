//! Curated Safe Windows System Settings Catalog with Atomic Recovery & Readback.
//!
//! Adapted from MangoDisk (`mangodisk-core/src/system_settings` and
//! `mangodisk-platform/src/windows/system_settings.rs`, GPL-3.0-only, Copyright (C) harry0703)
//! for FreeMyDisk (GPL-3.0).
//!
//! Includes ONLY safe Explorer, Taskbar, Privacy/AI-Telemetry, Gaming/UI, and Developer/FS
//! settings. Dangerous security-weakening tweaks (disabling Defender, SmartScreen, VBS,
//! SMB2, System Restore, or Windows Update) are intentionally excluded.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TweakCategory {
    Explorer,
    Taskbar,
    Privacy,
    Gaming,
    Storage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RegistryValueSpec {
    Dword(u32),
    Text(String),
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegHive {
    Hkcu,
    Hklm,
}

#[derive(Debug, Clone, Copy)]
enum BuildGate {
    Any,
    AtLeast(u32),
}

impl BuildGate {
    fn matches(self, build: u32) -> bool {
        match self {
            Self::Any => true,
            Self::AtLeast(min) => build == 0 || build >= min,
        }
    }
}

struct TweakDef {
    id: &'static str,
    category: TweakCategory,
    title: &'static str,
    description: &'static str,
    hive: RegHive,
    subkey: &'static str,
    value_name: &'static str,
    optimized: TweakTarget,
    default_val: TweakTarget,
    delete_tree_on_reset: Option<&'static str>,
    build_gate: BuildGate,
    requires_explorer_restart: bool,
}

#[derive(Debug, Clone, Copy)]
enum TweakTarget {
    Dword(u32),
    Text(&'static str),
    Missing,
}

impl TweakTarget {
    fn to_spec(self) -> RegistryValueSpec {
        match self {
            Self::Dword(v) => RegistryValueSpec::Dword(v),
            Self::Text(s) => RegistryValueSpec::Text(s.to_string()),
            Self::Missing => RegistryValueSpec::Missing,
        }
    }
}

#[allow(clippy::too_many_arguments)]
const fn hkcu_dword(
    id: &'static str,
    category: TweakCategory,
    title: &'static str,
    description: &'static str,
    subkey: &'static str,
    value_name: &'static str,
    optimized: u32,
    default_val: u32,
    build_gate: BuildGate,
    requires_explorer_restart: bool,
) -> TweakDef {
    TweakDef {
        id,
        category,
        title,
        description,
        hive: RegHive::Hkcu,
        subkey,
        value_name,
        optimized: TweakTarget::Dword(optimized),
        default_val: TweakTarget::Dword(default_val),
        delete_tree_on_reset: None,
        build_gate,
        requires_explorer_restart,
    }
}

#[allow(clippy::too_many_arguments)]
const fn hklm_dword(
    id: &'static str,
    category: TweakCategory,
    title: &'static str,
    description: &'static str,
    subkey: &'static str,
    value_name: &'static str,
    optimized: u32,
    default_val: u32,
    build_gate: BuildGate,
    requires_explorer_restart: bool,
) -> TweakDef {
    TweakDef {
        id,
        category,
        title,
        description,
        hive: RegHive::Hklm,
        subkey,
        value_name,
        optimized: TweakTarget::Dword(optimized),
        default_val: TweakTarget::Dword(default_val),
        delete_tree_on_reset: None,
        build_gate,
        requires_explorer_restart,
    }
}

const CATALOG: &[TweakDef] = &[
    // ── Explorer (12) ────────────────────────────────────────────────────────
    hkcu_dword(
        "windows.explorer.show-file-extensions",
        TweakCategory::Explorer,
        "Show file extensions",
        "Display .exe, .rs, .json and all other file extensions in File Explorer.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "HideFileExt",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.show-hidden-files",
        TweakCategory::Explorer,
        "Show hidden files and folders",
        "Make .git, .env, AppData, and hidden folders visible in File Explorer.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "Hidden",
        1,
        2,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.launch-this-pc",
        TweakCategory::Explorer,
        "Open File Explorer to This PC",
        "Launch directly into drives instead of the Home / Quick Access tab.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "LaunchTo",
        1,
        2,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.compact-mode",
        TweakCategory::Explorer,
        "Explorer compact view (Win11)",
        "Reduces excess padding between file rows in Windows 11 File Explorer.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "UseCompactMode",
        1,
        0,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hkcu_dword(
        "windows.explorer.show-full-path",
        TweakCategory::Explorer,
        "Display full path in title bar",
        "Shows the full directory path in the File Explorer window title bar.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\CabinetState",
        "FullPath",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.show-operation-details",
        TweakCategory::Explorer,
        "Always expand file transfer details",
        "Automatically expands throughput graph and transfer stats when copying/moving files.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\OperationStatusManager",
        "EnthusiastMode",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.hide-sync-notifications",
        TweakCategory::Explorer,
        "Hide sync provider ads in Explorer",
        "Removes promotional sync provider banners above file lists.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "ShowSyncProviderNotifications",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.hide-recent-files",
        TweakCategory::Explorer,
        "Hide recent files in Quick Access",
        "Removes recently opened files from the File Explorer Home view.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer",
        "ShowRecent",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.hide-frequent-folders",
        TweakCategory::Explorer,
        "Hide frequent folders in Quick Access",
        "Keeps only manually pinned folders in Quick Access.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer",
        "ShowFrequent",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.disable-aero-shake",
        TweakCategory::Explorer,
        "Disable Aero Shake (title-bar shake)",
        "Prevents accidentally minimizing all background windows when dragging a window.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "DisallowShaking",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.explorer.disable-sharing-wizard",
        TweakCategory::Explorer,
        "Disable Sharing Wizard",
        "Uses the classic permissions UI instead of the simplified sharing wizard.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "SharingWizardOn",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    TweakDef {
        id: "windows.explorer.classic-context-menu",
        category: TweakCategory::Explorer,
        title: "Classic Windows 10 context menu (Win11)",
        description:
            "Shows the full right-click menu immediately without clicking 'Show more options'.",
        hive: RegHive::Hkcu,
        subkey: r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32",
        value_name: "",
        optimized: TweakTarget::Text(""),
        default_val: TweakTarget::Missing,
        delete_tree_on_reset: Some(
            r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}",
        ),
        build_gate: BuildGate::AtLeast(22_000),
        requires_explorer_restart: true,
    },
    // ── Taskbar & Start (10) ─────────────────────────────────────────────────
    hkcu_dword(
        "windows.taskbar.enable-end-task",
        TweakCategory::Taskbar,
        "Enable End Task on taskbar right-click (Win11)",
        "Adds an immediate End Task option to taskbar window context menus.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings",
        "TaskbarEndTask",
        1,
        0,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hkcu_dword(
        "windows.taskbar.show-seconds",
        TweakCategory::Taskbar,
        "Show seconds in taskbar clock",
        "Displays seconds in the system tray clock.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "ShowSecondsInSystemClock",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.taskbar.align-left",
        TweakCategory::Taskbar,
        "Align taskbar to the left (Win11)",
        "Moves the Start button and taskbar icons to the classic left corner.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarAl",
        0,
        1,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hkcu_dword(
        "windows.taskbar.hide-task-view",
        TweakCategory::Taskbar,
        "Hide Task View button",
        "Frees taskbar space by hiding the Task View icon.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "ShowTaskViewButton",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.taskbar.hide-chat",
        TweakCategory::Taskbar,
        "Hide Chat / Teams taskbar icon (Win11)",
        "Hides the built-in Microsoft Chat icon on the Windows 11 taskbar.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarMn",
        0,
        1,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hkcu_dword(
        "windows.taskbar.disable-animations",
        TweakCategory::Taskbar,
        "Disable taskbar animations",
        "Removes taskbar hover and window switching animation delays.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarAnimations",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.taskbar.disable-flashing",
        TweakCategory::Taskbar,
        "Disable taskbar icon flashing (Win11)",
        "Prevents background applications from repeatedly flashing orange on the taskbar.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarFlashing",
        0,
        1,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hkcu_dword(
        "windows.start.disable-recommendations",
        TweakCategory::Taskbar,
        "Disable Start menu recommendations (Win11)",
        "Turns off promotional app and tip cards in the Windows 11 Start menu.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "Start_IrisRecommendations",
        0,
        1,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hkcu_dword(
        "windows.start.disable-account-notifications",
        TweakCategory::Taskbar,
        "Hide Microsoft account notifications in Start",
        "Suppresses backup and Microsoft 365 upsell badges in the Start menu.",
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "Start_AccountNotifications",
        0,
        1,
        BuildGate::AtLeast(22_000),
        false,
    ),
    hklm_dword(
        "windows.search.disable-web-suggestions",
        TweakCategory::Taskbar,
        "Disable Bing web search in Start menu",
        "Restricts Start search to local files and apps for instant results.",
        r"SOFTWARE\Policies\Microsoft\Windows\Explorer",
        "DisableSearchBoxSuggestions",
        1,
        0,
        BuildGate::Any,
        true,
    ),
    // ── Privacy & AI Telemetry (14) ──────────────────────────────────────────
    hkcu_dword(
        "windows.privacy.disable-advertising-id",
        TweakCategory::Privacy,
        "Disable Windows Advertising ID",
        "Prevents apps from tracking cross-app activity via the system Advertising ID.",
        r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
        "Enabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.privacy.disable-tailored-experiences",
        TweakCategory::Privacy,
        "Disable tailored telemetry tips",
        "Stops Windows from using diagnostic data for personalized tips and ads.",
        r"Software\Microsoft\Windows\CurrentVersion\Privacy",
        "TailoredExperiencesWithDiagnosticDataEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.privacy.disable-activity-publishing",
        TweakCategory::Privacy,
        "Disable activity history logging",
        "Stops recording local history of opened apps and documents.",
        r"Software\Microsoft\Windows\CurrentVersion\Privacy",
        "PublishUserActivities",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.privacy.disable-activity-upload",
        TweakCategory::Privacy,
        "Disable activity history cloud upload",
        "Prevents syncing activity history to Microsoft servers.",
        r"Software\Microsoft\Windows\CurrentVersion\Privacy",
        "UploadUserActivities",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.privacy.disable-feedback-requests",
        TweakCategory::Privacy,
        "Disable Windows feedback prompts",
        "Suppresses periodic 'Rate Windows' feedback popups.",
        r"Software\Microsoft\Siuf\Rules",
        "NumberOfSIUFInPeriod",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.content.disable-silent-app-installs",
        TweakCategory::Privacy,
        "Disable silent sponsored app installs",
        "Stops Windows from automatically installing promoted Store apps.",
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SilentInstalledAppsEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.content.disable-suggestions",
        TweakCategory::Privacy,
        "Disable Windows tips and suggestions",
        "Turns off popup feature tips across the shell.",
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SoftLandingEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.content.disable-lock-screen-tips",
        TweakCategory::Privacy,
        "Disable lock screen tips and facts",
        "Removes promotional overlay cards from the Windows lock screen.",
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "RotatingLockScreenOverlayEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.content.disable-welcome-experience",
        TweakCategory::Privacy,
        "Disable post-update welcome experience",
        "Skips full-screen setup wizards after monthly Windows updates.",
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SubscribedContent-310093Enabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.content.disable-usage-tips",
        TweakCategory::Privacy,
        "Disable recommendations in Windows Settings",
        "Hides promotional recommendation cards inside the Settings app.",
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SubscribedContent-338389Enabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hklm_dword(
        "windows.ai.disable-recall-snapshots",
        TweakCategory::Privacy,
        "Disable Windows AI Recall snapshots (24H2+)",
        "Prevents background screen capture snapshots by Windows AI Recall.",
        r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI",
        "DisableAIDataAnalysis",
        1,
        0,
        BuildGate::AtLeast(26_100),
        false,
    ),
    hklm_dword(
        "windows.ai.disable-copilot",
        TweakCategory::Privacy,
        "Disable built-in Windows Copilot",
        "Turns off the integrated Windows Copilot sidebar to save RAM and background activity.",
        r"SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot",
        "TurnOffWindowsCopilot",
        1,
        0,
        BuildGate::AtLeast(22_000),
        true,
    ),
    hklm_dword(
        "windows.edge.disable-sidebar",
        TweakCategory::Privacy,
        "Disable Microsoft Edge Sidebar",
        "Turns off the Edge Sidebar widget and its background service.",
        r"SOFTWARE\Policies\Microsoft\Edge",
        "HubsSidebarEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hklm_dword(
        "windows.edge.disable-recommendations",
        TweakCategory::Privacy,
        "Disable Microsoft Edge recommendations",
        "Suppresses Spotlight experiences and promotional banners in Edge.",
        r"SOFTWARE\Policies\Microsoft\Edge",
        "SpotlightExperiencesAndRecommendationsEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    // ── Gaming & UI Responsiveness (7) ───────────────────────────────────────
    hkcu_dword(
        "windows.gaming.enable-game-mode",
        TweakCategory::Gaming,
        "Enable Windows Game Mode",
        "Prioritizes CPU/GPU scheduling for active 3D applications and games.",
        r"Software\Microsoft\GameBar",
        "AutoGameModeEnabled",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.gaming.disable-capture",
        TweakCategory::Gaming,
        "Disable background screen capture (Game DVR)",
        "Removes background video capture overhead on GPU and disk.",
        r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
        "AppCaptureEnabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.gaming.disable-game-dvr",
        TweakCategory::Gaming,
        "Disable GameDVR in GameConfigStore",
        "Fully disables Xbox Game Bar clip buffering.",
        r"System\GameConfigStore",
        "GameDVR_Enabled",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.gaming.disable-game-bar-tips",
        TweakCategory::Gaming,
        "Disable Xbox Game Bar startup tips",
        "Hides the 'Press Win+G' banner when launching games or WebGL apps.",
        r"Software\Microsoft\GameBar",
        "ShowStartupPanel",
        0,
        1,
        BuildGate::Any,
        false,
    ),
    TweakDef {
        id: "windows.desktop.reduce-menu-delay",
        category: TweakCategory::Gaming,
        title: "Reduce menu open delay (50 ms)",
        description: "Lowers MenuShowDelay from 400 ms to 50 ms so submenus feel snappier.",
        hive: RegHive::Hkcu,
        subkey: r"Control Panel\Desktop",
        value_name: "MenuShowDelay",
        optimized: TweakTarget::Text("50"),
        default_val: TweakTarget::Text("400"),
        delete_tree_on_reset: None,
        build_gate: BuildGate::Any,
        requires_explorer_restart: false,
    },
    hklm_dword(
        "windows.gaming.enable-hardware-gpu-scheduling",
        TweakCategory::Gaming,
        "Hardware-Accelerated GPU Scheduling (HAGS)",
        "Offloads VRAM scheduling to the GPU processor (reboot required).",
        r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
        "HwSchMode",
        2,
        1,
        BuildGate::Any,
        false,
    ),
    hklm_dword(
        "windows.performance.disable-network-throttling",
        TweakCategory::Gaming,
        "Disable multimedia network throttling",
        "Removes the NetworkThrottlingIndex packet cap during audio/video playback.",
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile",
        "NetworkThrottlingIndex",
        0xFFFF_FFFF,
        10,
        BuildGate::Any,
        false,
    ),
    // ── Storage & Developer (5) ──────────────────────────────────────────────
    hklm_dword(
        "windows.storage.long-paths",
        TweakCategory::Storage,
        "Enable Win32 Long Paths (> 260 chars)",
        "Eliminates MAX_PATH failures for Node.js, pnpm, Rust, and git worktrees.",
        r"SYSTEM\CurrentControlSet\Control\FileSystem",
        "LongPathsEnabled",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hklm_dword(
        "windows.storage.disable-ntfs-last-access",
        TweakCategory::Storage,
        "Disable NTFS last-access timestamps",
        "Reduces SSD metadata writes when reading large source trees.",
        r"SYSTEM\CurrentControlSet\Control\FileSystem",
        "NtfsDisableLastAccessUpdate",
        0x8000_0001,
        0x8000_0000,
        BuildGate::Any,
        false,
    ),
    hkcu_dword(
        "windows.performance.disable-background-store-apps",
        TweakCategory::Storage,
        "Limit background UWP Store apps",
        "Saves RAM and CPU by preventing background Store apps from waking up.",
        r"Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications",
        "GlobalUserDisabled",
        1,
        0,
        BuildGate::Any,
        false,
    ),
    hklm_dword(
        "windows.performance.reduce-crash-dump",
        TweakCategory::Storage,
        "Use small minidump instead of full MEMORY.DMP",
        "Switches CrashDumpEnabled to 256 KB minidumps instead of multi-gigabyte RAM dumps on C:.",
        r"SYSTEM\CurrentControlSet\Control\CrashControl",
        "CrashDumpEnabled",
        3,
        7,
        BuildGate::Any,
        false,
    ),
    hklm_dword(
        "windows.update.prevent-restart-when-logged-on",
        TweakCategory::Storage,
        "Prevent Windows Update auto-reboot while logged in",
        "Stops Windows Update from restarting the PC automatically during active sessions.",
        r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU",
        "NoAutoRebootWithLoggedOnUsers",
        1,
        0,
        BuildGate::Any,
        false,
    ),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemTweakItem {
    pub id: String,
    pub category: TweakCategory,
    pub title: String,
    pub description: String,
    pub applied: bool,
    pub applicable: bool,
    pub requires_admin: bool,
    pub requires_explorer_restart: bool,
    pub current_value: String,
    pub optimized_value: String,
    pub has_backup: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemTweaksOverview {
    pub windows_build: u32,
    pub is_elevated: bool,
    pub total_count: usize,
    pub applied_count: usize,
    pub backup_count: usize,
    pub items: Vec<SystemTweakItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemTweakActionResult {
    pub id: String,
    pub success: bool,
    pub applied: bool,
    pub message: String,
    pub requires_explorer_restart: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RecoveryRecord {
    schema_version: u32,
    updated_at_ms: u64,
    originals: Vec<RecoveryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RecoveryEntry {
    id: String,
    original: RegistryValueSpec,
}

fn recovery_file_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("FreeMyDisk")
        .join("system-settings-recovery.json")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn load_recovery(path: &Path) -> RecoveryRecord {
    let Ok(bytes) = fs::read(path) else {
        return RecoveryRecord {
            schema_version: 1,
            updated_at_ms: 0,
            originals: Vec::new(),
        };
    };
    serde_json::from_slice(&bytes).unwrap_or(RecoveryRecord {
        schema_version: 1,
        updated_at_ms: 0,
        originals: Vec::new(),
    })
}

fn save_recovery(path: &Path, rec: &RecoveryRecord) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create recovery dir: {e}"))?;
    }
    let bytes = serde_json::to_vec_pretty(rec)
        .map_err(|e| format!("Failed to serialize recovery file: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &bytes).map_err(|e| format!("Failed to write recovery temp file: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("Failed to commit recovery file: {e}"))?;
    Ok(())
}

#[cfg(windows)]
fn current_windows_build() -> u32 {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .ok()
        .and_then(|k| {
            k.get_value::<String, _>("CurrentBuildNumber")
                .or_else(|_| k.get_value::<String, _>("CurrentBuild"))
                .ok()
        })
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0)
}

#[cfg(not(windows))]
fn current_windows_build() -> u32 {
    0
}

#[cfg(windows)]
fn read_tweak_value(def: &TweakDef) -> RegistryValueSpec {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let root = match def.hive {
        RegHive::Hkcu => RegKey::predef(HKEY_CURRENT_USER),
        RegHive::Hklm => RegKey::predef(HKEY_LOCAL_MACHINE),
    };
    let Ok(key) = root.open_subkey(def.subkey) else {
        return RegistryValueSpec::Missing;
    };
    match def.optimized {
        TweakTarget::Dword(_) => match key.get_value::<u32, _>(def.value_name) {
            Ok(v) => RegistryValueSpec::Dword(v),
            Err(_) => RegistryValueSpec::Missing,
        },
        TweakTarget::Text(_) | TweakTarget::Missing => {
            match key.get_value::<String, _>(def.value_name) {
                Ok(v) => RegistryValueSpec::Text(v),
                Err(_) => RegistryValueSpec::Missing,
            }
        }
    }
}

#[cfg(not(windows))]
fn read_tweak_value(_def: &TweakDef) -> RegistryValueSpec {
    RegistryValueSpec::Missing
}

#[cfg(windows)]
fn write_tweak_value(def: &TweakDef, target: &RegistryValueSpec) -> Result<(), String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let root = match def.hive {
        RegHive::Hkcu => RegKey::predef(HKEY_CURRENT_USER),
        RegHive::Hklm => RegKey::predef(HKEY_LOCAL_MACHINE),
    };

    match target {
        RegistryValueSpec::Missing => {
            if let Some(tree) = def.delete_tree_on_reset {
                let _ = root.delete_subkey_all(tree);
                return Ok(());
            }
            if let Ok(key) = root.open_subkey_with_flags(
                def.subkey,
                winreg::enums::KEY_READ | winreg::enums::KEY_WRITE,
            ) {
                let _ = key.delete_value(def.value_name);
            }
            Ok(())
        }
        RegistryValueSpec::Dword(val) => {
            let (key, _) = root.create_subkey(def.subkey).map_err(|e| {
                if def.hive == RegHive::Hklm {
                    format!("Administrator privileges are required to write HKLM: {e}")
                } else {
                    format!("Registry write error: {e}")
                }
            })?;
            key.set_value(def.value_name, val)
                .map_err(|e| format!("Failed to write registry value: {e}"))
        }
        RegistryValueSpec::Text(val) => {
            let (key, _) = root.create_subkey(def.subkey).map_err(|e| {
                if def.hive == RegHive::Hklm {
                    format!("Administrator privileges are required to write HKLM: {e}")
                } else {
                    format!("Registry write error: {e}")
                }
            })?;
            key.set_value(def.value_name, val)
                .map_err(|e| format!("Failed to write registry string value: {e}"))
        }
    }
}

#[cfg(not(windows))]
fn write_tweak_value(_def: &TweakDef, _target: &RegistryValueSpec) -> Result<(), String> {
    Err("Windows-only feature".to_string())
}

#[cfg(windows)]
fn broadcast_setting_change() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };
    let wide: Vec<u16> = "Environment\0".encode_utf16().collect();
    // SAFETY: Broadcasts standard `WM_SETTINGCHANGE` with timeout so hung windows never block.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            wide.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            500,
            std::ptr::null_mut(),
        );
    }
}

#[cfg(not(windows))]
fn broadcast_setting_change() {}

fn value_matches_optimized(def: &TweakDef, current: &RegistryValueSpec) -> bool {
    if def.id == "windows.storage.disable-ntfs-last-access" {
        // Windows stores user-managed disabled as 1 or 0x80000001, system-managed disabled as 0x80000003.
        return matches!(
            current,
            RegistryValueSpec::Dword(1 | 0x8000_0001 | 0x8000_0003)
        );
    }
    *current == def.optimized.to_spec()
}

fn format_spec(spec: &RegistryValueSpec) -> String {
    match spec {
        RegistryValueSpec::Dword(v) => format!("{v}"),
        RegistryValueSpec::Text(s) if s.is_empty() => "\"\"".to_string(),
        RegistryValueSpec::Text(s) => s.clone(),
        RegistryValueSpec::Missing => "default (unset)".to_string(),
    }
}

pub fn get_system_tweaks_overview() -> SystemTweaksOverview {
    use freemydisk_platform::{get_platform, PlatformElevation};
    let build = current_windows_build();
    let is_elevated = get_platform().is_elevated();
    let recovery = load_recovery(&recovery_file_path());
    let mut items = Vec::with_capacity(CATALOG.len());
    let mut applied_count = 0usize;

    for def in CATALOG {
        let applicable = def.build_gate.matches(build);
        let current = read_tweak_value(def);
        let applied = applicable && value_matches_optimized(def, &current);
        if applied {
            applied_count += 1;
        }
        let has_backup = recovery.originals.iter().any(|e| e.id == def.id);
        items.push(SystemTweakItem {
            id: def.id.to_string(),
            category: def.category,
            title: def.title.to_string(),
            description: def.description.to_string(),
            applied,
            applicable,
            requires_admin: def.hive == RegHive::Hklm,
            requires_explorer_restart: def.requires_explorer_restart,
            current_value: format_spec(&current),
            optimized_value: format_spec(&def.optimized.to_spec()),
            has_backup,
        });
    }

    SystemTweaksOverview {
        windows_build: build,
        is_elevated,
        total_count: items.len(),
        applied_count,
        backup_count: recovery.originals.len(),
        items,
    }
}

pub fn set_system_tweak(id: &str, enable: bool) -> SystemTweakActionResult {
    let Some(def) = CATALOG.iter().find(|d| d.id == id) else {
        return SystemTweakActionResult {
            id: id.to_string(),
            success: false,
            applied: false,
            message: format!("Unknown setting: {id}"),
            requires_explorer_restart: false,
        };
    };

    let build = current_windows_build();
    if !def.build_gate.matches(build) {
        return SystemTweakActionResult {
            id: id.to_string(),
            success: false,
            applied: false,
            message: format!("Setting does not apply to Windows build {build}"),
            requires_explorer_restart: false,
        };
    }

    let rec_path = recovery_file_path();
    let mut recovery = load_recovery(&rec_path);
    let before = read_tweak_value(def);

    if enable {
        // Persist original value before first mutation (never overwrite existing baseline!).
        if !recovery.originals.iter().any(|e| e.id == def.id) {
            recovery.originals.push(RecoveryEntry {
                id: def.id.to_string(),
                original: before,
            });
            recovery.updated_at_ms = now_ms();
            if let Err(e) = save_recovery(&rec_path, &recovery) {
                return SystemTweakActionResult {
                    id: id.to_string(),
                    success: false,
                    applied: false,
                    message: format!("Failed to save recovery backup: {e}"),
                    requires_explorer_restart: false,
                };
            }
        }
        let target = def.optimized.to_spec();
        if let Err(e) = write_tweak_value(def, &target) {
            return SystemTweakActionResult {
                id: id.to_string(),
                success: false,
                applied: false,
                message: e,
                requires_explorer_restart: false,
            };
        }
        let after = read_tweak_value(def);
        let ok = value_matches_optimized(def, &after);
        broadcast_setting_change();
        SystemTweakActionResult {
            id: id.to_string(),
            success: ok,
            applied: ok,
            message: if ok {
                "Applied and verified via registry readback".to_string()
            } else {
                "Registry write succeeded, but readback value did not match".to_string()
            },
            requires_explorer_restart: def.requires_explorer_restart,
        }
    } else {
        let restore_target = recovery
            .originals
            .iter()
            .find(|e| e.id == def.id)
            .map(|e| e.original.clone())
            .unwrap_or_else(|| def.default_val.to_spec());

        if let Err(e) = write_tweak_value(def, &restore_target) {
            return SystemTweakActionResult {
                id: id.to_string(),
                success: false,
                applied: value_matches_optimized(def, &read_tweak_value(def)),
                message: e,
                requires_explorer_restart: false,
            };
        }
        recovery.originals.retain(|e| e.id != def.id);
        recovery.updated_at_ms = now_ms();
        let _ = save_recovery(&rec_path, &recovery);
        broadcast_setting_change();
        let applied = value_matches_optimized(def, &read_tweak_value(def));
        SystemTweakActionResult {
            id: id.to_string(),
            success: !applied,
            applied,
            message: "Restored original value".to_string(),
            requires_explorer_restart: def.requires_explorer_restart,
        }
    }
}

pub fn undo_all_system_tweaks() -> Result<usize, String> {
    let rec_path = recovery_file_path();
    let recovery = load_recovery(&rec_path);
    if recovery.originals.is_empty() {
        return Ok(0);
    }
    let ids: Vec<String> = recovery.originals.iter().map(|e| e.id.clone()).collect();
    let mut restored = 0usize;
    let mut errors = Vec::new();
    for id in ids {
        let res = set_system_tweak(&id, false);
        if res.success {
            restored += 1;
        } else {
            errors.push(format!("{id}: {}", res.message));
        }
    }
    if errors.is_empty() {
        Ok(restored)
    } else {
        Err(format!(
            "Restored {restored}, errors: {}",
            errors.join("; ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_ids_are_unique_and_exclude_high_risk_security_disables() {
        let mut seen = HashSet::new();
        for def in CATALOG {
            assert!(seen.insert(def.id), "duplicate tweak id: {}", def.id);
            assert!(!def.id.contains("disable-defender"));
            assert!(!def.id.contains("disable-smartscreen"));
            assert!(!def.id.contains("disable-vbs"));
            assert!(!def.id.contains("disable-system-restore"));
            assert!(!def.id.contains("disable-smb2"));
            assert!(!def.title.is_empty());
            assert!(!def.description.is_empty());
        }
        assert_eq!(CATALOG.len(), 48);
    }

    #[test]
    fn recovery_file_roundtrip_is_atomic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("system-settings-recovery.json");
        let rec = RecoveryRecord {
            schema_version: 1,
            updated_at_ms: 12345,
            originals: vec![RecoveryEntry {
                id: "windows.explorer.show-file-extensions".to_string(),
                original: RegistryValueSpec::Dword(1),
            }],
        };
        save_recovery(&path, &rec).unwrap();
        let loaded = load_recovery(&path);
        assert_eq!(loaded.originals.len(), 1);
        assert_eq!(loaded.originals[0].original, RegistryValueSpec::Dword(1));
    }
}
