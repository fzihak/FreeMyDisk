use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;

/// Runs a hidden command and reports whether it exited with success.
fn cmd_ok(prog: &str, args: &[&str]) -> bool {
    hidden_cmd(prog)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn ok_word(ok: bool) -> &'static str {
    if ok {
        "ok"
    } else {
        "failed"
    }
}

/// Deletes the entries of `dir` (only files when `files_only`). Returns
/// (deleted, failed), or an error when the folder cannot be read.
fn clear_dir_entries(dir: &std::path::Path, files_only: bool) -> Result<(usize, usize), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    let (mut deleted, mut failed) = (0, 0);
    for entry in entries.flatten() {
        let path = entry.path();
        let removed = if path.is_file() {
            std::fs::remove_file(&path).is_ok()
        } else if path.is_dir() && !files_only {
            std::fs::remove_dir_all(&path).is_ok()
        } else {
            continue;
        };
        if removed {
            deleted += 1;
        } else {
            failed += 1;
        }
    }
    Ok((deleted, failed))
}

/// Success when the folder was readable and either nothing failed or something
/// was removed (files in use are skipped). Fails when nothing could be removed.
fn cleanup_response(outcome: Result<(usize, usize), String>, what: &str) -> ElevatedResponse {
    match outcome {
        Ok((deleted, failed)) => ElevatedResponse {
            success: failed == 0 || deleted > 0,
            message: if failed == 0 {
                format!("Cleaned {} items from {}.", deleted, what)
            } else {
                format!(
                    "Cleaned {} items from {}; {} in use were skipped.",
                    deleted, what, failed
                )
            },
        },
        Err(e) => ElevatedResponse {
            success: false,
            message: format!("Could not clean {}: {}", what, e),
        },
    }
}

/// Runs `cmd` with `input` written to its stdin and returns its output.
fn run_with_stdin(mut cmd: std::process::Command, input: &str) -> io::Result<std::process::Output> {
    use std::process::Stdio;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    child.wait_with_output()
}

