use crate::traits::{PlatformError, PlatformStartup, RawStartupEntry};
use std::path::{Path, PathBuf};
use winreg::enums::{RegType, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE};
use winreg::{RegKey, RegValue};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_RUN_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APPROVED_FOLDER_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
/// Where FreeMyDisk 1.0 kept the entries it disabled. Only read now, so items
/// disabled with that version can still be restored or removed.
const LEGACY_DISABLED_KEY: &str = r"Software\FreeMyDisk\DisabledStartup";
/// Prefix of the ids given to entries found in [`LEGACY_DISABLED_KEY`].
const LEGACY_PREFIX: &str = "legacy:";

/// Resolves a startup-folder entry name to its shortcut path.
/// Only plain `.lnk` / `.lnk.disabled` file names that exist directly in `dir` are accepted,
/// so an entry id cannot point outside the Startup folder.
fn resolve_startup_shortcut(dir: &Path, fname: &str) -> Result<PathBuf, PlatformError> {
    let is_plain_name = Path::new(fname).file_name().and_then(|n| n.to_str()) == Some(fname);
    let is_shortcut = fname.ends_with(".lnk") || fname.ends_with(".lnk.disabled");
    if !is_plain_name || !is_shortcut || fname.contains(['/', '\\', ':']) {
        return Err(PlatformError::OperationFailed(
            "Invalid startup folder entry".to_string(),
        ));
    }
    let path = dir.join(fname);
    if !path.is_file() {
        return Err(PlatformError::OperationFailed(
            "Startup folder entry no longer exists".to_string(),
        ));
    }
    Ok(path)
}

pub struct WindowsStartupHandler;

impl WindowsStartupHandler {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WindowsStartupHandler {
    fn default() -> Self {
        Self::new()
    }
}

fn extract_target_path(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return Some(rest[..end].to_string());
        }
    }

    if let Some(space_idx) = trimmed.find(' ') {
        Some(trimmed[..space_idx].to_string())
    } else {
        Some(trimmed.to_string())
    }
}

fn get_user_startup_dir() -> Option<PathBuf> {
    std::env::var("APPDATA").ok().map(|appdata| {
        PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup")
    })
}

/// True when a `StartupApproved` value lets the item run. Windows (Task Manager,
/// Settings) marks a disabled item with an odd first byte (0x03, 0x07); a missing
/// or empty value means enabled.
pub fn approved_value_enabled(bytes: &[u8]) -> bool {
    bytes.first().is_none_or(|b| b & 1 == 0)
}

/// The 12-byte `StartupApproved` value Windows writes: a state byte, three zero
/// bytes and, for a disabled item, the time it was disabled as a FILETIME.
pub fn approved_value(enabled: bool, filetime: u64) -> Vec<u8> {
    let mut bytes = vec![0u8; 12];
    if enabled {
        bytes[0] = 0x02;
    } else {
        bytes[0] = 0x03;
        bytes[4..].copy_from_slice(&filetime.to_le_bytes());
    }
    bytes
}

fn now_filetime() -> u64 {
    const UNIX_TO_FILETIME_SECS: u64 = 11_644_473_600;
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| {
            (d.as_secs() + UNIX_TO_FILETIME_SECS) * 10_000_000 + u64::from(d.subsec_nanos() / 100)
        })
        .unwrap_or(0)
}

fn op_failed(what: &str, e: impl std::fmt::Display) -> PlatformError {
    PlatformError::OperationFailed(format!("{}: {}", what, e))
}

/// Maps "access denied" on an HKLM write to `ElevationRequired`, so the caller
/// can retry through the elevated helper.
fn hklm_write_error(what: &str, e: std::io::Error) -> PlatformError {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        PlatformError::ElevationRequired(
            "Administrator privileges are required to change system-wide (HKLM) startup entries."
                .to_string(),
        )
    } else {
        op_failed(what, e)
    }
}

/// Reads the enabled state of `name` under the `StartupApproved` key `approved_path`.
fn approved_enabled(root: &RegKey, approved_path: &str, name: &str) -> bool {
    root.open_subkey_with_flags(approved_path, KEY_READ)
        .ok()
        .and_then(|k| k.get_raw_value(name).ok())
        .is_none_or(|v| approved_value_enabled(&v.bytes))
}

/// Writes the enabled state of `name` under `approved_path`. Only this flag is
/// changed: the startup command itself is never moved or rewritten.
fn set_approved(
    root: &RegKey,
    approved_path: &str,
    name: &str,
    enable: bool,
) -> std::io::Result<()> {
    let (key, _) = root.create_subkey(approved_path)?;
    key.set_raw_value(
        name,
        &RegValue {
            bytes: approved_value(enable, now_filetime()),
            vtype: RegType::REG_BINARY,
        },
    )
}

fn remove_approved(root: &RegKey, approved_path: &str, name: &str) {
    if let Ok(key) = root.open_subkey_with_flags(approved_path, KEY_SET_VALUE) {
        let _ = key.delete_value(name);
    }
}

/// True when the Run key under `root` holds a value called `name`.
fn run_value_exists(root: &RegKey, name: &str) -> bool {
    root.open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|k| k.get_raw_value(name))
        .is_ok()
}

