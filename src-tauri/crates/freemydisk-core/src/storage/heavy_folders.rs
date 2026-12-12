use crate::shared::errors::CoreError;
use crate::shared::progress::CancellationToken;
use crate::storage::analyzer::{StorageAnalyzer, StorageScanProgress, StorageTreeNode};
use freemydisk_platform::get_platform;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeavyFolderNode {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub is_system_protected: bool,
    pub children: Vec<HeavyFolderNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeavyFoldersScanResult {
    pub root: PathBuf,
    pub min_size_bytes: u64,
    pub total_scanned_bytes: u64,
    pub total_scanned_files: u64,
    pub heavy_folders: Vec<HeavyFolderNode>,
}

pub struct HeavyFoldersScanner;

fn extract_heavy_children(node: StorageTreeNode, min_size_bytes: u64) -> Vec<HeavyFolderNode> {
    let mut heavy = Vec::new();
    for child in node.children {
        if !child.is_dir || child.size_bytes < min_size_bytes {
            continue;
        }
        let path = child.path.clone();
        let name = child.name.clone();
        let size_bytes = child.size_bytes;
        let file_count = child.file_count;
        let folder_count = child.dir_count;
        let is_system_protected = child.is_system_protected;
        let sub_children = extract_heavy_children(child, min_size_bytes);
        heavy.push(HeavyFolderNode {
            path,
            name,
            size_bytes,
            file_count,
            folder_count,
            is_system_protected,
            children: sub_children,
        });
    }
    heavy.sort_by_key(|f| std::cmp::Reverse(f.size_bytes));
    heavy
}

impl HeavyFoldersScanner {
    pub fn scan_heavy_folders(
        root: &Path,
        min_size_bytes: u64,
        max_depth: usize,
        cancel: &CancellationToken,
    ) -> Result<HeavyFoldersScanResult, CoreError> {
        Self::scan_heavy_folders_streaming(root, min_size_bytes, max_depth, cancel, |_| {})
    }

    pub fn scan_heavy_folders_with_progress<F>(
        root: &Path,
        min_size_bytes: u64,
        max_depth: usize,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<HeavyFoldersScanResult, CoreError>
    where
        F: FnMut(&Path, u64, u64) + Send,
    {
        let cb = Mutex::new(on_progress);
        Self::scan_heavy_folders_streaming(root, min_size_bytes, max_depth, cancel, |p| {
            if let Ok(mut f) = cb.lock() {
                f(&p.current_path, p.items_scanned, p.bytes_found);
            }
        })
    }

    /// Parallel bounded-RAM heavy-folder scan backed by `StorageAnalyzer`.
    pub fn scan_heavy_folders_streaming<F>(
        root: &Path,
        min_size_bytes: u64,
        max_depth: usize,
        cancel: &CancellationToken,
        on_progress: F,
    ) -> Result<HeavyFoldersScanResult, CoreError>
    where
        F: Fn(StorageScanProgress) + Sync,
    {
        let platform = get_platform();
        let tree = StorageAnalyzer::scan_directory_with_progress(
            root,
            max_depth,
            &platform,
            cancel,
            on_progress,
        )?;

        let total_scanned_bytes = tree.size_bytes;
        let total_scanned_files = tree.file_count;
        let heavy_folders = extract_heavy_children(tree, min_size_bytes);

        Ok(HeavyFoldersScanResult {
            root: root.to_path_buf(),
            min_size_bytes,
            total_scanned_bytes,
            total_scanned_files,
            heavy_folders,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn scans_heavy_folders_parallel_and_filters_by_threshold() {
        let tmp = tempfile::tempdir().unwrap();
        let big = tmp.path().join("big_dir");
        let small = tmp.path().join("small_dir");
        fs::create_dir_all(&big).unwrap();
        fs::create_dir_all(&small).unwrap();
        fs::write(big.join("data.bin"), vec![1u8; 8192]).unwrap();
        fs::write(small.join("tiny.bin"), vec![2u8; 256]).unwrap();

        let cancel = CancellationToken::new();
        let res = HeavyFoldersScanner::scan_heavy_folders(tmp.path(), 4096, 4, &cancel).unwrap();
        assert_eq!(res.heavy_folders.len(), 1);
        assert_eq!(res.heavy_folders[0].name, "big_dir");
        assert!(res.heavy_folders[0].size_bytes >= 8192);
        assert!(res.total_scanned_bytes >= 8192 + 256);
    }
}