fn hidden_cmd(prog: &str) -> std::process::Command {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new(prog);
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::process::Command::new(prog)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ElevatedRequest {
    pub operation: String,
    pub payload: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ElevatedResponse {
    pub success: bool,
    pub message: String,
}

const ALLOWED_SERVICES: &[&str] = &["wsearch", "wuauserv", "bits"];

fn handle_request(req: ElevatedRequest) -> ElevatedResponse {
    // Only allowlisted operations with validated payloads run. There is no
    // session token: whoever starts this helper already passed the UAC prompt,
    // and a token sent on the same command line proves nothing more.
    match req.operation.as_str() {
        "service_stop" => {
            let svc = req.payload.trim().to_lowercase();
            if !ALLOWED_SERVICES.contains(&svc.as_str()) {
                return ElevatedResponse {
                    success: false,
                    message: format!("Service '{}' is not in the elevation allowlist", svc),
                };
            }
            let output = hidden_cmd("net").args(["stop", &svc]).output();
            match output {
                Ok(out) if out.status.success() => ElevatedResponse {
                    success: true,
                    message: format!("Service '{}' stopped successfully", svc),
                },
                Ok(out) => ElevatedResponse {
                    success: false,
                    message: String::from_utf8_lossy(&out.stderr).to_string(),
                },
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Failed to invoke net stop: {}", e),
                },
            }
        }

        "service_start" => {
            let svc = req.payload.trim().to_lowercase();
            if !ALLOWED_SERVICES.contains(&svc.as_str()) {
                return ElevatedResponse {
                    success: false,
                    message: format!("Service '{}' is not in the elevation allowlist", svc),
                };
            }
            let output = hidden_cmd("net").args(["start", &svc]).output();
            match output {
                Ok(out) if out.status.success() => ElevatedResponse {
                    success: true,
                    message: format!("Service '{}' started successfully", svc),
                },
                Ok(out) => ElevatedResponse {
                    success: false,
                    message: String::from_utf8_lossy(&out.stderr).to_string(),
                },
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Failed to invoke net start: {}", e),
                },
            }
        }

        "network_reset" => {
            let winsock = cmd_ok("netsh", &["winsock", "reset"]);
            let ip = cmd_ok("netsh", &["int", "ip", "reset"]);
            ElevatedResponse {
                success: winsock && ip,
                message: if winsock && ip {
                    "Winsock catalog and TCP/IP stack reset successfully.".to_string()
                } else {
                    format!(
                        "Network reset incomplete (winsock: {}, TCP/IP: {}).",
                        ok_word(winsock),
                        ok_word(ip)
                    )
                },
            }
        }

        "clean_software_distribution" => {
            let _ = hidden_cmd("net").args(["stop", "wuauserv"]).output();
            let outcome = std::env::var("WINDIR")
                .map_err(|e| e.to_string())
                .and_then(|windir| {
                    clear_dir_entries(
                        &PathBuf::from(windir).join(r"SoftwareDistribution\Download"),
                        false,
                    )
                });
            let _ = hidden_cmd("net").args(["start", "wuauserv"]).output();
            cleanup_response(outcome, "SoftwareDistribution cache")
        }

        "rebuild_search_index" => {
            let stopped = cmd_ok("net", &["stop", "wsearch"]);
            // Windows 10 keeps the index in Windows.edb, Windows 11 in Windows.db.
            let mut removed = 0;
            let mut failed = Vec::new();
            if let Ok(prog_data) = std::env::var("PROGRAMDATA") {
                let dir =
                    PathBuf::from(prog_data).join(r"Microsoft\Search\Data\Applications\Windows");
                for name in ["Windows.edb", "Windows.db"] {
                    match std::fs::remove_file(dir.join(name)) {
                        Ok(()) => removed += 1,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => failed.push(format!("{}: {}", name, e)),
                    }
                }
            }
            let started = cmd_ok("net", &["start", "wsearch"]);
            let success = stopped && started && removed > 0 && failed.is_empty();
            ElevatedResponse {
                success,
                message: if success {
                    "Windows Search Index database reset and indexing restarted.".to_string()
                } else if removed == 0 && failed.is_empty() {
                    "No Windows Search index database was found.".to_string()
                } else {
                    format!(
                        "Search index reset incomplete (service stop: {}, restart: {}). {}",
                        ok_word(stopped),
                        ok_word(started),
                        failed.join("; ")
                    )
                },
            }
        }

        "empty_user_recycle_bin" => {
            // Payload: the SID of the user whose Recycle Bin is emptied. Only
            // <drive>:\$Recycle.Bin\<SID>\ is touched; desktop.ini is kept.
            let sid = req.payload.trim();
            if !is_valid_user_sid(sid) {
                return ElevatedResponse {
                    success: false,
                    message: "Invalid user SID".to_string(),
                };
            }
            let (deleted, failed) = empty_user_bins(sid);
            ElevatedResponse {
                success: failed == 0,
                message: format!(
                    "Removed {} Recycle Bin entries; {} could not be removed.",
                    deleted, failed
                ),
            }
        }

        "clean_windows_temp" => {
            let outcome = std::env::var("WINDIR")
                .map_err(|e| e.to_string())
                .and_then(|windir| clear_dir_entries(&PathBuf::from(windir).join("Temp"), false));
            cleanup_response(outcome, "Windows Temp")
        }

        "clean_installer_patch_cache" => {
            let outcome = std::env::var("WINDIR")
                .map_err(|e| e.to_string())
                .and_then(|windir| {
                    let dir = PathBuf::from(windir).join(r"Installer\$PatchCache$");
                    if dir.exists() {
                        clear_dir_entries(&dir, false)
                    } else {
                        Ok((0, 0))
                    }
                });
            cleanup_response(outcome, "orphaned patch cache")
        }

        "dism_component_cleanup" => {
            let output = hidden_cmd("dism")
                .args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"])
                .output();
            match output {
                Ok(out) if out.status.success() => ElevatedResponse {
                    success: true,
                    message: "DISM Component Store cleanup completed successfully.".to_string(),
                },
                Ok(out) => ElevatedResponse {
                    success: false,
                    message: String::from_utf8_lossy(&out.stderr).to_string(),
                },
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Failed to run DISM: {}", e),
                },
            }
        }

        "windows_old_cleanup" => {
            #[cfg(target_os = "windows")]
            {
                use freemydisk_platform::windows::disk_cleanup::{
                    volume_cache_purge, windows_old_present, VolumeCacheKind,
                    VolumeCachePurgeStatus,
                };
                if !windows_old_present() {
                    return ElevatedResponse {
                        success: true,
                        message: "No previous Windows installation (Windows.old) found."
                            .to_string(),
                    };
                }
                match volume_cache_purge(VolumeCacheKind::PreviousInstallations, &|| false) {
                    Ok(purge)
                        if matches!(
                            purge.status,
                            VolumeCachePurgeStatus::Completed
                                | VolumeCachePurgeStatus::Partial
                                | VolumeCachePurgeStatus::NothingToPurge
                        ) =>
                    {
                        ElevatedResponse {
                            success: true,
                            message: format!(
                                "Previous Windows installation cleanup finished ({} bytes freed).",
                                purge.released_bytes
                            ),
                        }
                    }
                    Ok(purge) => ElevatedResponse {
                        success: false,
                        message: format!(
                            "Previous Windows installation COM cleanup finished with status {:?}.",
                            purge.status
                        ),
                    },
                    Err(e) => ElevatedResponse {
                        success: false,
                        message: format!("Previous Windows installation cleanup failed: {}", e),
                    },
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                ElevatedResponse {
                    success: false,
                    message: "Windows.old cleanup is only supported on Windows.".to_string(),
                }
            }
        }

        "create_restore_point" => {
            #[cfg(target_os = "windows")]
            {
                use freemydisk_platform::windows::disk_cleanup::{
                    create_restore_point, RestorePointOutcome,
                };
                let desc = if req.payload.trim().is_empty() {
                    "FreeMyDisk before system cleanup"
                } else {
                    req.payload.trim()
                };
                match create_restore_point(desc) {
                    Ok(RestorePointOutcome::Created) => ElevatedResponse {
                        success: true,
                        message: "Windows System Restore point created successfully.".to_string(),
                    },
                    Ok(RestorePointOutcome::NotCreated) => ElevatedResponse {
                        success: true,
                        message: "Restore point skipped by Windows (System Restore may be off or a point was already created in the last 24 hours)."
                            .to_string(),
                    },
                    Err(e) => ElevatedResponse {
                        success: false,
                        message: format!("Failed to create restore point: {}", e),
                    },
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                ElevatedResponse {
                    success: false,
                    message: "Restore points are only supported on Windows.".to_string(),
                }
            }
        }

        "driver_store_prune" => {
            // Payload: comma-separated list of validated `oemNN.inf` package names.
            // Never passes `/force` to pnputil so Windows refuses removal of active drivers.
            let names: Vec<String> = req
                .payload
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| {
                    s.starts_with("oem")
                        && s.ends_with(".inf")
                        && s.len() > 7
                        && s[3..s.len() - 4].chars().all(|c| c.is_ascii_digit())
                })
                .collect();
            if names.is_empty() {
                return ElevatedResponse {
                    success: false,
                    message: "No valid oemNN.inf driver packages specified.".to_string(),
                };
            }
            let mut removed = 0usize;
            let mut refused = 0usize;
            for oem in &names {
                if cmd_ok("pnputil", &["/delete-driver", oem]) {
                    removed += 1;
                } else {
                    refused += 1;
                }
            }
            ElevatedResponse {
                success: removed > 0 || refused == 0,
                message: format!(
                    "Removed {} superseded driver package(s); {} refused or in use.",
                    removed, refused
                ),
            }
        }

        "sfc_scan" => {
            let output = hidden_cmd("sfc").args(["/scannow"]).output();
            match output {
                Ok(out) if out.status.success() => ElevatedResponse {
                    success: true,
                    message: "System File Checker scan completed successfully.".to_string(),
                },
                Ok(out) => ElevatedResponse {
                    success: false,
                    message: failure_text(&out, "sfc /scannow failed"),
                },
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Failed to run SFC: {}", e),
                },
            }
        }

        "system_integrity_repair" => {
            let dism = hidden_cmd("dism")
                .args(["/Online", "/Cleanup-Image", "/RestoreHealth"])
                .output();
            let sfc = hidden_cmd("sfc").args(["/scannow"]).output();
            integrity_repair_response(&dism, &sfc)
        }

        "print_queue_purge" => {
            let _ = hidden_cmd("net").args(["stop", "spooler"]).output();
            let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
            let spool_printers = PathBuf::from(windir).join(r"System32\spool\PRINTERS");
            let outcome = if spool_printers.exists() {
                clear_dir_entries(&spool_printers, true)
            } else {
                Ok((0, 0))
            };
            let started = cmd_ok("net", &["start", "spooler"]);
            let mut resp = cleanup_response(outcome, "printer spool");
            if !started {
                resp.success = false;
                resp.message
                    .push_str(" The Print Spooler service did not restart.");
            }
            resp
        }

        "audio_service_reset" => {
            let _ = hidden_cmd("net").args(["stop", "audiosrv"]).output();
            let _ = hidden_cmd("net")
                .args(["stop", "AudioEndpointBuilder"])
                .output();
            // Stopping fails when a service is already stopped; only the restart counts.
            let builder = cmd_ok("net", &["start", "AudioEndpointBuilder"]);
            let audio = cmd_ok("net", &["start", "audiosrv"]);
            ElevatedResponse {
                success: builder && audio,
                message: if builder && audio {
                    "Windows Audio engine and AudioEndpointBuilder restarted successfully."
                        .to_string()
                } else {
                    format!(
                        "Audio restart incomplete (AudioEndpointBuilder: {}, Windows Audio: {}).",
                        ok_word(builder),
                        ok_word(audio)
                    )
                },
            }
        }

        "time_service_sync" => {
            let _ = hidden_cmd("net").args(["start", "w32time"]).output();
            let output = hidden_cmd("w32tm").args(["/resync", "/force"]).output();
            match output {
                Ok(o) if o.status.success() => ElevatedResponse {
                    success: true,
                    message: "Windows Time Service resynchronized system clock with NTP servers."
                        .to_string(),
                },
                Ok(o) => ElevatedResponse {
                    success: false,
                    message: failure_text(&o, "w32tm /resync failed"),
                },
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Failed to execute w32tm: {}", e),
                },
            }
        }

        "toggle_hklm_startup" => {
            #[derive(Deserialize)]
            struct TogglePayload {
                #[serde(rename = "entryId", alias = "entry_id")]
                entry_id: String,
                enable: bool,
            }

            match serde_json::from_str::<TogglePayload>(&req.payload) {
                Ok(p) => {
                    if !p.entry_id.starts_with("hklm:run:") {
                        ElevatedResponse {
                            success: false,
                            message: "Invalid startup entry ID: must start with hklm:run:"
                                .to_string(),
                        }
                    } else {
                        use freemydisk_platform::traits::PlatformStartup;
                        let handler = freemydisk_platform::get_platform();
                        match handler.set_startup_entry_state(&p.entry_id, p.enable) {
                            Ok(()) => ElevatedResponse {
                                success: true,
                                message: format!(
                                    "Startup item '{}' state successfully updated to {}.",
                                    p.entry_id,
                                    if p.enable { "enabled" } else { "disabled" }
                                ),
                            },
                            Err(e) => ElevatedResponse {
                                success: false,
                                message: format!("Failed to set startup item state: {}", e),
                            },
                        }
                    }
                }
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Invalid JSON payload for toggle_hklm_startup: {}", e),
                },
            }
        }

        "delete_hklm_startup" => {
            #[derive(Deserialize)]
            struct DeletePayload {
                #[serde(rename = "entryId", alias = "entry_id")]
                entry_id: String,
            }

            match serde_json::from_str::<DeletePayload>(&req.payload) {
                Ok(p) => {
                    if !p.entry_id.starts_with("hklm:run:") {
                        ElevatedResponse {
                            success: false,
                            message: "Invalid startup entry ID: must start with hklm:run:"
                                .to_string(),
                        }
                    } else {
                        use freemydisk_platform::traits::PlatformStartup;
                        let handler = freemydisk_platform::get_platform();
                        match handler.delete_startup_entry(&p.entry_id) {
                            Ok(()) => ElevatedResponse {
                                success: true,
                                message: format!(
                                    "Startup item '{}' successfully removed from Windows startup.",
                                    p.entry_id
                                ),
                            },
                            Err(e) => ElevatedResponse {
                                success: false,
                                message: format!("Failed to remove startup item: {}", e),
                            },
                        }
                    }
                }
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Invalid JSON payload for delete_hklm_startup: {}", e),
                },
            }
        }

        "clean_hklm_registry_leftover" => {
            #[derive(Deserialize)]
            struct RegPayload {
                #[serde(rename = "keyPath", alias = "key_path")]
                key_path: String,
            }

            match serde_json::from_str::<RegPayload>(&req.payload) {
                Ok(p) => {
                    let trimmed = p.key_path.trim();
                    let policy =
                        freemydisk_platform::registry_policy::validate_leftover_key(trimmed);
                    if !trimmed.to_ascii_uppercase().starts_with(r"HKLM\") || policy.is_err() {
                        ElevatedResponse {
                            success: false,
                            message: policy.err().unwrap_or_else(|| {
                                "Only HKLM leftover keys are handled here".to_string()
                            }),
                        }
                    } else {
                        #[cfg(target_os = "windows")]
                        {
                            use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS};
                            use winreg::RegKey;

                            let remaining = &trimmed[5..]; // skip "HKLM\"
                            let (parent_path, child_name) = match remaining.rfind('\\') {
                                Some(idx) => (&remaining[..idx], &remaining[idx + 1..]),
                                None => {
                                    return ElevatedResponse {
                                        success: false,
                                        message: "Cannot delete top-level registry hive"
                                            .to_string(),
                                    };
                                }
                            };

                            let child_lower = child_name.to_lowercase();
                            let whitelist = [
                                "microsoft",
                                "classes",
                                "policies",
                                "registeredapplications",
                                "windows",
                                "clients",
                                "intel",
                                "nvidia",
                                "amd",
                                "freemydisk",
                                "wow6432node",
                                "oem",
                                "device",
                            ];
                            if whitelist.contains(&child_lower.as_str()) {
                                ElevatedResponse {
                                    success: false,
                                    message: format!(
                                        "Refusing to delete system registry key: {}",
                                        child_name
                                    ),
                                }
                            } else {
                                let root = RegKey::predef(HKEY_LOCAL_MACHINE);
                                match root.open_subkey_with_flags(parent_path, KEY_ALL_ACCESS) {
                                    Ok(parent) => match parent.delete_subkey_all(child_name) {
                                        Ok(()) => ElevatedResponse {
                                            success: true,
                                            message: format!(
                                                "Leftover registry key '{}' successfully deleted.",
                                                trimmed
                                            ),
                                        },
                                        Err(e) => ElevatedResponse {
                                            success: false,
                                            message: format!("Failed to delete subkey: {}", e),
                                        },
                                    },
                                    Err(e) => ElevatedResponse {
                                        success: false,
                                        message: format!("Failed to open parent key: {}", e),
                                    },
                                }
                            }
                        }
                        #[cfg(not(target_os = "windows"))]
                        {
                            ElevatedResponse {
                                success: false,
                                message: "Registry operations only supported on Windows"
                                    .to_string(),
                            }
                        }
                    }
                }
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!(
                        "Invalid JSON payload for clean_hklm_registry_leftover: {}",
                        e
                    ),
                },
            }
        }

        "wsl_vhdx_optimize" => {
            let vhdx_path = req.payload.trim();
            let path = PathBuf::from(vhdx_path);

            // Validation: Path must end with .vhdx and be an existing file
            if !vhdx_path.to_lowercase().ends_with(".vhdx") || !path.is_file() {
                return ElevatedResponse {
                    success: false,
                    message: "Invalid or nonexistent VHDX file path specified".to_string(),
                };
            }

            // Canonical validation defense (§9.2 & §9.3): Reject protected system locations
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            let canon_upper = canonical.to_string_lossy().to_ascii_uppercase();
            if canon_upper.contains(r"WINDOWS\SYSTEM32")
                || canon_upper.starts_with(r"\\?\C:\WINDOWS")
                || canon_upper.starts_with(r"\\?\C:\BOOT")
            {
                return ElevatedResponse {
                    success: false,
                    message: "Forbidden VHDX path: refers to protected system location".to_string(),
                };
            }

            let clean_path = path.to_string_lossy().replace('"', "");
            let diskpart_script = format!(
                "select vdisk file=\"{}\"\r\nattach vdisk readonly\r\ncompact vdisk\r\ndetach vdisk\r\nexit\r\n",
                clean_path
            );

            // The script goes through stdin. A script file in the user's %TEMP%
            // could be swapped by an unelevated process before diskpart (running
            // as admin) reads it.
            let output = run_with_stdin(hidden_cmd("diskpart"), &diskpart_script);

            match output {
                Ok(out) => {
                    let stdout_str = String::from_utf8_lossy(&out.stdout).to_string();
                    let stderr_str = String::from_utf8_lossy(&out.stderr).to_string();

                    if stdout_str
                        .to_lowercase()
                        .contains("diskpart has encountered an error")
                    {
                        let err_detail = stdout_str
                            .lines()
                            .filter(|l| {
                                let low = l.to_lowercase();
                                low.contains("error")
                                    || low.contains("cannot access")
                                    || low.contains("failed")
                            })
                            .collect::<Vec<_>>()
                            .join("; ");
                        ElevatedResponse {
                            success: false,
                            message: if err_detail.is_empty() {
                                stdout_str
                            } else {
                                err_detail
                            },
                        }
                    } else if !out.status.success() {
                        let msg = if !stderr_str.trim().is_empty() {
                            stderr_str
                        } else if !stdout_str.trim().is_empty() {
                            stdout_str
                        } else {
                            "Diskpart process exited with failure code".to_string()
                        };
                        ElevatedResponse {
                            success: false,
                            message: msg,
                        }
                    } else {
                        ElevatedResponse {
                            success: true,
                            message: "VHDX virtual disk compacted successfully.".to_string(),
                        }
                    }
                }
                Err(e) => ElevatedResponse {
                    success: false,
                    message: format!("Failed to execute diskpart: {}", e),
                },
            }
        }

        _ => ElevatedResponse {
            success: false,
            message: format!(
                "Operation '{}' rejected: not in elevation allowlist",
                req.operation
            ),
        },
    }
}

