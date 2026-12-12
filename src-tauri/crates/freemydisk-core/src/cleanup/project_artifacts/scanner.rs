use super::crawler::{ProjectCrawlProgress, ProjectCrawler};
use super::models::ProjectArtifactScanResult;
use crate::shared::errors::CoreError;
use crate::shared::progress::CancellationToken;
use std::path::PathBuf;
use std::time::Instant;

pub struct ProjectArtifactScanner;

impl ProjectArtifactScanner {
    pub fn scan(
        roots: &[PathBuf],
        min_artifact_size: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<ProjectArtifactScanResult, CoreError> {
        Self::scan_with_progress(roots, min_artifact_size, cancel, |_| {})
    }

    pub fn scan_with_progress<F>(
        roots: &[PathBuf],
        min_artifact_size: Option<u64>,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<ProjectArtifactScanResult, CoreError>
    where
        F: FnMut(ProjectCrawlProgress),
    {
        let start = Instant::now();
        let min_size = min_artifact_size.unwrap_or(1024 * 1024); // Default 1 MB threshold

        let effective_roots = if roots.is_empty() {
            Self::default_dev_roots()
        } else {
            roots.to_vec()
        };

        let mut projects =
            ProjectCrawler::crawl_with_progress(&effective_roots, min_size, cancel, on_progress)?;

        // Sort projects by total reclaimable size descending
        projects.sort_by_key(|p| std::cmp::Reverse(p.total_reclaimable_bytes));

        let total_projects = projects.len();
        let total_artifacts = projects.iter().map(|p| p.artifacts.len()).sum();
        let total_reclaimable_bytes = projects.iter().map(|p| p.total_reclaimable_bytes).sum();
        let scan_duration_ms = start.elapsed().as_millis() as u64;

        Ok(ProjectArtifactScanResult {
            total_projects,
            total_artifacts,
            total_reclaimable_bytes,
            projects,
            scan_duration_ms,
        })
    }

    /// Resolves common developer folders and user drives when no custom roots are supplied.
    pub fn default_dev_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();

        if let Ok(user_profile) = std::env::var("USERPROFILE") {
            let user_path = PathBuf::from(&user_profile);
            let candidates = [
                user_path.join("Projects"),
                user_path.join("source").join("repos"),
                user_path.join("dev"),
                user_path.join("code"),
                user_path.join("workspace"),
                user_path.join("git"),
                user_path.join("Documents"),
                user_path.join("Desktop"),
            ];

            for cand in candidates {
                if cand.exists() {
                    roots.push(cand);
                }
            }
        }

        // On Windows, include local fixed secondary drives (D:\, E:\, etc.)
        // without blocking on removable, optical, or disconnected network drives.
        for letter in b'D'..=b'Z' {
            let drive_path = format!("{}:\\", letter as char);
            let pb = PathBuf::from(&drive_path);
            #[cfg(target_os = "windows")]
            {
                let wide: Vec<u16> = drive_path.encode_utf16().chain(Some(0)).collect();
                // SAFETY: `wide` is a NUL-terminated UTF-16 drive root string.
                let kind = unsafe {
                    windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr())
                };
                if kind == 3 && pb.exists() {
                    roots.push(pb);
                }
            }
            #[cfg(not(target_os = "windows"))]
            if pb.exists() {
                roots.push(pb);
            }
        }

        if roots.is_empty() {
            if let Ok(user_profile) = std::env::var("USERPROFILE") {
                roots.push(PathBuf::from(user_profile));
            } else {
                roots.push(PathBuf::from("C:\\"));
            }
        }

        roots
    }

    /// Trashes or safely disposes of the requested artifact paths.
    pub fn clean_artifacts(
        artifact_paths: &[PathBuf],
        platform: &dyn freemydisk_platform::traits::PlatformFilesystem,
        journal: &crate::filesystem::journal::CrashRecoveryJournal,
        lock_dir: &std::path::Path,
        cancel: &CancellationToken,
    ) -> Result<crate::cleanup::disposal::DisposalSummary, CoreError> {
        let mut items = Vec::new();
        for path in artifact_paths {
            if !path.exists()
                || crate::cleanup::protected_paths::ProtectedPathRegistry::is_protected(path)
            {
                continue;
            }
            let is_dir = path.is_dir();
            // Measured, so the result reports what actually went to the Recycle Bin.
            let size = crate::cleanup::disposal::measure_size(path);
            let canon =
                dunce::canonicalize(path).unwrap_or_else(|_| dunce::simplified(path).to_path_buf());
            items.push(crate::cleanup::plan::CleanupPlanItem {
                original_path: path.clone(),
                canonical_path: canon,
                size_bytes: size,
                is_dir,
                matched_rules: vec!["project_artifacts".to_string()],
                default_action: "trash".to_string(),
                verified_rebuildable: true,
                protect_subpaths: Vec::new(),
                risk: "safe".to_string(),
            });
        }

        crate::cleanup::disposal::DisposalEngine::execute_plan(
            &items, platform, journal, lock_dir,
            true, // Always route through OS Recycle Bin for safety
            cancel,
        )
    }
}
