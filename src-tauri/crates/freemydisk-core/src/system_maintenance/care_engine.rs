//! Conservative Registry Cleaner, 31 Windows Security Hardening checks with
//! pre-mutation Undo Journal, and Physical Drive Health (SMART / NVMe / dirty
//! volume check).
//!
//! Adapted for FreeMyDisk (GPL-3.0) from:
//! - `SSujitX/pc-toolkit-pro` (MIT License) — conservative orphaned registry
//!   rules (Uninstall / App Paths / SharedDLLs only), 31 security hardening
//!   checks, `reg.exe export` backup + Undo journal verifying `current == applied`.
//! - `nickshui/Win-Top` (MIT License) & `PooryaShadfar/Windows-Disk-Sweep` (MIT)
//!   — SSD/HDD wear, temperature, and volume dirty diagnostics.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(target_os = "windows")]
fn hidden_cmd(prog: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(prog);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(target_os = "windows")]
fn fnv64_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.to_ascii_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("FreeMyDisk");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(target_os = "windows")]
fn care_backups_dir() -> PathBuf {
    let dir = app_data_dir().join("care-backups");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn care_undo_path() -> PathBuf {
    app_data_dir().join("care-undo.json")
}

// ---------------------------------------------------------------------------
// Shared Undo Journal for Registry & Security
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CareUndoPayload {
    RegistryKeyDeleted {
        full_key: String,
        backup_file: String,
    },
    RegistryValueChanged {
        hive: String,
        subkey: String,
        value_name: String,
        /// `None` means the value did not exist prior to our change.
        previous_dword: Option<u32>,
        previous_str: Option<String>,
        applied_dword: Option<u32>,
        applied_str: Option<String>,
        deleted_value: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CareUndoEntry {
    pub id: String,
    pub category: String,
    pub label: String,
    pub applied_at: u64,
    pub undone_at: Option<u64>,
    pub payload: CareUndoPayload,
}

pub fn load_care_undo() -> Vec<CareUndoEntry> {
    let mut v: Vec<CareUndoEntry> = std::fs::read_to_string(care_undo_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    v.reverse();
    v
}

#[cfg(target_os = "windows")]
fn append_care_undo(entry: CareUndoEntry) -> Result<(), String> {
    let path = care_undo_path();
    let mut v: Vec<CareUndoEntry> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    v.push(entry);
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// 1. Conservative Registry Cleaner (Uninstall / App Paths / SharedDLLs ONLY)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathVerdict {
    Present,
    Missing,
    Unknown,
}

pub trait PathOracle {
    fn is_fixed_drive(&self, letter: char) -> bool;
    fn exists(&self, path: &str) -> bool;
    fn windows_dir_lower(&self) -> String;
    fn env_var(&self, name: &str) -> Option<String>;
}

pub fn expand_env_strict(raw: &str, wow32: bool, oracle: &dyn PathOracle) -> Option<String> {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('%')?;
        let name = &after[..end];
        let lookup = match (wow32, name.to_ascii_lowercase().as_str()) {
            (true, "programfiles") => "ProgramFiles(x86)",
            (true, "commonprogramfiles") => "CommonProgramFiles(x86)",
            _ => name,
        };
        out.push_str(&oracle.env_var(lookup)?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

pub fn judge_registry_path(raw: &str, wow32: bool, oracle: &dyn PathOracle) -> PathVerdict {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return PathVerdict::Unknown;
    }
    let views: &[bool] = if wow32 { &[true, false] } else { &[false] };
    let mut verdict = PathVerdict::Unknown;
    for &is_32 in views {
        let Some(expanded) = expand_env_strict(trimmed, is_32, oracle) else {
            return PathVerdict::Unknown;
        };
        let b = expanded.as_bytes();
        if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
            return PathVerdict::Unknown;
        }
        if !oracle.is_fixed_drive((b[0] as char).to_ascii_uppercase()) {
            return PathVerdict::Unknown;
        }
        let lower = expanded.to_ascii_lowercase();
        let win = oracle.windows_dir_lower();
        if !win.is_empty() && (lower == win || lower.starts_with(&format!("{win}\\"))) {
            return PathVerdict::Unknown;
        }
        if oracle.exists(&expanded) {
            return PathVerdict::Present;
        }
        verdict = PathVerdict::Missing;
    }
    verdict
}

pub fn command_target_exe(command: &str) -> String {
    let trimmed = command.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        return rest.split('"').next().unwrap_or_default().to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find(".exe") {
        let end = from + pos + 4;
        if trimmed[end..].is_empty() || trimmed[end..].starts_with(' ') {
            return trimmed[..end].to_string();
        }
        from = end;
    }
    trimmed.split(' ').next().unwrap_or_default().to_string()
}

pub fn icon_target_path(icon: &str) -> String {
    let unquoted = icon.trim().trim_matches('"');
    match unquoted.rfind(',') {
        Some(idx)
            if unquoted[idx + 1..]
                .trim()
                .trim_start_matches('-')
                .chars()
                .all(|c| c.is_ascii_digit()) =>
        {
            unquoted[..idx].trim().trim_matches('"').to_string()
        }
        _ => unquoted.to_string(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct UninstallProbe {
    pub display_name: String,
    pub uninstall_string: String,
    pub install_location: String,
    pub display_icon: String,
    pub windows_installer: bool,
    pub system_component: bool,
    pub is_wix_bundle: bool,
    pub parent_key_name: String,
}

pub fn is_orphan_uninstall_entry(
    entry: &UninstallProbe,
    wow32: bool,
    oracle: &dyn PathOracle,
) -> bool {
    if entry.display_name.trim().is_empty()
        || entry.windows_installer
        || entry.system_component
        || entry.is_wix_bundle
        || !entry.parent_key_name.trim().is_empty()
        || entry.uninstall_string.trim().is_empty()
    {
        return false;
    }
    let target_exe = command_target_exe(&entry.uninstall_string);
    // WiX Burn / VC++ Redistributable / .NET bundles cache installers in ProgramData\Package Cache
    // which Windows updates frequently prune while the runtime remains installed.
    if target_exe
        .to_ascii_lowercase()
        .contains(r"\programdata\package cache\")
    {
        return false;
    }
    if judge_registry_path(&target_exe, wow32, oracle) != PathVerdict::Missing {
        return false;
    }
    if !entry.install_location.trim().is_empty()
        && judge_registry_path(&entry.install_location, wow32, oracle) != PathVerdict::Missing
    {
        return false;
    }
    if !entry.display_icon.trim().is_empty()
        && judge_registry_path(&icon_target_path(&entry.display_icon), wow32, oracle)
            == PathVerdict::Present
    {
        return false;
    }
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrphanRegistryItem {
    pub id: String,
    /// "uninstall" | "app_path" | "shared_dll"
    pub kind: String,
    pub title: String,
    pub hive: String,
    pub subkey: String,
    pub value_name: Option<String>,
    pub missing_target: String,
    pub needs_admin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryCleanResult {
    pub cleaned: usize,
    pub skipped: usize,
    pub backup_dir: String,
    pub errors: Vec<String>,
}

#[cfg(target_os = "windows")]
struct LiveOracle {
    fixed_drives: HashSet<char>,
    windir: String,
}

#[cfg(target_os = "windows")]
impl LiveOracle {
    fn new() -> Self {
        let mut fixed_drives = HashSet::new();
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        const DRIVE_FIXED: u32 = 3;
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\\0", letter as char);
            let w: Vec<u16> = root.encode_utf16().collect();
            // SAFETY: `w` is a NUL-terminated UTF-16 drive root string.
            if unsafe { GetDriveTypeW(w.as_ptr()) } == DRIVE_FIXED {
                fixed_drives.insert(letter as char);
            }
        }
        let windir = std::env::var("SystemRoot")
            .or_else(|_| std::env::var("windir"))
            .unwrap_or_else(|_| r"C:\Windows".into())
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        Self {
            fixed_drives,
            windir,
        }
    }
}

#[cfg(target_os = "windows")]
impl PathOracle for LiveOracle {
    fn is_fixed_drive(&self, letter: char) -> bool {
        self.fixed_drives.contains(&letter.to_ascii_uppercase())
    }
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
    fn windows_dir_lower(&self) -> String {
        self.windir.clone()
    }
    fn env_var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

#[cfg(target_os = "windows")]
pub fn scan_orphan_registry_entries() -> Vec<OrphanRegistryItem> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    let oracle = LiveOracle::new();
    let mut out = Vec::new();

    let uninstall_roots = [
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            false,
        ),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            true,
        ),
        (
            "HKCU",
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            false,
        ),
    ];

    for (hive_str, hive, base_subkey, wow32) in uninstall_roots {
        let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(base_subkey, KEY_READ) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(sub) = root.open_subkey_with_flags(&name, KEY_READ) else {
                continue;
            };
            let probe = UninstallProbe {
                display_name: sub
                    .get_value::<String, _>("DisplayName")
                    .unwrap_or_default(),
                uninstall_string: sub
                    .get_value::<String, _>("UninstallString")
                    .unwrap_or_default(),
                install_location: sub
                    .get_value::<String, _>("InstallLocation")
                    .unwrap_or_default(),
                display_icon: sub
                    .get_value::<String, _>("DisplayIcon")
                    .unwrap_or_default(),
                windows_installer: sub.get_value::<u32, _>("WindowsInstaller").unwrap_or(0) == 1,
                system_component: sub.get_value::<u32, _>("SystemComponent").unwrap_or(0) == 1,
                is_wix_bundle: sub.get_value::<String, _>("BundleVersion").is_ok()
                    || sub.get_value::<String, _>("BundleProviderKey").is_ok(),
                parent_key_name: sub
                    .get_value::<String, _>("ParentKeyName")
                    .unwrap_or_default(),
            };
            if is_orphan_uninstall_entry(&probe, wow32, &oracle) {
                let subkey = format!(r"{base_subkey}\{name}");
                out.push(OrphanRegistryItem {
                    id: format!("uninstall:{hive_str}:{}", fnv64_hex(&subkey)),
                    kind: "uninstall".into(),
                    title: probe.display_name,
                    hive: hive_str.into(),
                    subkey,
                    value_name: None,
                    missing_target: command_target_exe(&probe.uninstall_string),
                    needs_admin: hive_str == "HKLM",
                });
            }
        }
    }

    let app_path_roots = [
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
            false,
        ),
        (
            "HKLM",
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths",
            true,
        ),
        (
            "HKCU",
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\App Paths",
            false,
        ),
    ];

    for (hive_str, hive, base_subkey, wow32) in app_path_roots {
        let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(base_subkey, KEY_READ) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(sub) = root.open_subkey_with_flags(&name, KEY_READ) else {
                continue;
            };
            let Ok(target) = sub.get_value::<String, _>("") else {
                continue;
            };
            if judge_registry_path(&target, wow32, &oracle) == PathVerdict::Missing {
                let subkey = format!(r"{base_subkey}\{name}");
                out.push(OrphanRegistryItem {
                    id: format!("app_path:{hive_str}:{}", fnv64_hex(&subkey)),
                    kind: "app_path".into(),
                    title: name,
                    hive: hive_str.into(),
                    subkey,
                    value_name: None,
                    missing_target: target,
                    needs_admin: hive_str == "HKLM",
                });
            }
        }
    }

    let shared_dll_roots = [
        (
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\SharedDLLs",
            false,
        ),
        (
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\SharedDLLs",
            true,
        ),
    ];

    for (subkey, wow32) in shared_dll_roots {
        let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(subkey, KEY_READ)
        else {
            continue;
        };
        for (val_name, _) in key.enum_values().flatten() {
            if judge_registry_path(&val_name, wow32, &oracle) == PathVerdict::Missing {
                let title = val_name
                    .rsplit('\\')
                    .next()
                    .unwrap_or(&val_name)
                    .to_string();
                out.push(OrphanRegistryItem {
                    id: format!(
                        "shared_dll:HKLM:{}",
                        fnv64_hex(&format!("{subkey}\\{val_name}"))
                    ),
                    kind: "shared_dll".into(),
                    title,
                    hive: "HKLM".into(),
                    subkey: subkey.into(),
                    value_name: Some(val_name.clone()),
                    missing_target: val_name,
                    needs_admin: true,
                });
            }
        }
    }

    out
}

#[cfg(not(target_os = "windows"))]
pub fn scan_orphan_registry_entries() -> Vec<OrphanRegistryItem> {
    Vec::new()
}

#[cfg(target_os = "windows")]
pub fn clean_orphan_registry_entries(ids: &[String]) -> RegistryCleanResult {
    let want: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let live = scan_orphan_registry_entries();
    let stamp = format!("{}", now_secs());
    let backup_dir = care_backups_dir().join(&stamp);
    let _ = std::fs::create_dir_all(&backup_dir);

    let mut cleaned = 0usize;
    let mut skipped = 0usize;
    let mut errors = Vec::new();
    let is_admin = freemydisk_platform::windows::is_elevated_windows();

    for item in live {
        if !want.contains(item.id.as_str()) {
            continue;
        }
        if item.needs_admin && !is_admin {
            skipped += 1;
            errors.push(format!("{}: administrator privileges required", item.title));
            continue;
        }

        let full_key = format!("{}\\{}", item.hive, item.subkey);
        let backup_file = backup_dir.join(format!("reg-{}.reg", fnv64_hex(&item.id)));
        let exported = hidden_cmd("reg")
            .args(["export", &full_key, &backup_file.to_string_lossy(), "/y"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            && std::fs::metadata(&backup_file).is_ok_and(|m| m.len() > 0);
        if !exported {
            skipped += 1;
            errors.push(format!(
                "{}: reg export backup failed — deletion aborted",
                item.title
            ));
            continue;
        }

        if let Some(ref val_name) = item.value_name {
            use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE};
            use winreg::RegKey;
            let prev = RegKey::predef(HKEY_LOCAL_MACHINE)
                .open_subkey_with_flags(&item.subkey, KEY_READ)
                .ok()
                .and_then(|k| k.get_value::<u32, _>(val_name).ok());
            match RegKey::predef(HKEY_LOCAL_MACHINE)
                .open_subkey_with_flags(&item.subkey, KEY_WRITE)
                .and_then(|k| k.delete_value(val_name))
            {
                Ok(()) => {
                    let _ = append_care_undo(CareUndoEntry {
                        id: format!("{}-regval", now_secs()),
                        category: "registry".into(),
                        label: format!("SharedDLL: {}", item.title),
                        applied_at: now_secs(),
                        undone_at: None,
                        payload: CareUndoPayload::RegistryValueChanged {
                            hive: item.hive,
                            subkey: item.subkey,
                            value_name: val_name.clone(),
                            previous_dword: prev,
                            previous_str: None,
                            applied_dword: None,
                            applied_str: None,
                            deleted_value: true,
                        },
                    });
                    cleaned += 1;
                }
                Err(e) => {
                    errors.push(format!("{}: {e}", item.title));
                }
            }
        } else {
            let deleted = hidden_cmd("reg")
                .args(["delete", &full_key, "/f"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if deleted {
                let _ = append_care_undo(CareUndoEntry {
                    id: format!("{}-regkey", now_secs()),
                    category: "registry".into(),
                    label: format!("Registry: {}", item.title),
                    applied_at: now_secs(),
                    undone_at: None,
                    payload: CareUndoPayload::RegistryKeyDeleted {
                        full_key,
                        backup_file: backup_file.to_string_lossy().into(),
                    },
                });
                cleaned += 1;
            } else {
                errors.push(format!("{}: reg delete failed", item.title));
            }
        }
    }

    RegistryCleanResult {
        cleaned,
        skipped,
        backup_dir: backup_dir.to_string_lossy().into(),
        errors,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn clean_orphan_registry_entries(_ids: &[String]) -> RegistryCleanResult {
    RegistryCleanResult {
        cleaned: 0,
        skipped: 0,
        backup_dir: String::new(),
        errors: vec!["Windows-only feature".into()],
    }
}

// ---------------------------------------------------------------------------
// 2. 31 Windows Security Hardening Checks (pc-toolkit-pro MIT)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum SecExpect {
    DwordEq(u32),
    DwordNe(u32),
    DwordAtLeast(u32),
    DwordAllBits(u32),
    StrNe(&'static str),
    Absent,
}

#[derive(Debug, Clone, Copy)]
enum SecAbsent {
    Dword(u32),
    Compliant,
    NonCompliant,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
enum SecFix {
    WriteDword(u32),
    WriteStr(&'static str),
    Delete,
    InfoOnly,
}

struct SecCheckDef {
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    group: &'static str,
    hive: &'static str,
    subkey: &'static str,
    value_name: &'static str,
    expect: SecExpect,
    absent: SecAbsent,
    fix: SecFix,
    risk: &'static str,
    needs_admin: bool,
}

const POLICIES_SYS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
const POLICIES_EXP: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const LSA_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Lsa";
const TS_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server";
const WINLOGON_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const DEFENDER_KEY: &str = r"SOFTWARE\Microsoft\Windows Defender";

const SECURITY_DEFS: &[SecCheckDef] = &[
    // UAC (4)
    SecCheckDef { id: "uacEnabled", title: "User Account Control (UAC)", detail: "Enables baseline administrative privilege isolation (EnableLUA=1).", group: "UAC", hive: "HKLM", subkey: POLICIES_SYS, value_name: "EnableLUA", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "uacSecureDesktop", title: "UAC Secure Desktop", detail: "Displays UAC elevation prompts on the secure desktop (PromptOnSecureDesktop=1).", group: "UAC", hive: "HKLM", subkey: POLICIES_SYS, value_name: "PromptOnSecureDesktop", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "uacAdminPrompt", title: "Admin Elevation Consent Prompt", detail: "Prevents silent elevation without prompting administrators (ConsentPromptBehaviorAdmin != 0).", group: "UAC", hive: "HKLM", subkey: POLICIES_SYS, value_name: "ConsentPromptBehaviorAdmin", expect: SecExpect::DwordNe(0), absent: SecAbsent::Dword(5), fix: SecFix::WriteDword(5), risk: "safe", needs_admin: true },
    SecCheckDef { id: "remoteUacFiltering", title: "Remote UAC Token Filtering", detail: "Removes LocalAccountTokenFilterPolicy=1 to restrict remote local-account administration.", group: "UAC", hive: "HKLM", subkey: POLICIES_SYS, value_name: "LocalAccountTokenFilterPolicy", expect: SecExpect::DwordNe(1), absent: SecAbsent::Compliant, fix: SecFix::Delete, risk: "safe", needs_admin: true },
    // SmartScreen (3)
    SecCheckDef { id: "smartScreenApps", title: "SmartScreen for Apps & Files", detail: "Checks downloaded executables before launching.", group: "SmartScreen", hive: "HKLM", subkey: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer", value_name: "SmartScreenEnabled", expect: SecExpect::StrNe("Off"), absent: SecAbsent::Compliant, fix: SecFix::WriteStr("Warn"), risk: "safe", needs_admin: true },
    SecCheckDef { id: "smartScreenPolicy", title: "No Policy Disabling SmartScreen", detail: "Removes EnableSmartScreen=0 policy override.", group: "SmartScreen", hive: "HKLM", subkey: r"SOFTWARE\Policies\Microsoft\Windows\System", value_name: "EnableSmartScreen", expect: SecExpect::DwordNe(0), absent: SecAbsent::Compliant, fix: SecFix::Delete, risk: "review", needs_admin: true },
    SecCheckDef { id: "smartScreenStoreApps", title: "SmartScreen for Store App Web Content", detail: "Enables EnableWebContentEvaluation=1 for the current user.", group: "SmartScreen", hive: "HKCU", subkey: r"Software\Microsoft\Windows\CurrentVersion\AppHost", value_name: "EnableWebContentEvaluation", expect: SecExpect::DwordNe(0), absent: SecAbsent::Compliant, fix: SecFix::WriteDword(1), risk: "safe", needs_admin: false },
    // AutoRun / AutoPlay (3)
    SecCheckDef { id: "autorunAllDrives", title: "Disable AutoRun on All Drives", detail: "Sets NoDriveTypeAutoRun=0xFF to block automatic execution from removable media.", group: "AutoRun", hive: "HKLM", subkey: POLICIES_EXP, value_name: "NoDriveTypeAutoRun", expect: SecExpect::DwordAllBits(0xFF), absent: SecAbsent::Dword(0x91), fix: SecFix::WriteDword(0xFF), risk: "safe", needs_admin: true },
    SecCheckDef { id: "autorunInf", title: "Disable autorun.inf Execution", detail: "Sets NoAutorun=1 to ignore autorun.inf commands.", group: "AutoRun", hive: "HKLM", subkey: POLICIES_EXP, value_name: "NoAutorun", expect: SecExpect::DwordEq(1), absent: SecAbsent::NonCompliant, fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "autoplay", title: "Disable Removable Media AutoPlay", detail: "Sets DisableAutoplay=1 for the current user.", group: "AutoRun", hive: "HKCU", subkey: r"Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers", value_name: "DisableAutoplay", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(0), fix: SecFix::WriteDword(1), risk: "review", needs_admin: false },
    // Network & LSA (10)
    SecCheckDef { id: "smb1Server", title: "Disable Legacy SMBv1 Server", detail: "Disables the insecure SMB 1.0 protocol (SMB1=0).", group: "Network & LSA", hive: "HKLM", subkey: r"SYSTEM\CurrentControlSet\Services\LanmanServer\Parameters", value_name: "SMB1", expect: SecExpect::DwordEq(0), absent: SecAbsent::Compliant, fix: SecFix::WriteDword(0), risk: "safe", needs_admin: true },
    SecCheckDef { id: "restrictAnonymousSam", title: "Restrict Anonymous SAM Enumeration", detail: "Sets RestrictAnonymousSAM=1 to protect local account enumeration.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "RestrictAnonymousSAM", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "restrictAnonymous", title: "Restrict Anonymous Share Enumeration", detail: "Sets RestrictAnonymous >= 1 to limit anonymous network access.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "RestrictAnonymous", expect: SecExpect::DwordAtLeast(1), absent: SecAbsent::Dword(0), fix: SecFix::WriteDword(1), risk: "review", needs_admin: true },
    SecCheckDef { id: "everyoneIncludesAnonymous", title: "Exclude Anonymous from Everyone Group", detail: "Ensures EveryoneIncludesAnonymous=0.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "EveryoneIncludesAnonymous", expect: SecExpect::DwordEq(0), absent: SecAbsent::Dword(0), fix: SecFix::WriteDword(0), risk: "safe", needs_admin: true },
    SecCheckDef { id: "noLmHash", title: "Disable Weak LM Password Hashes", detail: "Ensures NoLMHash=1.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "NoLMHash", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "lmCompatibility", title: "Enforce NTLMv2 Only (LmCompatibilityLevel >= 3)", detail: "Disables legacy LM/NTLMv1 authentication responses.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "LmCompatibilityLevel", expect: SecExpect::DwordAtLeast(3), absent: SecAbsent::Dword(3), fix: SecFix::WriteDword(3), risk: "safe", needs_admin: true },
    SecCheckDef { id: "limitBlankPasswords", title: "Block Network Logon with Blank Passwords", detail: "Ensures LimitBlankPasswordUse=1.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "LimitBlankPasswordUse", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "wdigestCredentials", title: "Disable WDigest Cleartext Credentials in RAM", detail: "Sets UseLogonCredential=0 to prevent plaintext credential caching.", group: "Network & LSA", hive: "HKLM", subkey: r"SYSTEM\CurrentControlSet\Control\SecurityProviders\WDigest", value_name: "UseLogonCredential", expect: SecExpect::DwordEq(0), absent: SecAbsent::Dword(0), fix: SecFix::WriteDword(0), risk: "safe", needs_admin: true },
    SecCheckDef { id: "lsaProtection", title: "LSASS Process Protection (RunAsPPL)", detail: "Enables Protected Process Light to harden credential memory.", group: "Network & LSA", hive: "HKLM", subkey: LSA_KEY, value_name: "RunAsPPL", expect: SecExpect::DwordAtLeast(1), absent: SecAbsent::Dword(0), fix: SecFix::WriteDword(1), risk: "review", needs_admin: true },
    SecCheckDef { id: "llmnr", title: "Disable LLMNR Multicast Name Resolution", detail: "Sets EnableMulticast=0 to mitigate local network spoofing.", group: "Network & LSA", hive: "HKLM", subkey: r"SOFTWARE\Policies\Microsoft\Windows NT\DNSClient", value_name: "EnableMulticast", expect: SecExpect::DwordEq(0), absent: SecAbsent::NonCompliant, fix: SecFix::WriteDword(0), risk: "review", needs_admin: true },
    // Exploit mitigation / scripting (5)
    SecCheckDef { id: "sehop", title: "Structured Exception Handling Overwrite Protection (SEHOP)", detail: "Ensures DisableExceptionChainValidation=0.", group: "Exploits & Scripting", hive: "HKLM", subkey: r"SYSTEM\CurrentControlSet\Control\Session Manager\kernel", value_name: "DisableExceptionChainValidation", expect: SecExpect::DwordEq(0), absent: SecAbsent::Dword(0), fix: SecFix::WriteDword(0), risk: "safe", needs_admin: true },
    SecCheckDef { id: "windowsScriptHost", title: "Disable Windows Script Host (.vbs/.js)", detail: "Mitigates accidental execution of malicious double-clicked scripts.", group: "Exploits & Scripting", hive: "HKCU", subkey: r"Software\Microsoft\Windows Script Host\Settings", value_name: "Enabled", expect: SecExpect::DwordEq(0), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(0), risk: "review", needs_admin: false },
    SecCheckDef { id: "alwaysInstallElevatedMachine", title: "Block AlwaysInstallElevated (HKLM)", detail: "Prevents privilege escalation via unprivileged MSI packages.", group: "Exploits & Scripting", hive: "HKLM", subkey: r"SOFTWARE\Policies\Microsoft\Windows\Installer", value_name: "AlwaysInstallElevated", expect: SecExpect::DwordNe(1), absent: SecAbsent::Compliant, fix: SecFix::Delete, risk: "safe", needs_admin: true },
    SecCheckDef { id: "alwaysInstallElevatedUser", title: "Block AlwaysInstallElevated (HKCU)", detail: "Removes per-user AlwaysInstallElevated policy.", group: "Exploits & Scripting", hive: "HKCU", subkey: r"Software\Policies\Microsoft\Windows\Installer", value_name: "AlwaysInstallElevated", expect: SecExpect::DwordNe(1), absent: SecAbsent::Compliant, fix: SecFix::Delete, risk: "safe", needs_admin: true },
    SecCheckDef { id: "pointAndPrint", title: "Harden Printer Driver Installation (PointAndPrint)", detail: "Removes insecure NoWarningNoElevationOnInstall=1 policy.", group: "Exploits & Scripting", hive: "HKLM", subkey: r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint", value_name: "NoWarningNoElevationOnInstall", expect: SecExpect::DwordNe(1), absent: SecAbsent::Compliant, fix: SecFix::Delete, risk: "safe", needs_admin: true },
    // Remote access (3)
    SecCheckDef { id: "remoteDesktop", title: "Disable Remote Desktop (RDP)", detail: "Sets fDenyTSConnections=1 (skip if you actively use RDP).", group: "Remote Access", hive: "HKLM", subkey: TS_KEY, value_name: "fDenyTSConnections", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "review", needs_admin: true },
    SecCheckDef { id: "remoteDesktopNla", title: "Require Network Level Authentication (NLA) for RDP", detail: "Sets UserAuthentication=1 to require auth before establishing an RDP session.", group: "Remote Access", hive: "HKLM", subkey: r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp", value_name: "UserAuthentication", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(1), risk: "safe", needs_admin: true },
    SecCheckDef { id: "remoteAssistance", title: "Disable Remote Assistance", detail: "Sets fAllowToGetHelp=0.", group: "Remote Access", hive: "HKLM", subkey: r"SYSTEM\CurrentControlSet\Control\Remote Assistance", value_name: "fAllowToGetHelp", expect: SecExpect::DwordEq(0), absent: SecAbsent::Dword(1), fix: SecFix::WriteDword(0), risk: "review", needs_admin: true },
    // Informational & Defender (3) -> total 31 checks
    SecCheckDef { id: "autoLogonPassword", title: "No Plaintext AutoLogon Password (Winlogon)", detail: "Verifies DefaultPassword is not stored in cleartext in the registry.", group: "Platform & Defender", hive: "HKLM", subkey: WINLOGON_KEY, value_name: "DefaultPassword", expect: SecExpect::Absent, absent: SecAbsent::Compliant, fix: SecFix::InfoOnly, risk: "info", needs_admin: true },
    SecCheckDef { id: "secureBoot", title: "UEFI Secure Boot", detail: "Protects the boot chain from rootkits (configured in BIOS/UEFI).", group: "Platform & Defender", hive: "HKLM", subkey: r"SYSTEM\CurrentControlSet\Control\SecureBoot\State", value_name: "UEFISecureBootEnabled", expect: SecExpect::DwordEq(1), absent: SecAbsent::Unknown, fix: SecFix::InfoOnly, risk: "info", needs_admin: false },
    SecCheckDef { id: "defenderPua", title: "Defender Potentially Unwanted App (PUA) Protection", detail: "PUAProtection=1 blocks bundled adware and unwanted installers.", group: "Platform & Defender", hive: "HKLM", subkey: DEFENDER_KEY, value_name: "PUAProtection", expect: SecExpect::DwordEq(1), absent: SecAbsent::Dword(0), fix: SecFix::InfoOnly, risk: "info", needs_admin: true },
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityCheckStatus {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub group: String,
    pub location: String,
    /// "compliant" | "non_compliant" | "unknown"
    pub status: String,
    pub risk: String,
    pub fixable: bool,
    pub needs_admin: bool,
}

#[cfg(target_os = "windows")]
fn read_reg_dword_or_str(
    hive: &str,
    subkey: &str,
    name: &str,
) -> Result<(Option<u32>, Option<String>), ()> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;
    let predef = if hive == "HKCU" {
        HKEY_CURRENT_USER
    } else {
        HKEY_LOCAL_MACHINE
    };
    let Ok(key) = RegKey::predef(predef).open_subkey_with_flags(subkey, KEY_READ) else {
        return Ok((None, None));
    };
    if let Ok(d) = key.get_value::<u32, _>(name) {
        return Ok((Some(d), None));
    }
    if let Ok(s) = key.get_value::<String, _>(name) {
        return Ok((None, Some(s)));
    }
    Ok((None, None))
}

fn eval_sec_value(
    expect: SecExpect,
    absent: SecAbsent,
    dw: Option<u32>,
    st: Option<&str>,
) -> &'static str {
    let check_dw = |v: u32| match expect {
        SecExpect::DwordEq(x) => v == x,
        SecExpect::DwordNe(x) => v != x,
        SecExpect::DwordAtLeast(x) => v >= x,
        SecExpect::DwordAllBits(m) => (v & m) == m,
        _ => false,
    };
    if let Some(v) = dw {
        return match expect {
            SecExpect::Absent => "non_compliant",
            SecExpect::StrNe(_) => "unknown",
            _ => {
                if check_dw(v) {
                    "compliant"
                } else {
                    "non_compliant"
                }
            }
        };
    }
    if let Some(s) = st {
        return match expect {
            SecExpect::Absent => "non_compliant",
            SecExpect::StrNe(bad) => {
                if !s.trim().eq_ignore_ascii_case(bad) {
                    "compliant"
                } else {
                    "non_compliant"
                }
            }
            _ => "unknown",
        };
    }
    match expect {
        SecExpect::Absent => "compliant",
        _ => match absent {
            SecAbsent::Dword(v) => {
                if check_dw(v) {
                    "compliant"
                } else {
                    "non_compliant"
                }
            }
            SecAbsent::Compliant => "compliant",
            SecAbsent::NonCompliant => "non_compliant",
            SecAbsent::Unknown => "unknown",
        },
    }
}

pub fn scan_security_checks() -> Vec<SecurityCheckStatus> {
    SECURITY_DEFS
        .iter()
        .map(|d| {
            #[cfg(target_os = "windows")]
            let status = match read_reg_dword_or_str(d.hive, d.subkey, d.value_name) {
                Ok((dw, st)) => eval_sec_value(d.expect, d.absent, dw, st.as_deref()),
                Err(()) => "unknown",
            };
            #[cfg(not(target_os = "windows"))]
            let status = "unknown";

            SecurityCheckStatus {
                id: d.id.into(),
                title: d.title.into(),
                detail: d.detail.into(),
                group: d.group.into(),
                location: format!("{}\\{}\\{}", d.hive, d.subkey, d.value_name),
                status: status.into(),
                risk: d.risk.into(),
                fixable: !matches!(d.fix, SecFix::InfoOnly),
                needs_admin: d.needs_admin,
            }
        })
        .collect()
}

#[cfg(target_os = "windows")]
pub fn fix_security_check(check_id: &str) -> Result<String, String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let def = SECURITY_DEFS
        .iter()
        .find(|d| d.id == check_id)
        .ok_or_else(|| "Unknown security check.".to_string())?;
    if matches!(def.fix, SecFix::InfoOnly) {
        return Err("This check is informational only and cannot be auto-applied.".into());
    }
    if def.needs_admin && !freemydisk_platform::windows::is_elevated_windows() {
        return Err(
            "Run FreeMyDisk as administrator to apply this security hardening setting.".into(),
        );
    }

    let (prev_dw, prev_str) =
        read_reg_dword_or_str(def.hive, def.subkey, def.value_name).unwrap_or((None, None));
    let predef = if def.hive == "HKCU" {
        HKEY_CURRENT_USER
    } else {
        HKEY_LOCAL_MACHINE
    };
    let root = RegKey::predef(predef);

    let (applied_dw, applied_str, deleted) = match def.fix {
        SecFix::WriteDword(v) => {
            let (k, _) = root
                .create_subkey(def.subkey)
                .map_err(|e| format!("Failed to open registry key: {e}"))?;
            k.set_value(def.value_name, &v)
                .map_err(|e| format!("Failed to write DWORD value: {e}"))?;
            (Some(v), None, false)
        }
        SecFix::WriteStr(s) => {
            let (k, _) = root
                .create_subkey(def.subkey)
                .map_err(|e| format!("Failed to open registry key: {e}"))?;
            k.set_value(def.value_name, &s)
                .map_err(|e| format!("Failed to write string value: {e}"))?;
            (None, Some(s.to_string()), false)
        }
        SecFix::Delete => {
            if let Ok((k, _)) = root.create_subkey(def.subkey) {
                let _ = k.delete_value(def.value_name);
            }
            (None, None, true)
        }
        SecFix::InfoOnly => {
            return Err("This check is informational only and cannot be auto-applied.".into());
        }
    };

    append_care_undo(CareUndoEntry {
        id: format!("{}-sec-{}", now_secs(), def.id),
        category: "security".into(),
        label: def.title.into(),
        applied_at: now_secs(),
        undone_at: None,
        payload: CareUndoPayload::RegistryValueChanged {
            hive: def.hive.into(),
            subkey: def.subkey.into(),
            value_name: def.value_name.into(),
            previous_dword: prev_dw,
            previous_str: prev_str,
            applied_dword: applied_dw,
            applied_str,
            deleted_value: deleted,
        },
    })?;

    Ok(format!(
        "Applied '{}' and recorded an entry in the Undo journal.",
        def.title
    ))
}

#[cfg(not(target_os = "windows"))]
pub fn fix_security_check(_check_id: &str) -> Result<String, String> {
    Err("Windows-only feature".into())
}

#[cfg(target_os = "windows")]
pub fn undo_care_entry(entry_id: &str) -> Result<String, String> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let path = care_undo_path();
    let mut entries: Vec<CareUndoEntry> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let entry = entries
        .iter_mut()
        .find(|e| e.id == entry_id)
        .ok_or_else(|| "Undo journal entry not found.".to_string())?;
    if entry.undone_at.is_some() {
        return Err("This entry has already been undone.".into());
    }

    let msg = match &entry.payload {
        CareUndoPayload::RegistryKeyDeleted { backup_file, .. } => {
            if !Path::new(backup_file).exists() {
                return Err(format!("Backup file not found: {backup_file}"));
            }
            let ok = hidden_cmd("reg")
                .args(["import", backup_file])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                return Err(
                    "Failed to import .reg backup (check administrator privileges).".into(),
                );
            }
            format!("Restored registry key '{}' from .reg backup.", entry.label)
        }
        CareUndoPayload::RegistryValueChanged {
            hive,
            subkey,
            value_name,
            previous_dword,
            previous_str,
            applied_dword,
            applied_str,
            deleted_value,
        } => {
            let (cur_dw, cur_str) =
                read_reg_dword_or_str(hive, subkey, value_name).unwrap_or((None, None));
            let matches_applied = if *deleted_value {
                cur_dw.is_none() && cur_str.is_none()
            } else {
                cur_dw == *applied_dword && cur_str == *applied_str
            };
            if !matches_applied {
                return Err("Registry value was modified externally after FreeMyDisk changed it — undo aborted to prevent conflicts.".into());
            }

            let predef = if hive == "HKCU" {
                HKEY_CURRENT_USER
            } else {
                HKEY_LOCAL_MACHINE
            };
            let (k, _) = RegKey::predef(predef)
                .create_subkey(subkey)
                .map_err(|e| format!("Failed to open registry key: {e}"))?;
            if let Some(d) = previous_dword {
                k.set_value(value_name, d).map_err(|e| e.to_string())?;
            } else if let Some(s) = previous_str {
                k.set_value(value_name, s).map_err(|e| e.to_string())?;
            } else {
                let _ = k.delete_value(value_name);
            }
            format!("Restored previous value for '{}'.", entry.label)
        }
    };

    entry.undone_at = Some(now_secs());
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(&entries).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(msg)
}

#[cfg(not(target_os = "windows"))]
pub fn undo_care_entry(_entry_id: &str) -> Result<String, String> {
    Err("Windows-only feature".into())
}

// ---------------------------------------------------------------------------
// 3. Physical Drive Health (SMART / NVMe Wear / Temp / Dirty Volume Flag)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalDriveHealth {
    pub device_id: String,
    pub model: String,
    pub media_type: String,
    pub bus_type: String,
    pub health_status: String,
    pub size_bytes: u64,
    pub temperature_c: Option<u32>,
    pub wear_pct: Option<u32>,
    pub power_on_hours: Option<u64>,
    pub read_errors: Option<u64>,
    pub write_errors: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeDirtyStatus {
    pub drive: String,
    pub dirty: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveHealthReport {
    pub disks: Vec<PhysicalDriveHealth>,
    pub volumes: Vec<VolumeDirtyStatus>,
    pub note: String,
}

#[cfg(target_os = "windows")]
fn check_volume_dirty(drive_letter: char) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::FSCTL_IS_VOLUME_DIRTY;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let path: Vec<u16> = format!(r"\\.\{drive_letter}:")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: `path` is NUL-terminated UTF-16; handle is validated and closed; `flags` is a valid u32 out-pointer.
    unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return None;
        }
        let mut flags: u32 = 0;
        let mut returned: u32 = 0;
        let ok = DeviceIoControl(
            h,
            FSCTL_IS_VOLUME_DIRTY,
            std::ptr::null(),
            0,
            (&mut flags as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        ) != 0;
        CloseHandle(h);
        ok.then_some((flags & 1) != 0)
    }
}

#[cfg(target_os = "windows")]
pub fn scan_drive_health() -> DriveHealthReport {
    const SCRIPT: &str = "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $ErrorActionPreference='SilentlyContinue'; ConvertTo-Json -Compress -InputObject @(Get-PhysicalDisk | ForEach-Object { $r = $_ | Get-StorageReliabilityCounter; [PSCustomObject]@{ DeviceId=$_.DeviceId; Model=$_.FriendlyName; MediaType=\"$($_.MediaType)\"; BusType=\"$($_.BusType)\"; HealthStatus=\"$($_.HealthStatus)\"; Size=[UInt64]$_.Size; Temp=$r.Temperature; Wear=$r.Wear; Hours=$r.PowerOnHours; ReadErr=$r.ReadErrorsTotal; WriteErr=$r.WriteErrorsTotal } })";

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct RawDisk {
        device_id: Option<String>,
        model: Option<String>,
        media_type: Option<String>,
        bus_type: Option<String>,
        health_status: Option<String>,
        size: Option<u64>,
        temp: Option<u32>,
        wear: Option<u32>,
        hours: Option<u64>,
        read_err: Option<u64>,
        write_err: Option<u64>,
    }

    let mut disks = Vec::new();
    if let Ok(out) = hidden_cmd("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .output()
    {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            if let Ok(rows) = serde_json::from_str::<Vec<RawDisk>>(txt.trim()) {
                for r in rows {
                    disks.push(PhysicalDriveHealth {
                        device_id: r.device_id.unwrap_or_default(),
                        model: r.model.unwrap_or_else(|| "Drive".into()),
                        media_type: r.media_type.unwrap_or_else(|| "Unknown".into()),
                        bus_type: r.bus_type.unwrap_or_else(|| "Unknown".into()),
                        health_status: r.health_status.unwrap_or_else(|| "Unknown".into()),
                        size_bytes: r.size.unwrap_or(0),
                        temperature_c: r.temp.filter(|&t| t > 0 && t < 130),
                        wear_pct: r.wear.filter(|&w| w <= 100),
                        power_on_hours: r.hours.filter(|&h| h > 0),
                        read_errors: r.read_err,
                        write_errors: r.write_err,
                    });
                }
            }
        }
    }

    let mut volumes = Vec::new();
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\\0", letter as char);
        let w: Vec<u16> = root.encode_utf16().collect();
        // SAFETY: `w` is a NUL-terminated UTF-16 drive root string.
        if unsafe { GetDriveTypeW(w.as_ptr()) } == 3 {
            volumes.push(VolumeDirtyStatus {
                drive: format!("{}:", letter as char),
                dirty: check_volume_dirty(letter as char),
            });
        }
    }

    let is_admin = freemydisk_platform::windows::is_elevated_windows();
    let note = if is_admin {
        "Showing Windows Storage API (SMART/NVMe) reliability counters and FSCTL_IS_VOLUME_DIRTY volume status.".into()
    } else {
        "Run FreeMyDisk as administrator to read SSD wear %, temperature, and SMART error counters."
            .into()
    };

    DriveHealthReport {
        disks,
        volumes,
        note,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn scan_drive_health() -> DriveHealthReport {
    DriveHealthReport {
        disks: Vec::new(),
        volumes: Vec::new(),
        note: "Windows-only feature".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeOracle {
        existing: Vec<&'static str>,
    }

    impl PathOracle for FakeOracle {
        fn is_fixed_drive(&self, letter: char) -> bool {
            letter == 'C'
        }
        fn exists(&self, path: &str) -> bool {
            self.existing.iter().any(|e| e.eq_ignore_ascii_case(path))
        }
        fn windows_dir_lower(&self) -> String {
            r"c:\windows".into()
        }
        fn env_var(&self, name: &str) -> Option<String> {
            match name {
                "ProgramFiles" => Some(r"C:\Program Files".into()),
                "ProgramFiles(x86)" => Some(r"C:\Program Files (x86)".into()),
                _ => None,
            }
        }
    }

    #[test]
    fn conservative_registry_path_rules_never_flag_windows_or_removable_or_msi() {
        let o = FakeOracle {
            existing: vec![r"C:\Program Files\Kept\app.exe"],
        };
        assert_eq!(
            judge_registry_path(r"C:\Program Files\Kept\app.exe", false, &o),
            PathVerdict::Present
        );
        assert_eq!(
            judge_registry_path(r"C:\Program Files\Gone\unins.exe", false, &o),
            PathVerdict::Missing
        );
        assert_eq!(
            judge_registry_path(r"D:\Gone\unins.exe", false, &o),
            PathVerdict::Unknown
        );
        assert_eq!(
            judge_registry_path(r"C:\Windows\System32\msiexec.exe", false, &o),
            PathVerdict::Unknown
        );
        let mut msi = UninstallProbe {
            display_name: "Test".into(),
            uninstall_string: r"C:\Gone\unins.exe".into(),
            windows_installer: true,
            ..Default::default()
        };
        assert!(!is_orphan_uninstall_entry(&msi, false, &o));
        msi.windows_installer = false;
        assert!(is_orphan_uninstall_entry(&msi, false, &o));
    }

    #[test]
    fn security_checklist_has_all_31_checks_and_evaluates_correctly() {
        assert_eq!(SECURITY_DEFS.len(), 31);
        assert_eq!(
            eval_sec_value(SecExpect::DwordEq(1), SecAbsent::Dword(1), None, None),
            "compliant"
        );
        assert_eq!(
            eval_sec_value(SecExpect::DwordEq(1), SecAbsent::Dword(0), None, None),
            "non_compliant"
        );
        assert_eq!(
            eval_sec_value(
                SecExpect::DwordAllBits(0xFF),
                SecAbsent::Dword(0x91),
                Some(0xFF),
                None
            ),
            "compliant"
        );
        assert_eq!(
            eval_sec_value(
                SecExpect::StrNe("Off"),
                SecAbsent::Compliant,
                None,
                Some("Off")
            ),
            "non_compliant"
        );
    }
}
