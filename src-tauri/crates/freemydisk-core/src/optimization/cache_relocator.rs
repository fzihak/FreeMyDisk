//! Safe NTFS Junction cache relocation from `C:` to secondary drives (`D:`, `G:`, etc.).
//!
//! Safety sequence (adapted from MIT-licensed concepts in `PooryaShadfar/Windows-Disk-Sweep`,
//! hardened in Rust):
//! 1. Validate source is NOT already a reparse point / junction and NOT a protected OS/profile folder.
//! 2. Validate destination drive is different from source and has enough free space.
//! 3. Atomic rename lock-probe (`src` -> `src.freemydisk-moving`): fails instantly without side effects
//!    if any process holds open handles inside `src`.
//! 4. Copy tree without following junctions/symlinks, then verify file count & byte count.
//! 5. Create NTFS directory junction (`mklink /J <src> <dest>`) and verify link attribute.
//! 6. Remove `src.freemydisk-moving` only AFTER the junction is verified live.
//!    Any failure in steps 4-5 automatically rolls back `src.freemydisk-moving` -> `src`.

use freemydisk_platform::{
    get_platform, is_link_or_reparse_point, PlatformApplications, PlatformFilesystem,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelocatableCache {
    pub id: String,
    pub name: String,
    pub category: String,
    pub source_path: String,
    pub size_bytes: u64,
    pub is_already_junction: bool,
    pub junction_target: Option<String>,
    pub running_blockers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetDriveOption {
    pub root: String,
    pub label: String,
    pub available_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheRelocationOverview {
    pub caches: Vec<RelocatableCache>,
    pub target_drives: Vec<TargetDriveOption>,
    pub total_on_system_drive_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelocateResult {
    pub success: bool,
    pub source_path: String,
    pub destination_path: String,
    pub moved_bytes: u64,
    pub message: String,
}

struct KnownCacheSpec {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    rel_path: &'static str,
    blockers: &'static [&'static str],
}

const KNOWN_CACHES: &[KnownCacheSpec] = &[
    KnownCacheSpec {
        id: "cargo",
        name: "Cargo (.cargo)",
        category: "Rust",
        rel_path: ".cargo",
        blockers: &["cargo.exe", "rustc.exe", "rust-analyzer.exe"],
    },
    KnownCacheSpec {
        id: "rustup",
        name: "Rustup Toolchains (.rustup)",
        category: "Rust",
        rel_path: ".rustup",
        blockers: &["rustup.exe", "rustc.exe", "cargo.exe"],
    },
    KnownCacheSpec {
        id: "pnpm_store",
        name: "pnpm Store",
        category: "Node.js",
        rel_path: r"AppData\Local\pnpm\store",
        blockers: &["pnpm.exe", "node.exe"],
    },
    KnownCacheSpec {
        id: "npm_cache_local",
        name: "npm Cache (Local)",
        category: "Node.js",
        rel_path: r"AppData\Local\npm-cache",
        blockers: &["node.exe"],
    },
    KnownCacheSpec {
        id: "npm_cache_roaming",
        name: "npm Cache (Roaming)",
        category: "Node.js",
        rel_path: r"AppData\Roaming\npm-cache",
        blockers: &["node.exe"],
    },
    KnownCacheSpec {
        id: "uv_cache",
        name: "Python uv Cache",
        category: "Python",
        rel_path: r"AppData\Local\uv\cache",
        blockers: &["uv.exe", "python.exe"],
    },
    KnownCacheSpec {
        id: "pip_cache",
        name: "Python pip Cache",
        category: "Python",
        rel_path: r"AppData\Local\pip\Cache",
        blockers: &["pip.exe", "python.exe"],
    },
    KnownCacheSpec {
        id: "playwright",
        name: "Playwright Browsers (ms-playwright)",
        category: "Testing / AI",
        rel_path: r"AppData\Local\ms-playwright",
        blockers: &["chrome.exe", "chromium.exe", "msedge.exe", "firefox.exe"],
    },
    KnownCacheSpec {
        id: "nuget",
        name: "NuGet Packages (.nuget\\packages)",
        category: ".NET",
        rel_path: r".nuget\packages",
        blockers: &["dotnet.exe", "msbuild.exe", "devenv.exe"],
    },
    KnownCacheSpec {
        id: "gradle",
        name: "Gradle Caches (.gradle\\caches)",
        category: "Java / Android",
        rel_path: r".gradle\caches",
        blockers: &["java.exe", "javaw.exe"],
    },
    KnownCacheSpec {
        id: "ollama",
        name: "Ollama Models (.ollama\\models)",
        category: "AI / LLM",
        rel_path: r".ollama\models",
        blockers: &["ollama.exe", "ollama_llama_server.exe"],
    },
    KnownCacheSpec {
        id: "huggingface",
        name: "Hugging Face Cache (.cache\\huggingface)",
        category: "AI / LLM",
        rel_path: r".cache\huggingface",
        blockers: &["python.exe"],
    },
    KnownCacheSpec {
        id: "android_sdk",
        name: "Android SDK",
        category: "Android",
        rel_path: r"AppData\Local\Android\Sdk",
        blockers: &["adb.exe", "emulator.exe", "studio64.exe"],
    },
    KnownCacheSpec {
        id: "android_avd",
        name: "Android AVD Emulators (.android\\avd)",
        category: "Android",
        rel_path: r".android\avd",
        blockers: &["emulator.exe", "qemu-system-x86_64.exe"],
    },
];

fn dir_stats_no_links(root: &Path) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_file() {
            files += 1;
            bytes = bytes.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
        }
    }
    (bytes, files)
}

fn drive_letter_of(path: &Path) -> Option<char> {
    let s = path.to_string_lossy();
    let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    if first.is_ascii_alphabetic() && chars.next() == Some(':') {
        Some(first.to_ascii_uppercase())
    } else {
        None
    }
}

/// Discovers user profile roots on the system drive, including the main user profile
/// and any nested isolated agent profile directories (`AntigravityProfiles\*`).
fn discover_profile_roots() -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_unique = |label: String, p: PathBuf| {
        if !p.is_dir() {
            return;
        }
        let key = p.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            roots.push((label, p));
        }
    };

    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(&profile);
        if let Some(parent) = p.parent() {
            if parent.file_name().is_some_and(|n| {
                n.to_string_lossy()
                    .eq_ignore_ascii_case("AntigravityProfiles")
            }) {
                if let Some(real_home) = parent.parent() {
                    let user_name = real_home
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "User".to_string());
                    push_unique(user_name, real_home.to_path_buf());
                    if let Ok(entries) = std::fs::read_dir(parent) {
                        for e in entries.flatten() {
                            if e.path().is_dir() {
                                let acc = e.file_name().to_string_lossy().to_string();
                                push_unique(format!("Profile/{}", acc), e.path());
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
        push_unique(name, p.clone());

        let ag_dir = p.join("AntigravityProfiles");
        if ag_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&ag_dir) {
                for e in entries.flatten() {
                    if e.path().is_dir() {
                        let acc = e.file_name().to_string_lossy().to_string();
                        push_unique(format!("Profile/{}", acc), e.path());
                    }
                }
            }
        }
    }

    roots
}

/// Scans `C:` for heavy developer/AI caches eligible for transparent NTFS Junction relocation.
pub fn scan_relocatable_caches() -> CacheRelocationOverview {
    let sys_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('C');

    let platform = get_platform();
    let running: HashSet<String> = platform
        .list_running_processes()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.name.to_ascii_lowercase())
        .collect();

    let target_drives: Vec<TargetDriveOption> = platform
        .list_volumes()
        .unwrap_or_default()
        .into_iter()
        .filter(|v| {
            !v.is_removable
                && v.file_system.eq_ignore_ascii_case("NTFS")
                && drive_letter_of(Path::new(&v.mount_point)) != Some(sys_drive)
        })
        .map(|v| TargetDriveOption {
            root: v.mount_point,
            label: v.volume_name,
            available_bytes: v.available_bytes,
            total_bytes: v.total_bytes,
        })
        .collect();

    let mut caches = Vec::new();
    let profiles = discover_profile_roots();

    for (profile_label, home) in profiles {
        let is_nested_profile = profile_label.starts_with("Profile/");
        for spec in KNOWN_CACHES {
            let full = home.join(spec.rel_path);
            if !full.exists() {
                continue;
            }
            let is_junction = is_link_or_reparse_point(&full);
            let junction_target = if is_junction {
                std::fs::read_link(&full)
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            } else {
                None
            };
            let size_bytes = if is_junction {
                0
            } else {
                dir_stats_no_links(&full).0
            };
            // Skip tiny folders (< 10 MB) unless already relocated as a junction.
            if !is_junction && size_bytes < 10 * 1024 * 1024 {
                continue;
            }
            let running_blockers: Vec<String> = spec
                .blockers
                .iter()
                .filter(|b| running.contains(&b.to_ascii_lowercase()))
                .map(|b| (*b).to_string())
                .collect();
            let display_name = if is_nested_profile {
                format!("{} ({})", spec.name, profile_label)
            } else {
                spec.name.to_string()
            };
            caches.push(RelocatableCache {
                id: format!(
                    "{}:{}",
                    profile_label.to_ascii_lowercase().replace('/', "_"),
                    spec.id
                ),
                name: display_name,
                category: spec.category.to_string(),
                source_path: full.to_string_lossy().to_string(),
                size_bytes,
                is_already_junction: is_junction,
                junction_target,
                running_blockers,
            });
        }
    }

    caches.sort_by(|a, b| {
        a.is_already_junction
            .cmp(&b.is_already_junction)
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
    });

    let total_on_system_drive_bytes = caches
        .iter()
        .filter(|c| !c.is_already_junction)
        .map(|c| c.size_bytes)
        .sum();

    CacheRelocationOverview {
        caches,
        target_drives,
        total_on_system_drive_bytes,
    }
}