/// Text of console output. Some tools (sfc) write UTF-16LE when redirected.
fn console_text(bytes: &[u8]) -> String {
    let zeros = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    let text = if bytes.len() >= 4 && zeros * 2 >= bytes.len() / 2 {
        let words: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&words)
    } else {
        String::from_utf8_lossy(bytes).to_string()
    };
    text.replace('\0', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Message for a command that exited with failure: its output, or `fallback`
/// with the exit code when it printed nothing.
fn failure_text(out: &std::process::Output, fallback: &str) -> String {
    let err = console_text(&out.stderr);
    let text = if err.is_empty() {
        console_text(&out.stdout)
    } else {
        err
    };
    if text.is_empty() {
        format!("{} (exit code {:?}).", fallback, out.status.code())
    } else {
        text
    }
}

/// Result of DISM /RestoreHealth followed by sfc /scannow. Both must succeed;
/// a failure of either is reported with its output.
fn integrity_repair_response(
    dism: &io::Result<std::process::Output>,
    sfc: &io::Result<std::process::Output>,
) -> ElevatedResponse {
    let dism_err = match dism {
        Ok(o) if o.status.success() => None,
        Ok(o) => Some(format!(
            "DISM: {}",
            failure_text(o, "DISM /RestoreHealth failed")
        )),
        Err(e) => Some(format!("DISM could not run: {}", e)),
    };
    let sfc_err = match sfc {
        Ok(o) if o.status.success() => None,
        Ok(o) => Some(format!("SFC: {}", failure_text(o, "sfc /scannow failed"))),
        Err(e) => Some(format!("SFC could not run: {}", e)),
    };
    match (dism_err, sfc_err) {
        (None, None) => ElevatedResponse {
            success: true,
            message:
                "System integrity repair completed (DISM health restored & SFC scan verified)."
                    .to_string(),
        },
        (d, s) => ElevatedResponse {
            success: false,
            message: [d, s].into_iter().flatten().collect::<Vec<_>>().join(" "),
        },
    }
}

/// True for a pipe name the app creates: `\\.\pipe\freemydisk-elev-<uuid>`.
fn is_response_pipe_name(name: &str) -> bool {
    name.strip_prefix(r"\\.\pipe\freemydisk-elev-")
        .is_some_and(|id| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
}

/// Writes the response to the app's pipe. The connection asks for
/// identification-level impersonation only, so the pipe's owner cannot act
/// with this process's administrator token.
fn write_to_pipe(name: &str, data: &[u8]) {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
        options.security_qos_flags(SECURITY_IDENTIFICATION);
    }
    if let Ok(mut pipe) = options.open(name) {
        let _ = pipe.write_all(data);
    }
}

fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 || !hex.is_ascii() {
        return Err("malformed hex".to_string());
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

/// True for a user account SID such as `S-1-5-21-111-222-333-1001`: only
/// digits and dashes, so it can never form `..` or another path.
fn is_valid_user_sid(sid: &str) -> bool {
    let mut parts = sid.split('-');
    parts.next() == Some("S")
        && sid.len() <= 184
        && sid.starts_with("S-1-5-21-")
        && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Deletes every entry in `<drive>:\$Recycle.Bin\<sid>\` on all drives except
/// the top-level desktop.ini. `remove_dir_all` removes links inside the bin
/// without following them. Returns (removed, failed) entry counts.
fn empty_user_bins(sid: &str) -> (u64, u64) {
    let (mut removed, mut failed) = (0u64, 0u64);
    for letter in b'A'..=b'Z' {
        let bin = PathBuf::from(format!("{}:\\$Recycle.Bin\\{}", letter as char, sid));
        let Ok(entries) = std::fs::read_dir(&bin) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let path = entry.path();
            let is_dir = entry
                .file_type()
                .map(|t| t.is_dir() && !t.is_symlink())
                .unwrap_or(false);
            let ok = if is_dir {
                std::fs::remove_dir_all(&path).is_ok()
            } else {
                std::fs::remove_file(&path)
                    .or_else(|_| std::fs::remove_dir(&path))
                    .is_ok()
            };
            if ok {
                removed += 1;
            } else {
                failed += 1;
            }
        }
    }
    (removed, failed)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Arguments:
    //   --request-hex <hex>      request JSON, hex encoded (used through the UAC prompt;
    //                            the command line cannot be changed after launch)
    //   --response-pipe <name>   named pipe the app created for the response when using
    //                            --request-hex (never a file path: an unelevated process
    //                            could redirect a path to make this process write elsewhere)
    let mut request_hex: Option<String> = None;
    let mut response_pipe: Option<String> = None;

    let mut i = 1;
    while i < args.len() {
        let value = args.get(i + 1).cloned();
        match (args[i].as_str(), value) {
            ("--request-hex", Some(v)) => request_hex = Some(v),
            ("--response-pipe", Some(v)) => response_pipe = Some(v),
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
    }

    if let (Some(hex), Some(pipe_name)) = (request_hex, response_pipe) {
        if !is_response_pipe_name(&pipe_name) {
            return;
        }
        let resp = match decode_hex(&hex).and_then(|bytes| {
            serde_json::from_slice::<ElevatedRequest>(&bytes).map_err(|e| e.to_string())
        }) {
            Ok(req) => handle_request(req),
            Err(e) => ElevatedResponse {
                success: false,
                message: format!("Invalid request: {}", e),
            },
        };
        write_to_pipe(
            &pipe_name,
            serde_json::to_string(&resp).unwrap_or_default().as_bytes(),
        );
        return;
    }

    // Default: read from stdin, write to stdout
    let mut buffer = String::new();
    if io::stdin().read_to_string(&mut buffer).is_ok() {
        if let Ok(req) = serde_json::from_str::<ElevatedRequest>(&buffer) {
            let resp = handle_request(req);
            if let Ok(json) = serde_json::to_string(&resp) {
                let _ = io::stdout().write_all(json.as_bytes());
            }
        } else {
            let resp = ElevatedResponse {
                success: false,
                message: "Invalid JSON request payload".to_string(),
            };
            if let Ok(json) = serde_json::to_string(&resp) {
                let _ = io::stdout().write_all(json.as_bytes());
            }
        }
    }
}

#[cfg(test)]
mod sid_tests {
    use super::is_valid_user_sid;

    #[test]
    fn only_plain_user_sids_are_accepted() {
        assert!(is_valid_user_sid(
            "S-1-5-21-2105648121-1751983684-3216264173-1001"
        ));
        assert!(!is_valid_user_sid("S-1-5-18"));
        assert!(!is_valid_user_sid("S-1-5-21-1-2-3-1001\\..\\.."));
        assert!(!is_valid_user_sid("S-1-5-21-1-2-3-1001/x"));
        assert!(!is_valid_user_sid("S-1-5-21--1001"));
        assert!(!is_valid_user_sid(""));
    }
}

#[cfg(all(test, target_os = "windows"))]
mod stdin_tests {
    use super::{hidden_cmd, run_with_stdin};

    #[test]
    fn script_is_passed_through_stdin() {
        let mut cmd = hidden_cmd("findstr");
        cmd.arg("compact");
        let out = run_with_stdin(cmd, "select vdisk\r\ncompact vdisk\r\nexit\r\n").unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("compact vdisk"));
        assert!(!text.contains("select vdisk"));
    }
}

#[cfg(test)]
mod cleanup_outcome_tests {
    use super::{cleanup_response, clear_dir_entries};

    #[test]
    fn an_unreadable_folder_is_a_failure() {
        let missing = std::env::temp_dir().join("fmd_no_such_dir_for_test");
        let resp = cleanup_response(clear_dir_entries(&missing, false), "x");
        assert!(!resp.success);
    }

    #[test]
    fn cleared_entries_are_counted() {
        let dir = std::env::temp_dir().join(format!("fmd_helper_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a"), b"1").unwrap();
        assert_eq!(clear_dir_entries(&dir, true).unwrap(), (1, 0));
        assert_eq!(clear_dir_entries(&dir, false).unwrap(), (1, 0));
        let _ = std::fs::remove_dir(&dir);
        assert!(!cleanup_response(Ok((0, 3)), "x").success);
        assert!(cleanup_response(Ok((2, 3)), "x").success);
    }
}

#[cfg(test)]
mod repair_outcome_tests {
    use super::{console_text, integrity_repair_response};
    use std::process::Command;

    fn exit_with(code: i32) -> std::io::Result<std::process::Output> {
        #[cfg(windows)]
        let out = Command::new("cmd")
            .args(["/C", &format!("exit {}", code)])
            .output();
        #[cfg(not(windows))]
        let out = Command::new("sh")
            .args(["-c", &format!("exit {}", code)])
            .output();
        out
    }

    #[test]
    fn a_failed_step_is_a_failure() {
        assert!(integrity_repair_response(&exit_with(0), &exit_with(0)).success);
        assert!(!integrity_repair_response(&exit_with(0), &exit_with(1)).success);
        assert!(!integrity_repair_response(&exit_with(87), &exit_with(0)).success);
    }

    #[test]
    fn utf16_console_output_is_decoded() {
        let bytes: Vec<u8> = "Windows Resource Protection"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(console_text(&bytes), "Windows Resource Protection");
        assert_eq!(console_text(b"plain  text\r\n"), "plain text");
    }
}

#[cfg(test)]
mod pipe_name_tests {
    use super::is_response_pipe_name;

    #[test]
    fn the_helper_writes_only_to_app_pipes() {
        assert!(is_response_pipe_name(
            r"\\.\pipe\freemydisk-elev-0f8b1c2a-3d4e-4f50-8a6b-7c8d9e0f1a2b"
        ));
        assert!(!is_response_pipe_name(r"C:\Windows\System32\evil.dll"));
        assert!(!is_response_pipe_name(r"\\.\pipe\freemydisk-elev-x"));
        assert!(!is_response_pipe_name(
            r"\\.\pipe\freemydisk-elev-..\..\..\..\Windows\System32\x"
        ));
        // A path that only looks like the pipe prefix is refused too.
        assert!(!is_response_pipe_name(
            r"\.\pipe\freemydisk-elev-0f8b1c2a-3d4e-4f50-8a6b-7c8d9e0f1a2b"
        ));
    }
}
