use super::clues::{
    is_empty_tree, is_generic_name, personal_content, relative_candidates, AppClues,
};
use super::models::{LeftoverCandidate, LeftoverConfidence, LeftoverKind};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub struct FilesystemLeftoverScanner;

impl FilesystemLeftoverScanner {
    /// Whitelist of system and core vendor directory names never to be considered as leftovers
    fn get_system_whitelist() -> HashSet<&'static str> {
        [
            "microsoft",
            "windows",
            "common files",
            "temp",
            "programs",
            "packages",
            "system",
            "system32",
            "syswow64",
            "google",
            "freemydisk",
            "nvidia",
            "intel",
            "amd",
            "git",
            "yarn",
            "npm",
            "pnpm",
            "cargo",
            "rust",
            "connecteddevicesplatform",
            "publishers",
            "virtualstore",
            "crashdumps",
            "history",
            "appdata",
            "temporary internet files",
            "application data",
            "usertiles",
            "cryptography",
            "identityhx",
            "comms",
            "assembly",
            "windowsapps",
            "d3dscache",
            "ms-playwright",
            "pip",
            "npm-cache",
            "node-gyp",
            "docker",
            "jetbrains",
            "mozilla",
            "steam",
            "unity",
            "unreal engine",
        ]
        .into_iter()
        .collect()
    }

    /// Gets standard search roots for application data remnants
    fn get_search_roots() -> Vec<(PathBuf, &'static str)> {
        let mut roots = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            roots.push((PathBuf::from(local), "AppData Local"));
        }
        if let Ok(roaming) = std::env::var("APPDATA") {
            roots.push((PathBuf::from(roaming), "AppData Roaming"));
        }
        if let Ok(progdata) = std::env::var("PROGRAMDATA") {
            roots.push((PathBuf::from(progdata), "ProgramData"));
        }
        roots
    }

    /// Recursively calculates directory size and item count without traversing symlink loops
    pub fn calculate_dir_metrics(path: &Path) -> (u64, u64) {
        let mut size = 0u64;
        let mut count = 0u64;

        for entry in WalkDir::new(path)
            .min_depth(1)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            count += 1;
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    size += meta.len();
                }
            }
        }

        (size, count)
    }

    /// Scans standard directories for orphaned application data not matching any active installed app
    pub fn scan_all(installed_names: &HashSet<String>) -> Vec<LeftoverCandidate> {
        let whitelist = Self::get_system_whitelist();
        // ProgramData holds shared machine state (package caches, SSH host keys, MSI
        // sources) that cannot be tied to an app by folder name, so it is skipped here.
        let roots: Vec<(PathBuf, &'static str)> = Self::get_search_roots()
            .into_iter()
            .filter(|(_, desc)| *desc != "ProgramData")
            .collect();
        let mut results = Vec::new();

        for (root, category_desc) in roots {
            if !root.exists() {
                continue;
            }

            let entries = match std::fs::read_dir(&root) {
                Ok(e) => e,
                Err(_) => continue,
            };

            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }

                let folder_name = entry.file_name().to_string_lossy().to_string();
                let lower_folder = folder_name.to_lowercase();

                if whitelist.contains(lower_folder.as_str()) {
                    continue;
                }

                // Match against installed apps
                let norm_folder = lower_folder.replace(['-', '_', ' ', '.'], "");
                let matches_installed = installed_names.iter().any(|app| {
                    let norm_app = app.replace(['-', '_', ' ', '.'], "");
                    if norm_folder.is_empty() || norm_app.is_empty() {
                        return false;
                    }
                    if norm_folder == norm_app {
                        return true;
                    }
                    if norm_folder.len() >= 4 && norm_app.contains(&norm_folder) {
                        return true;
                    }
                    if norm_app.len() >= 4 && norm_folder.contains(&norm_app) {
                        return true;
                    }
                    false
                });

                if !matches_installed {
                    let (size_bytes, item_count) = Self::calculate_dir_metrics(&path);
                    // Filter out trivial 0-byte directories; keep directories >= 512 KB
                    if size_bytes >= 512 * 1024 {
                        results.push(LeftoverCandidate {
                            id: format!("fs:{}", path.to_string_lossy()),
                            path_or_key: path.to_string_lossy().to_string(),
                            kind: LeftoverKind::Filesystem,
                            size_bytes,
                            item_count,
                            // No installed app matched this folder; it may still belong to a
                            // portable app, a game or a tool that never registered itself.
                            confidence: LeftoverConfidence::Low,
                            description: format!("{} Remnant ({})", category_desc, folder_name),
                        });
                    }
                }
            }
        }

        // Also scan orphaned versioned IDE directories (JetBrains, VS Code/Cursor/Windsurf)
        let local_root = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let roaming_root = std::env::var_os("APPDATA").map(PathBuf::from);
        results.extend(Self::scan_ide_orphans_in(
            installed_names,
            local_root.as_deref(),
            roaming_root.as_deref(),
        ));

        // Sort descending by size
        results.sort_by_key(|r| std::cmp::Reverse(r.size_bytes));
        results
    }

    /// Detects orphaned versioned IDE folders (e.g. old JetBrains IDE caches/configs left
    /// behind after upgrades or uninstalls, plus orphaned VS Code / Cursor / Windsurf data).
    pub fn scan_ide_orphans_in(
        installed_names: &HashSet<String>,
        local_app_data: Option<&Path>,
        roaming_app_data: Option<&Path>,
    ) -> Vec<LeftoverCandidate> {
        let mut results = Vec::new();
        let norm_installed: Vec<String> = installed_names
            .iter()
            .map(|s| s.to_lowercase().replace(['-', '_', ' ', '.'], ""))
            .collect();

        let is_installed = |tokens: &[&str]| -> bool {
            tokens
                .iter()
                .any(|tok| norm_installed.iter().any(|app| app.contains(tok)))
        };

        // 1. JetBrains versioned IDE caches & configs (%LOCALAPPDATA%\JetBrains\* and %APPDATA%\JetBrains\*)
        const JETBRAINS_PRODUCTS: &[(&str, &[&str])] = &[
            ("pycharm", &["pycharm"]),
            ("intellijidea", &["intellijidea", "intellij"]),
            ("webstorm", &["webstorm"]),
            ("clion", &["clion"]),
            ("goland", &["goland"]),
            ("rider", &["rider"]),
            ("rustrover", &["rustrover"]),
            ("datagrip", &["datagrip"]),
            ("phpstorm", &["phpstorm"]),
            ("rubymine", &["rubymine"]),
            ("androidstudio", &["androidstudio"]),
            ("fleet", &["fleet"]),
        ];

        for (base_opt, label) in [
            (local_app_data, "JetBrains Local Cache"),
            (roaming_app_data, "JetBrains Roaming Config"),
        ] {
            let Some(base) = base_opt else {
                continue;
            };
            let jb_dir = base.join("JetBrains");
            if !jb_dir.is_dir() || freemydisk_platform::is_link_or_reparse_point(&jb_dir) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&jb_dir) else {
                continue;
            };
            let mut by_product: std::collections::HashMap<&'static str, Vec<(String, PathBuf)>> =
                std::collections::HashMap::new();
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() || freemydisk_platform::is_link_or_reparse_point(&p) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_lowercase();
                for &(prod, _) in JETBRAINS_PRODUCTS {
                    if lower.starts_with(prod) && lower.len() > prod.len() {
                        by_product.entry(prod).or_default().push((name, p));
                        break;
                    }
                }
            }
            for (prod, mut versions) in by_product {
                let tokens = JETBRAINS_PRODUCTS
                    .iter()
                    .find(|(p, _)| *p == prod)
                    .map(|(_, t)| *t)
                    .unwrap_or(&[]);
                let parent_installed = is_installed(tokens);
                // Sort descending so newest version (e.g. PyCharm2025.2) comes first.
                versions.sort_by(|a, b| b.0.cmp(&a.0));
                let skip_count = if parent_installed { 1 } else { 0 };
                for (ver_name, path) in versions.into_iter().skip(skip_count) {
                    let (size_bytes, item_count) = Self::calculate_dir_metrics(&path);
                    if size_bytes >= 512 * 1024 {
                        let reason = if parent_installed {
                            format!("{} — superseded older IDE version ({})", label, ver_name)
                        } else {
                            format!("{} — orphaned IDE data ({})", label, ver_name)
                        };
                        results.push(LeftoverCandidate {
                            id: format!("fs:{}", path.to_string_lossy()),
                            path_or_key: path.to_string_lossy().to_string(),
                            kind: LeftoverKind::Filesystem,
                            size_bytes,
                            item_count,
                            confidence: LeftoverConfidence::Medium,
                            description: reason,
                        });
                    }
                }
            }
        }

        // 2. Orphaned Code/Cursor/Windsurf/VSCodium user-data folders when editor is not installed
        const EDITORS: &[(&str, &[&str])] = &[
            ("Cursor", &["cursor"]),
            ("Windsurf", &["windsurf"]),
            ("VSCodium", &["vscodium"]),
            (
                "Code - Insiders",
                &["visualstudiocodeinsiders", "codeinsiders"],
            ),
        ];
        if let Some(roaming) = roaming_app_data {
            for &(dir_name, tokens) in EDITORS {
                if is_installed(tokens) {
                    continue;
                }
                let p = roaming.join(dir_name);
                if p.is_dir() && !freemydisk_platform::is_link_or_reparse_point(&p) {
                    let (size_bytes, item_count) = Self::calculate_dir_metrics(&p);
                    if size_bytes >= 1024 * 1024 {
                        results.push(LeftoverCandidate {
                            id: format!("fs:{}", p.to_string_lossy()),
                            path_or_key: p.to_string_lossy().to_string(),
                            kind: LeftoverKind::Filesystem,
                            size_bytes,
                            item_count,
                            confidence: LeftoverConfidence::Low,
                            description: format!("Orphaned IDE profile data ({})", dir_name),
                        });
                    }
                }
            }
        }

        results
    }

    /// Targeted scan for residual files of a specific application that was recently uninstalled
    pub fn scan_for_app(clues: &AppClues) -> Vec<LeftoverCandidate> {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        Self::scan_for_app_in(clues, &Self::get_search_roots(), home.as_deref())
    }

    /// [`Self::scan_for_app`] with explicit data roots and home folder, for tests.
    pub fn scan_for_app_in(
        clues: &AppClues,
        roots: &[(PathBuf, &'static str)],
        home: Option<&Path>,
    ) -> Vec<LeftoverCandidate> {
        let app_name = clues.app_name.as_str();
        let mut results: Vec<LeftoverCandidate> = Vec::new();
        let app_clean = app_name.to_lowercase().replace(['-', '_', ' ', '.'], "");
        let push = |results: &mut Vec<LeftoverCandidate>,
                    path: &Path,
                    confidence: LeftoverConfidence,
                    description: String| {
            let key = path.to_string_lossy().to_string();
            if results
                .iter()
                .any(|r| r.path_or_key.eq_ignore_ascii_case(&key))
            {
                return;
            }
            let (size, count) = Self::calculate_dir_metrics(path);
            results.push(LeftoverCandidate {
                id: format!("fs:{}", key),
                path_or_key: key,
                kind: LeftoverKind::Filesystem,
                size_bytes: size,
                item_count: count,
                confidence,
                description,
            });
        };

        // 1. Check AppData and ProgramData roots
        for (root, desc) in roots {
            if !root.exists() {
                continue;
            }

            // Direct app folder
            let direct_folder = root.join(app_name);
            if direct_folder.is_dir() {
                push(
                    &mut results,
                    &direct_folder,
                    LeftoverConfidence::High,
                    format!("{} residual data", desc),
                );
            }

            // Publisher subfolder (e.g. %LOCALAPPDATA%\Publisher\App), with the
            // registered name and without its company suffix.
            for pub_name in clues
                .publisher
                .iter()
                .cloned()
                .chain(clues.vendor())
                .collect::<Vec<_>>()
            {
                let pub_folder = root.join(&pub_name).join(app_name);
                if pub_folder.is_dir() {
                    push(
                        &mut results,
                        &pub_folder,
                        LeftoverConfidence::High,
                        format!("{} publisher app data", desc),
                    );
                }
            }

            // Folders named after the install folder or its vendor and product
            // (%LOCALAPPDATA%\Microsoft\Office for C:\Program Files\Microsoft Office).
            for candidate in relative_candidates(clues) {
                let path = candidate
                    .segments
                    .iter()
                    .fold(root.clone(), |p, s| p.join(s));
                if !path.is_dir() {
                    continue;
                }
                match candidate.vendor.as_deref() {
                    // Other apps from this vendor may share the folder: offer it,
                    // but never pre-select it.
                    Some(vendor) if clues.vendor_still_installed(vendor) => push(
                        &mut results,
                        &path,
                        LeftoverConfidence::Medium,
                        format!(
                            "{} data in the {} folder; other {} apps are still installed, so check it is not theirs",
                            desc, vendor, vendor
                        ),
                    ),
                    _ => push(
                        &mut results,
                        &path,
                        LeftoverConfidence::High,
                        format!("{} data named after the install folder", desc),
                    ),
                }
            }

            // Scan child entries for partial matches
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_dir() {
                        continue;
                    }
                    let folder_name = entry.file_name().to_string_lossy().to_string();
                    let folder_clean = folder_name.to_lowercase().replace(['-', '_', ' ', '.'], "");
                    if folder_clean == app_clean
                        || (app_clean.len() >= 4 && folder_clean.contains(&app_clean))
                    {
                        push(
                            &mut results,
                            &path,
                            LeftoverConfidence::High,
                            format!("{} remnant directory", desc),
                        );
                    }
                }
            }
        }

        // 2. Check original install location if provided
        if let Some(loc) = clues.install_location.as_deref() {
            let loc_path = PathBuf::from(loc.trim().trim_matches('"'));
            if loc_path.is_dir() && Self::is_own_folder(&loc_path) {
                push(
                    &mut results,
                    &loc_path,
                    LeftoverConfidence::High,
                    "Residual install directory".to_string(),
                );
            }
        }

        // 3. Folders the uninstaller or the icon lived in, when nothing is left in them
        for folder in &clues.app_folders {
            if Self::is_own_folder(folder) && is_empty_tree(folder) {
                push(
                    &mut results,
                    folder,
                    LeftoverConfidence::High,
                    "Empty folder left by the uninstaller".to_string(),
                );
            }
        }

        // 4. Check %USERPROFILE%\.{app_name}
        if let Some(home) = home {
            let dot_folder = home.join(format!(".{}", app_name));
            if dot_folder.is_dir() {
                push(
                    &mut results,
                    &dot_folder,
                    LeftoverConfidence::Medium,
                    "User profile dot-configuration directory".to_string(),
                );
            }
        }

        Self::set_aside_personal_files(results)
    }

    /// True for a folder that can belong to one app: an absolute path at least
    /// two levels deep whose name is not a shared system folder.
    fn is_own_folder(path: &Path) -> bool {
        path.is_absolute()
            && path.components().count() >= 3
            && path
                .file_name()
                .map(|n| !is_generic_name(&n.to_string_lossy()))
                .unwrap_or(false)
            && !crate::cleanup::protected_paths::ProtectedPathRegistry::is_protected_lexical(path)
    }

    /// A folder that holds the user's own files (templates, recent files,
    /// unsaved documents) is never offered whole. Its other subfolders are
    /// offered one by one instead, and the personal ones stay out of the list.
    fn set_aside_personal_files(candidates: Vec<LeftoverCandidate>) -> Vec<LeftoverCandidate> {
        let mut out = Vec::new();
        for candidate in candidates {
            let path = PathBuf::from(&candidate.path_or_key);
            let Some(reason) = personal_content(&path) else {
                out.push(candidate);
                continue;
            };
            log::info!(
                "Leftover {} holds the user's own files ({}); offering its other subfolders only",
                candidate.path_or_key,
                reason
            );
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let child = entry.path();
                if !child.is_dir() || personal_content(&child).is_some() {
                    continue;
                }
                let key = child.to_string_lossy().to_string();
                if out
                    .iter()
                    .any(|r: &LeftoverCandidate| r.path_or_key.eq_ignore_ascii_case(&key))
                {
                    continue;
                }
                let (size, count) = Self::calculate_dir_metrics(&child);
                out.push(LeftoverCandidate {
                    id: format!("fs:{}", key),
                    path_or_key: key,
                    kind: LeftoverKind::Filesystem,
                    size_bytes: size,
                    item_count: count,
                    confidence: candidate.confidence,
                    description: format!(
                        "{} (part of a folder that also holds your own files, which are kept)",
                        candidate.description
                    ),
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod ide_orphan_tests {
    use super::*;

    #[test]
    fn detects_superseded_and_orphaned_jetbrains_ide_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("Local");
        let roaming = tmp.path().join("Roaming");
        let py_old = local.join("JetBrains/PyCharm2023.2");
        let py_new = local.join("JetBrains/PyCharm2025.1");
        std::fs::create_dir_all(&py_old).unwrap();
        std::fs::create_dir_all(&py_new).unwrap();
        std::fs::write(py_old.join("cache.bin"), vec![0u8; 700 * 1024]).unwrap();
        std::fs::write(py_new.join("cache.bin"), vec![0u8; 700 * 1024]).unwrap();
        let ws = local.join("JetBrains/WebStorm2024.1");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("index.bin"), vec![0u8; 600 * 1024]).unwrap();
        let tb = local.join("JetBrains/Toolbox");
        std::fs::create_dir_all(&tb).unwrap();
        std::fs::write(tb.join("data.bin"), vec![0u8; 900 * 1024]).unwrap();

        let installed = HashSet::from(["jetbrains pycharm 2025.1".to_string()]);
        let found = FilesystemLeftoverScanner::scan_ide_orphans_in(
            &installed,
            Some(&local),
            Some(&roaming),
        );
        let paths: Vec<String> = found.iter().map(|c| c.path_or_key.clone()).collect();
        assert!(paths.iter().any(|p| p.ends_with("PyCharm2023.2")));
        assert!(!paths.iter().any(|p| p.ends_with("PyCharm2025.1")));
        assert!(paths.iter().any(|p| p.ends_with("WebStorm2024.1")));
        assert!(!paths.iter().any(|p| p.ends_with("Toolbox")));
    }
}