/// Validates that `source` is safe to relocate to `target_root`.
pub fn validate_relocation(
    source: &Path,
    target_root: &Path,
    require_different_drive: bool,
) -> Result<(), String> {
    if !source.exists() || !source.is_dir() {
        return Err(format!(
            "Source directory does not exist: {}",
            source.display()
        ));
    }
    if is_link_or_reparse_point(source) {
        return Err(format!(
            "Directory is already a junction or symlink: {}",
            source.display()
        ));
    }
    let norm = source
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if norm.len() <= 3 {
        return Err("Cannot relocate a drive root.".to_string());
    }
    let windir = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("WINDIR"))
        .unwrap_or_else(|_| r"C:\Windows".to_string())
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    if norm == windir || norm.starts_with(&format!("{}\\", windir)) {
        return Err("Folders inside Windows cannot be relocated.".to_string());
    }
    for env_key in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if let Ok(val) = std::env::var(env_key) {
            if norm == val.trim_end_matches('\\').to_ascii_lowercase() {
                return Err(format!(
                    "Protected root folder ({}) cannot be relocated.",
                    env_key
                ));
            }
        }
    }
    if !target_root.exists() || !target_root.is_dir() {
        return Err(format!(
            "Target drive/directory does not exist: {}",
            target_root.display()
        ));
    }
    if require_different_drive {
        if let (Some(src_d), Some(dst_d)) = (drive_letter_of(source), drive_letter_of(target_root))
        {
            if src_d == dst_d {
                return Err(format!(
                    "Target drive ({}:) must be different from source drive ({}:).",
                    dst_d, src_d
                ));
            }
        }
    }
    Ok(())
}