fn missing_entry() -> PlatformError {
    PlatformError::OperationFailed("Startup entry no longer exists".to_string())
}

fn list_run_key(root: &RegKey, prefix: &str, location: &str, out: &mut Vec<RawStartupEntry>) {
    let Ok(run_key) = root.open_subkey_with_flags(RUN_KEY, KEY_READ) else {
        return;
    };
    for (name, val_data) in run_key.enum_values().flatten() {
        let command = val_data.to_string();
        let enabled = approved_enabled(root, APPROVED_RUN_KEY, &name);
        out.push(RawStartupEntry {
            id: format!("{}{}", prefix, name),
            target_path: extract_target_path(&command),
            name,
            command,
            location: if enabled {
                location.to_string()
            } else {
                format!("{} (Disabled)", location)
            },
            enabled,
        });
    }
}

impl PlatformStartup for WindowsStartupHandler {
    fn list_startup_entries(&self) -> Result<Vec<RawStartupEntry>, PlatformError> {
        let mut entries = Vec::new();
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

        // 1-2. Run keys, with the enabled state Windows keeps in StartupApproved.
        list_run_key(&hkcu, "hkcu:run:", r"HKCU\Run", &mut entries);
        list_run_key(&hklm, "hklm:run:", r"HKLM\Run", &mut entries);

        // 3. Entries disabled by FreeMyDisk 1.0, which moved them out of the Run keys.
        if let Ok(legacy) = hkcu.open_subkey_with_flags(LEGACY_DISABLED_KEY, KEY_READ) {
            for (old_id, val_data) in legacy.enum_values().flatten() {
                let raw = val_data.to_string();
                let command = raw.split_once("||").map(|x| x.1).unwrap_or(&raw);
                let name = old_id.split(':').next_back().unwrap_or(&old_id).to_string();
                entries.push(RawStartupEntry {
                    id: format!("{}{}", LEGACY_PREFIX, old_id),
                    name,
                    command: command.to_string(),
                    target_path: extract_target_path(command),
                    location: r"HKCU\Run (Disabled)".to_string(),
                    enabled: false,
                });
            }
        }

        // 4. User Startup folder. `.lnk.disabled` files were renamed by FreeMyDisk 1.0.
        if let Some(user_startup) = get_user_startup_dir() {
            if let Ok(dir) = std::fs::read_dir(&user_startup) {
                for entry in dir.flatten() {
                    let path = entry.path();
                    let fname = entry.file_name().to_string_lossy().to_string();
                    let (name, enabled) = if let Some(n) = fname.strip_suffix(".lnk.disabled") {
                        (n.to_string(), false)
                    } else if let Some(n) = fname.strip_suffix(".lnk") {
                        (
                            n.to_string(),
                            approved_enabled(&hkcu, APPROVED_FOLDER_KEY, &fname),
                        )
                    } else {
                        continue;
                    };
                    entries.push(RawStartupEntry {
                        id: format!("folder:user:{}", fname),
                        name,
                        command: path.to_string_lossy().to_string(),
                        location: if enabled {
                            "User Startup Folder".to_string()
                        } else {
                            "User Startup Folder (Disabled)".to_string()
                        },
                        enabled,
                        target_path: Some(path.to_string_lossy().to_string()),
                    });
                }
            }
        }

        Ok(entries)
    }

