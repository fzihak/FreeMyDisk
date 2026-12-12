//! Dynamic scanner & safe Recycle-Bin cleaner for old Squirrel app versions (`%LOCALAPPDATA%\<App>\app-*`).
//!
//! Safety invariants:
//! - Only touches folders that contain a sibling `Update.exe` (Squirrel install proof).
//! - Never follows NTFS junctions / symlinks.
//! - Parses dotted numeric versions from `app-X.Y.Z...` and ALWAYS keeps the strictly highest version.
//! - Skips any version currently executing from that directory.
//! - Moves old versions to the OS Recycle Bin (`trash::delete`) with pre-delete re-validation.

use freemydisk_platform::{
    get_platform, is_link_or_reparse_point, PlatformApplications, PlatformFilesystem,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SquirrelOldVersion {
    pub app_name: String,
    pub version: String,
    pub newest_version: String,
    pub path: String,
    pub size_bytes: u64,
    pub in_use: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SquirrelCleanResult {
    pub cleaned_count: usize,
    pub skipped_count: usize,
    pub freed_bytes: u64,
    pub errors: Vec<String>,
}

/// Parses `app-1.2.30-beta` -> `Some(vec![1, 2, 30])`.
pub fn parse_squirrel_version(dir_name: &str) -> Option<Vec<u64>> {
    let rest = dir_name
        .strip_prefix("app-")
        .or_else(|| dir_name.strip_prefix("App-"))?;
    let numeric_head = rest.split(['-', '+']).next()?;
    let parts: Vec<u64> = numeric_head
        .split('.')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then_some(parts)
}

fn dir_size_no_links(root: &Path) -> u64 {
    let mut total = 0u64;
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_file() {
            total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
        }
    }
    total
}

/// Scans `%LOCALAPPDATA%` for superseded Squirrel `app-*` directories.
pub fn scan_squirrel_old_versions() -> Vec<SquirrelOldVersion> {
    let Ok(local) = std::env::var("LOCALAPPDATA") else {
        return Vec::new();
    };
    let running_exes: HashSet<String> = get_platform()
        .list_running_processes()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.exe_path)
        .map(|p| p.to_ascii_lowercase())
        .collect();
    scan_squirrel_old_versions_in(Path::new(&local), &running_exes)
}

/// Testable core scanner with explicit `%LOCALAPPDATA%` root and running process paths.
pub fn scan_squirrel_old_versions_in(
    local_app_data: &Path,
    running_exe_paths_lower: &HashSet<String>,
) -> Vec<SquirrelOldVersion> {
    let Ok(entries) = std::fs::read_dir(local_app_data) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    for entry in entries.flatten() {
        let app_dir = entry.path();
        if !app_dir.is_dir() || is_link_or_reparse_point(&app_dir) {
            continue;
        }
        // Proof that this directory is a Squirrel-managed installation.
        if !app_dir.join("Update.exe").is_file() {
            continue;
        }
        let app_name = entry.file_name().to_string_lossy().to_string();
        let Ok(children) = std::fs::read_dir(&app_dir) else {
            continue;
        };

        let mut versions: Vec<(Vec<u64>, String, PathBuf)> = Vec::new();
        for child in children.flatten() {
            let child_path = child.path();
            if !child_path.is_dir() || is_link_or_reparse_point(&child_path) {
                continue;
            }
            let name = child.file_name().to_string_lossy().to_string();
            if let Some(ver) = parse_squirrel_version(&name) {
                versions.push((ver, name, child_path));
            }
        }

        if versions.len() <= 1 {
            continue;
        }
        versions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let newest_version = versions[0].1.clone();

        for (_, ver_name, path) in versions.into_iter().skip(1) {
            let path_str = path.to_string_lossy().to_string();
            let path_prefix = format!("{}\\", path_str.to_ascii_lowercase().trim_end_matches('\\'));
            let in_use = running_exe_paths_lower
                .iter()
                .any(|exe| exe.starts_with(&path_prefix));
            let size_bytes = dir_size_no_links(&path);
            out.push(SquirrelOldVersion {
                app_name: app_name.clone(),
                version: ver_name,
                newest_version: newest_version.clone(),
                path: path_str,
                size_bytes,
                in_use,
            });
        }
    }

    out.sort_by_key(|v| std::cmp::Reverse(v.size_bytes));
    out
}

/// Safely moves validated older Squirrel `app-*` folders to the OS Recycle Bin.
pub fn clean_squirrel_old_versions(requested_paths: &[String]) -> SquirrelCleanResult {
    let current = scan_squirrel_old_versions();
    let eligible: HashSet<String> = current
        .iter()
        .filter(|v| !v.in_use)
        .map(|v| v.path.to_ascii_lowercase())
        .collect();
    let size_map: std::collections::HashMap<String, u64> = current
        .iter()
        .map(|v| (v.path.to_ascii_lowercase(), v.size_bytes))
        .collect();

    let mut res = SquirrelCleanResult::default();
    for raw in requested_paths {
        let lower = raw.to_ascii_lowercase();
        if !eligible.contains(&lower) {
            res.skipped_count += 1;
            continue;
        }
        let path = PathBuf::from(raw);
        if is_link_or_reparse_point(&path) {
            res.skipped_count += 1;
            continue;
        }
        match get_platform().trash_path(&path) {
            Ok(()) => {
                res.cleaned_count += 1;
                res.freed_bytes = res
                    .freed_bytes
                    .saturating_add(size_map.get(&lower).copied().unwrap_or(0));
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
    fn parses_squirrel_versions_and_keeps_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Discord");
        std::fs::create_dir_all(app.join("app-1.0.9100")).unwrap();
        std::fs::create_dir_all(app.join("app-1.0.9150")).unwrap();
        std::fs::create_dir_all(app.join("app-1.0.9200")).unwrap();
        std::fs::write(app.join("Update.exe"), b"stub").unwrap();
        std::fs::write(app.join("app-1.0.9100/old.bin"), vec![0u8; 4096]).unwrap();
        std::fs::write(app.join("app-1.0.9150/mid.bin"), vec![0u8; 8192]).unwrap();
        std::fs::write(app.join("app-1.0.9200/new.bin"), vec![0u8; 16384]).unwrap();

        // Non-squirrel folder (no Update.exe) must be ignored.
        let other = tmp.path().join("NotSquirrel");
        std::fs::create_dir_all(other.join("app-1.0.0")).unwrap();
        std::fs::create_dir_all(other.join("app-2.0.0")).unwrap();

        let running = HashSet::from([app
            .join("app-1.0.9150\\Discord.exe")
            .to_string_lossy()
            .to_ascii_lowercase()]);
        let found = scan_squirrel_old_versions_in(tmp.path(), &running);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|v| v.newest_version == "app-1.0.9200"));
        assert!(found
            .iter()
            .any(|v| v.version == "app-1.0.9150" && v.in_use));
        assert!(found
            .iter()
            .any(|v| v.version == "app-1.0.9100" && !v.in_use && v.size_bytes == 4096));
    }
}