fn copy_tree_no_links(src: &Path, dst: &Path) -> Result<(u64, u64), String> {
    std::fs::create_dir_all(dst)
        .map_err(|e| format!("Failed to create {}: {}", dst.display(), e))?;
    let mut bytes = 0u64;
    let mut files = 0u64;
    for entry in walkdir::WalkDir::new(src)
        .follow_links(false)
        .min_depth(1)
        .into_iter()
    {
        let entry = entry.map_err(|e| format!("Walk error: {}", e))?;
        let rel = entry
            .path()
            .strip_prefix(src)
            .map_err(|e| format!("Strip prefix error: {}", e))?;
        let target = dst.join(rel);
        if is_link_or_reparse_point(entry.path()) {
            continue;
        }
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|e| format!("mkdir {}: {}", target.display(), e))?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("mkdir parent {}: {}", parent.display(), e))?;
            }
            let copied = std::fs::copy(entry.path(), &target).map_err(|e| {
                format!(
                    "copy {} -> {}: {}",
                    entry.path().display(),
                    target.display(),
                    e
                )
            })?;
            bytes = bytes.saturating_add(copied);
            files += 1;
        }
    }
    Ok((bytes, files))
}

#[cfg(target_os = "windows")]
fn create_ntfs_junction(link: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let windir = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("WINDIR"))
        .unwrap_or_else(|_| r"C:\Windows".to_string());
    let cmd_exe = PathBuf::from(windir).join(r"System32\cmd.exe");
    let out = std::process::Command::new(cmd_exe)
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to invoke mklink: {}", e))?;
    if !out.status.success() || !link.exists() || !is_link_or_reparse_point(link) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "mklink /J failed: {} {}",
            stdout.trim(),
            stderr.trim()
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn create_ntfs_junction(_link: &Path, _target: &Path) -> Result<(), String> {
    Err("NTFS Junction relocation is only supported on Windows.".to_string())
}