    fn set_startup_entry_state(&self, entry_id: &str, enable: bool) -> Result<(), PlatformError> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);

        if let Some(name) = entry_id.strip_prefix("hkcu:run:") {
            if !run_value_exists(&hkcu, name) {
                return Err(missing_entry());
            }
            set_approved(&hkcu, APPROVED_RUN_KEY, name, enable)
                .map_err(|e| op_failed("Failed to update startup state", e))
        } else if let Some(name) = entry_id.strip_prefix("hklm:run:") {
            // Only the approval flag of a value already in HKLM\Run is written.
            // No command text is read from a user-writable location.
            let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
            if !run_value_exists(&hklm, name) {
                return Err(missing_entry());
            }
            set_approved(&hklm, APPROVED_RUN_KEY, name, enable)
                .map_err(|e| hklm_write_error("Failed to update startup state", e))
        } else if let Some(old_id) = entry_id.strip_prefix(LEGACY_PREFIX) {
            if !enable {
                return Ok(()); // already disabled
            }
            restore_legacy_entry(&hkcu, old_id)
        } else if let Some(fname) = entry_id.strip_prefix("folder:user:") {
            let user_startup = get_user_startup_dir().ok_or_else(|| {
                PlatformError::OperationFailed("Startup folder not found".to_string())
            })?;
            let old_path = resolve_startup_shortcut(&user_startup, fname)?;
            if let Some(active) = fname.strip_suffix(".disabled") {
                // Renamed by FreeMyDisk 1.0: rename it back and rely on the approval flag.
                if enable {
                    std::fs::rename(&old_path, user_startup.join(active))
                        .map_err(PlatformError::Io)?;
                    remove_approved(&hkcu, APPROVED_FOLDER_KEY, active);
                }
                Ok(())
            } else {
                set_approved(&hkcu, APPROVED_FOLDER_KEY, fname, enable)
                    .map_err(|e| op_failed("Failed to update startup state", e))
            }
        } else {
            Err(PlatformError::OperationFailed(
                "Unknown startup entry".to_string(),
            ))
        }
    }

    fn delete_startup_entry(&self, entry_id: &str) -> Result<(), PlatformError> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);

        if let Some(name) = entry_id.strip_prefix("hkcu:run:") {
            let run_key = hkcu
                .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
                .map_err(|e| op_failed("Failed to open HKCU Run key", e))?;
            run_key
                .delete_value(name)
                .map_err(|e| op_failed("Failed to remove startup entry", e))?;
            remove_approved(&hkcu, APPROVED_RUN_KEY, name);
            Ok(())
        } else if let Some(name) = entry_id.strip_prefix("hklm:run:") {
            let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
            let run_key = hklm
                .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
                .map_err(|e| hklm_write_error("Failed to open HKLM Run key", e))?;
            run_key
                .delete_value(name)
                .map_err(|e| hklm_write_error("Failed to remove startup entry", e))?;
            remove_approved(&hklm, APPROVED_RUN_KEY, name);
            Ok(())
        } else if let Some(old_id) = entry_id.strip_prefix(LEGACY_PREFIX) {
            let legacy = hkcu
                .open_subkey_with_flags(LEGACY_DISABLED_KEY, KEY_SET_VALUE)
                .map_err(|e| op_failed("Failed to open disabled startup list", e))?;
            legacy
                .delete_value(old_id)
                .map_err(|e| op_failed("Failed to remove startup entry", e))
        } else if let Some(fname) = entry_id.strip_prefix("folder:user:") {
            let user_startup = get_user_startup_dir().ok_or_else(|| {
                PlatformError::OperationFailed("Startup folder not found".to_string())
            })?;
            let path = resolve_startup_shortcut(&user_startup, fname)?;
            trash::delete(&path).map_err(|e| {
                PlatformError::OperationFailed(format!(
                    "Could not move the startup shortcut to the Recycle Bin: {}",
                    e
                ))
            })?;
            remove_approved(&hkcu, APPROVED_FOLDER_KEY, fname);
            Ok(())
        } else {
            Err(PlatformError::OperationFailed(
                "Unknown startup entry".to_string(),
            ))
        }
    }
}

/// Puts an entry disabled by FreeMyDisk 1.0 back into the current user's Run key.
/// The stored command came from a user-writable key, so it is never written to
/// HKLM, even for an entry that was originally system-wide: there it would run
/// for every account.
fn restore_legacy_entry(hkcu: &RegKey, old_id: &str) -> Result<(), PlatformError> {
    let legacy = hkcu
        .open_subkey_with_flags(LEGACY_DISABLED_KEY, KEY_READ | KEY_SET_VALUE)
        .map_err(|e| op_failed("Failed to open disabled startup list", e))?;
    let raw: String = legacy
        .get_value(old_id)
        .map_err(|e| op_failed("Failed to read disabled startup entry", e))?;
    let command = raw.split_once("||").map(|x| x.1).unwrap_or(&raw);
    let name = old_id.split(':').next_back().unwrap_or(old_id);
    if name.is_empty() || command.trim().is_empty() {
        return Err(PlatformError::OperationFailed(
            "Invalid disabled startup entry".to_string(),
        ));
    }
    let (run_key, _) = hkcu
        .create_subkey(RUN_KEY)
        .map_err(|e| op_failed("Failed to open HKCU Run key", e))?;
    // Commands with %VARIABLES% need REG_EXPAND_SZ to be expanded at logon.
    let vtype = if command.contains('%') {
        RegType::REG_EXPAND_SZ
    } else {
        RegType::REG_SZ
    };
    let bytes: Vec<u8> = command
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    run_key
        .set_raw_value(name, &RegValue { bytes, vtype })
        .map_err(|e| op_failed("Failed to restore startup entry", e))?;
    remove_approved(hkcu, APPROVED_RUN_KEY, name);
    legacy
        .delete_value(old_id)
        .map_err(|e| op_failed("Failed to clear disabled startup entry", e))
}

#[cfg(test)]
mod tests {
    use super::{approved_value, approved_value_enabled};

    #[test]
    fn approval_values_round_trip() {
        assert!(approved_value_enabled(&approved_value(true, 0)));
        assert!(!approved_value_enabled(&approved_value(false, 123)));
        assert_eq!(approved_value(false, 1)[4], 1);
        assert_eq!(approved_value(true, 99).len(), 12);
    }

    #[test]
    fn windows_written_states_are_read() {
        assert!(approved_value_enabled(&[]));
        assert!(approved_value_enabled(&[0x02, 0, 0, 0]));
        assert!(approved_value_enabled(&[0x06, 0, 0, 0]));
        assert!(!approved_value_enabled(&[0x03, 0, 0, 0]));
        assert!(!approved_value_enabled(&[0x07, 0, 0, 0]));
    }
}