fn safe_slug_from_source(source: &Path) -> String {
    let parts: Vec<String> = source
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    let tail = if parts.len() >= 2 {
        format!("{}_{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        parts.last().cloned().unwrap_or_else(|| "cache".to_string())
    };
    tail.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Safely relocates `source_path` into `<target_drive_root>\FreeMyDisk-Caches\<slug>` and leaves
/// a transparent NTFS Directory Junction in its place.
pub fn relocate_cache_to_drive(
    source_path: &Path,
    target_drive_root: &Path,
) -> Result<RelocateResult, String> {
    relocate_cache_impl(source_path, target_drive_root, true, 512 * 1024 * 1024)
}

pub(crate) fn relocate_cache_impl(
    source_path: &Path,
    target_drive_root: &Path,
    require_different_drive: bool,
    free_space_margin_bytes: u64,
) -> Result<RelocateResult, String> {
    validate_relocation(source_path, target_drive_root, require_different_drive)?;

    let (orig_bytes, orig_files) = dir_stats_no_links(source_path);
    if free_space_margin_bytes > 0 {
        if let Some(dst_drive) = drive_letter_of(target_drive_root) {
            if let Ok(vols) = get_platform().list_volumes() {
                if let Some(v) = vols
                    .iter()
                    .find(|v| drive_letter_of(Path::new(&v.mount_point)) == Some(dst_drive))
                {
                    let needed = orig_bytes.saturating_add(free_space_margin_bytes);
                    if v.available_bytes < needed {
                        return Err(format!(
                            "Not enough free space on {}: ({} free, need at least {}).",
                            dst_drive, v.available_bytes, needed
                        ));
                    }
                }
            }
        }
    }

    let dest_base = target_drive_root.join("FreeMyDisk-Caches");
    let slug = safe_slug_from_source(source_path);
    let dest = dest_base.join(&slug);
    if dest.exists()
        && std::fs::read_dir(&dest)
            .map(|mut r| r.next().is_some())
            .unwrap_or(false)
    {
        return Err(format!(
            "Destination folder already exists and is not empty: {}",
            dest.display()
        ));
    }

    // 1. Atomic rename lock-probe on the same volume.
    let parent = source_path
        .parent()
        .ok_or_else(|| "Source directory has no parent.".to_string())?;
    let name = source_path
        .file_name()
        .ok_or_else(|| "Source directory has no file name.".to_string())?
        .to_string_lossy();
    let staged_old = parent.join(format!("{}.freemydisk-moving", name));
    if staged_old.exists() {
        return Err(format!(
            "A previous incomplete relocation folder exists: {}",
            staged_old.display()
        ));
    }

    std::fs::rename(source_path, &staged_old).map_err(|e| {
        format!(
            "Folder is currently in use by another process ({}). Close the app and retry.",
            e
        )
    })?;

    // 2. Copy without following links, verify counts, rollback on any error.
    let copy_outcome = copy_tree_no_links(&staged_old, &dest);
    let (copied_bytes, copied_files) = match copy_outcome {
        Ok(stats) => stats,
        Err(e) => {
            if let Err(rb_err) = std::fs::rename(&staged_old, source_path) {
                log::warn!("Rollback rename after copy failure failed: {rb_err}");
            }
            return Err(format!("Copy failed and was rolled back cleanly: {}", e));
        }
    };

    if copied_bytes < orig_bytes || copied_files < orig_files {
        if let Err(rb_err) = std::fs::rename(&staged_old, source_path) {
            log::warn!("Rollback rename after verification mismatch failed: {rb_err}");
        }
        return Err(format!(
            "Verification mismatch (copied {}/{} bytes, {}/{} files). Rolled back cleanly.",
            copied_bytes, orig_bytes, copied_files, orig_files
        ));
    }

    // 3. Create NTFS Directory Junction at original path.
    if let Err(e) = create_ntfs_junction(source_path, &dest) {
        if let Err(rb_err) = std::fs::rename(&staged_old, source_path) {
            log::warn!("Rollback rename after junction failure failed: {rb_err}");
        }
        return Err(format!(
            "Junction creation failed and original folder was restored: {}",
            e
        ));
    }

    // 4. Delete staged original copy (best-effort; junction is already live).
    let remove_err = std::fs::remove_dir_all(&staged_old).err();
    let message = if let Some(err) = remove_err {
        format!(
            "Relocated to {} and linked via NTFS Junction, but could not remove staging folder {} ({}).",
            dest.display(),
            staged_old.display(),
            err
        )
    } else {
        format!(
            "Successfully relocated to {} and created transparent NTFS Junction ({} files).",
            dest.display(),
            copied_files
        )
    };

    Ok(RelocateResult {
        success: true,
        source_path: source_path.to_string_lossy().to_string(),
        destination_path: dest.to_string_lossy().to_string(),
        moved_bytes: copied_bytes,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_protected_and_same_drive_relocation() {
        let win = PathBuf::from(r"C:\Windows");
        let target = PathBuf::from(r"D:\");
        assert!(validate_relocation(&win, &target, true).is_err());

        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("cache");
        let dst = tmp.path().join("dest");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        // Same drive must fail when require_different_drive is true.
        assert!(validate_relocation(&src, &dst, true).is_err());
        assert!(validate_relocation(&src, &dst, false).is_ok());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn relocates_folder_and_creates_working_ntfs_junction() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("profile").join(".cargo-test");
        let dst_root = tmp.path().join("target_drive");
        std::fs::create_dir_all(src.join("registry")).unwrap();
        std::fs::create_dir_all(&dst_root).unwrap();
        std::fs::write(
            src.join("registry").join("crate.bin"),
            b"hello-junction-data",
        )
        .unwrap();

        let res = relocate_cache_impl(&src, &dst_root, false, 0).expect("relocate must succeed");
        assert!(res.success);
        assert_eq!(res.moved_bytes, 19);
        assert!(
            is_link_or_reparse_point(&src),
            "source must now be an NTFS junction"
        );
        // Reading through the original path must transparently read the relocated file.
        let content = std::fs::read_to_string(src.join("registry").join("crate.bin")).unwrap();
        assert_eq!(content, "hello-junction-data");
        // Re-relocating an already-junctioned folder must be rejected.
        assert!(relocate_cache_impl(&src, &dst_root, false, 0).is_err());
        // Clean up junction before TempDir drop.
        let _ = std::fs::remove_dir(&src);
    }
}
