//! Disk Space Changes ("What Grew?") — persistent storage tree snapshots & diff engine.
//!
//! Inspired by MangoDisk Space Changes (GPL-3.0). Captures compact directory-level snapshots
//! from `StorageTreeNode` scans and computes exact growth/shrinkage deltas between any two
//! points in time so developers can immediately spot which agent, build, or cache grew.

use crate::storage::analyzer::StorageTreeNode;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_SNAPSHOTS_PER_ROOT: usize = 20;
const MAX_DIFF_ITEMS_PER_BUCKET: usize = 150;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDirEntry {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpaceSnapshot {
    pub id: String,
    pub root: String,
    pub captured_at_ms: u64,
    pub total_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub entries: Vec<SnapshotDirEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpaceSnapshotSummary {
    pub id: String,
    pub root: String,
    pub captured_at_ms: u64,
    pub total_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub entry_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpaceChangeStatus {
    Grown,
    New,
    Shrunk,
    Removed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpaceChangeItem {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub delta_bytes: i64,
    pub before_files: u64,
    pub after_files: u64,
    pub status: SpaceChangeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpaceDiffResult {
    pub before_id: String,
    pub after_id: String,
    pub root: String,
    pub before_at_ms: u64,
    pub after_at_ms: u64,
    pub before_total_bytes: u64,
    pub after_total_bytes: u64,
    pub total_delta_bytes: i64,
    pub grown_count: usize,
    pub new_count: usize,
    pub shrunk_count: usize,
    pub removed_count: usize,
    pub grown: Vec<SpaceChangeItem>,
    pub shrunk: Vec<SpaceChangeItem>,
}

fn default_snapshot_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("FreeMyDisk").join("space_snapshots")
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn normalize_root_key(root: &str) -> String {
    let trimmed = root.trim().replace('/', "\\");
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{}\\", trimmed.to_ascii_uppercase())
    } else if trimmed.len() == 3 && trimmed.ends_with(":\\") {
        trimmed.to_ascii_uppercase()
    } else {
        trimmed.trim_end_matches('\\').to_ascii_lowercase()
    }
}

fn is_valid_snapshot_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn root_slug(root: &str) -> String {
    let clean: String = root
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect();
    if clean.is_empty() {
        "root".to_string()
    } else {
        clean.to_ascii_lowercase()
    }
}

fn flatten_tree_dirs(node: &StorageTreeNode, depth: usize, out: &mut Vec<SnapshotDirEntry>) {
    if !node.is_dir {
        return;
    }
    if depth > 0 {
        out.push(SnapshotDirEntry {
            path: node.path.to_string_lossy().into_owned(),
            name: node.name.clone(),
            depth,
            size_bytes: node.size_bytes,
            file_count: node.file_count,
        });
    }
    for child in &node.children {
        if child.is_dir {
            flatten_tree_dirs(child, depth + 1, out);
        }
    }
}

fn snapshot_summary(s: &SpaceSnapshot) -> SpaceSnapshotSummary {
    SpaceSnapshotSummary {
        id: s.id.clone(),
        root: s.root.clone(),
        captured_at_ms: s.captured_at_ms,
        total_bytes: s.total_bytes,
        file_count: s.file_count,
        dir_count: s.dir_count,
        entry_count: s.entries.len(),
    }
}

pub fn save_snapshot_from_tree(tree: &StorageTreeNode) -> Result<SpaceSnapshotSummary, String> {
    save_snapshot_in_dir(&default_snapshot_dir(), tree)
}

pub fn save_snapshot_in_dir(
    dir: &Path,
    tree: &StorageTreeNode,
) -> Result<SpaceSnapshotSummary, String> {
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create snapshot dir: {e}"))?;

    let root_str = tree.path.to_string_lossy().into_owned();
    let captured_at_ms = now_unix_ms();
    let id = format!(
        "snap_{}_{}_{}",
        captured_at_ms,
        root_slug(&root_str),
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );

    let mut entries = Vec::new();
    flatten_tree_dirs(tree, 0, &mut entries);

    let snapshot = SpaceSnapshot {
        id: id.clone(),
        root: root_str.clone(),
        captured_at_ms,
        total_bytes: tree.size_bytes,
        file_count: tree.file_count,
        dir_count: tree.dir_count,
        entries,
    };

    let json = serde_json::to_vec(&snapshot)
        .map_err(|e| format!("Failed to serialize space snapshot: {e}"))?;
    let target = dir.join(format!("{id}.json"));
    let tmp = dir.join(format!("{id}.json.tmp"));
    fs::write(&tmp, &json).map_err(|e| format!("Failed to write temporary snapshot: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| format!("Failed to commit space snapshot: {e}"))?;

    prune_old_snapshots_for_root(dir, &root_str);
    Ok(snapshot_summary(&snapshot))
}

fn prune_old_snapshots_for_root(dir: &Path, root: &str) {
    let target_key = normalize_root_key(root);
    let mut matching: Vec<SpaceSnapshotSummary> = list_snapshots_in_dir(dir, None)
        .into_iter()
        .filter(|s| normalize_root_key(&s.root) == target_key)
        .collect();
    if matching.len() <= MAX_SNAPSHOTS_PER_ROOT {
        return;
    }
    matching.sort_by_key(|s| std::cmp::Reverse(s.captured_at_ms));
    for old in matching.into_iter().skip(MAX_SNAPSHOTS_PER_ROOT) {
        let old_path = dir.join(format!("{}.json", old.id));
        if let Err(err) = fs::remove_file(&old_path) {
            log::debug!("Failed to prune old space snapshot {:?}: {}", old_path, err);
        }
    }
}

pub fn list_snapshots(root_filter: Option<&str>) -> Vec<SpaceSnapshotSummary> {
    list_snapshots_in_dir(&default_snapshot_dir(), root_filter)
}

pub fn list_snapshots_in_dir(dir: &Path, root_filter: Option<&str>) -> Vec<SpaceSnapshotSummary> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let filter_key = root_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_root_key);

    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(snap) = serde_json::from_slice::<SpaceSnapshot>(&bytes) else {
            continue;
        };
        if let Some(ref fk) = filter_key {
            if normalize_root_key(&snap.root) != *fk {
                continue;
            }
        }
        out.push(snapshot_summary(&snap));
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.captured_at_ms));
    out
}

pub fn delete_snapshot(id: &str) -> Result<bool, String> {
    delete_snapshot_in_dir(&default_snapshot_dir(), id)
}

pub fn delete_snapshot_in_dir(dir: &Path, id: &str) -> Result<bool, String> {
    if !is_valid_snapshot_id(id) {
        return Err("Invalid snapshot identifier".to_string());
    }
    let path = dir.join(format!("{id}.json"));
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(&path).map_err(|e| format!("Failed to delete snapshot: {e}"))?;
    Ok(true)
}

pub fn compare_snapshots(before_id: &str, after_id: &str) -> Result<SpaceDiffResult, String> {
    compare_snapshots_in_dir(&default_snapshot_dir(), before_id, after_id)
}

pub fn compare_snapshots_in_dir(
    dir: &Path,
    before_id: &str,
    after_id: &str,
) -> Result<SpaceDiffResult, String> {
    let before = load_snapshot(dir, before_id)?;
    let after = load_snapshot(dir, after_id)?;
    Ok(diff_snapshots(&before, &after))
}

fn load_snapshot(dir: &Path, id: &str) -> Result<SpaceSnapshot, String> {
    if !is_valid_snapshot_id(id) {
        return Err(format!("Invalid snapshot id: {id}"));
    }
    let path = dir.join(format!("{id}.json"));
    let bytes = fs::read(&path).map_err(|e| format!("Snapshot '{id}' could not be read: {e}"))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("Snapshot '{id}' is corrupted or invalid JSON: {e}"))
}

pub fn diff_snapshots(before: &SpaceSnapshot, after: &SpaceSnapshot) -> SpaceDiffResult {
    let mut before_map: HashMap<String, &SnapshotDirEntry> =
        HashMap::with_capacity(before.entries.len());
    for entry in &before.entries {
        before_map.insert(entry.path.to_ascii_lowercase(), entry);
    }

    let mut after_map: HashMap<String, &SnapshotDirEntry> =
        HashMap::with_capacity(after.entries.len());
    for entry in &after.entries {
        after_map.insert(entry.path.to_ascii_lowercase(), entry);
    }

    let mut all_keys: HashSet<String> = HashSet::with_capacity(before_map.len() + after_map.len());
    all_keys.extend(before_map.keys().cloned());
    all_keys.extend(after_map.keys().cloned());

    let mut grown = Vec::new();
    let mut shrunk = Vec::new();
    let mut grown_count = 0usize;
    let mut new_count = 0usize;
    let mut shrunk_count = 0usize;
    let mut removed_count = 0usize;

    for key in all_keys {
        match (before_map.get(&key), after_map.get(&key)) {
            (Some(b), Some(a)) => {
                if a.size_bytes == b.size_bytes {
                    continue;
                }
                let delta = (a.size_bytes as i128 - b.size_bytes as i128)
                    .clamp(i64::MIN as i128, i64::MAX as i128) as i64;
                if delta > 0 {
                    grown_count += 1;
                    grown.push(SpaceChangeItem {
                        path: a.path.clone(),
                        name: a.name.clone(),
                        depth: a.depth,
                        before_bytes: b.size_bytes,
                        after_bytes: a.size_bytes,
                        delta_bytes: delta,
                        before_files: b.file_count,
                        after_files: a.file_count,
                        status: SpaceChangeStatus::Grown,
                    });
                } else {
                    shrunk_count += 1;
                    shrunk.push(SpaceChangeItem {
                        path: a.path.clone(),
                        name: a.name.clone(),
                        depth: a.depth,
                        before_bytes: b.size_bytes,
                        after_bytes: a.size_bytes,
                        delta_bytes: delta,
                        before_files: b.file_count,
                        after_files: a.file_count,
                        status: SpaceChangeStatus::Shrunk,
                    });
                }
            }
            (None, Some(a)) => {
                if a.size_bytes == 0 {
                    continue;
                }
                new_count += 1;
                grown.push(SpaceChangeItem {
                    path: a.path.clone(),
                    name: a.name.clone(),
                    depth: a.depth,
                    before_bytes: 0,
                    after_bytes: a.size_bytes,
                    delta_bytes: i64::try_from(a.size_bytes).unwrap_or(i64::MAX),
                    before_files: 0,
                    after_files: a.file_count,
                    status: SpaceChangeStatus::New,
                });
            }
            (Some(b), None) => {
                if b.size_bytes == 0 {
                    continue;
                }
                removed_count += 1;
                shrunk.push(SpaceChangeItem {
                    path: b.path.clone(),
                    name: b.name.clone(),
                    depth: b.depth,
                    before_bytes: b.size_bytes,
                    after_bytes: 0,
                    delta_bytes: -(i64::try_from(b.size_bytes).unwrap_or(i64::MAX)),
                    before_files: b.file_count,
                    after_files: 0,
                    status: SpaceChangeStatus::Removed,
                });
            }
            (None, None) => {}
        }
    }

    grown.sort_by_key(|item| std::cmp::Reverse(item.delta_bytes));
    grown.truncate(MAX_DIFF_ITEMS_PER_BUCKET);

    shrunk.sort_by_key(|item| item.delta_bytes);
    shrunk.truncate(MAX_DIFF_ITEMS_PER_BUCKET);

    let total_delta_bytes = (after.total_bytes as i128 - before.total_bytes as i128)
        .clamp(i64::MIN as i128, i64::MAX as i128) as i64;

    SpaceDiffResult {
        before_id: before.id.clone(),
        after_id: after.id.clone(),
        root: after.root.clone(),
        before_at_ms: before.captured_at_ms,
        after_at_ms: after.captured_at_ms,
        before_total_bytes: before.total_bytes,
        after_total_bytes: after.total_bytes,
        total_delta_bytes,
        grown_count,
        new_count,
        shrunk_count,
        removed_count,
        grown,
        shrunk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_node(
        path: &str,
        name: &str,
        size: u64,
        files: u64,
        children: Vec<StorageTreeNode>,
    ) -> StorageTreeNode {
        StorageTreeNode {
            path: PathBuf::from(path),
            name: name.to_string(),
            size_bytes: size,
            file_count: files,
            dir_count: children.len() as u64,
            is_dir: true,
            is_system_protected: false,
            children,
        }
    }

    #[test]
    fn save_list_diff_and_delete_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let tree_before = sample_node(
            r"D:\",
            r"D:\",
            1500,
            15,
            vec![
                sample_node(r"D:\uch-wt", "uch-wt", 1000, 10, vec![]),
                sample_node(r"D:\old-cache", "old-cache", 500, 5, vec![]),
            ],
        );
        let s1 = save_snapshot_in_dir(tmp.path(), &tree_before).unwrap();

        let tree_after = sample_node(
            r"D:\",
            r"D:\",
            4200,
            40,
            vec![
                sample_node(r"D:\uch-wt", "uch-wt", 3000, 30, vec![]),
                sample_node(r"D:\new-build", "new-build", 1200, 10, vec![]),
            ],
        );
        let s2 = save_snapshot_in_dir(tmp.path(), &tree_after).unwrap();

        let listed = list_snapshots_in_dir(tmp.path(), Some("D:"));
        assert_eq!(listed.len(), 2);

        let diff = compare_snapshots_in_dir(tmp.path(), &s1.id, &s2.id).unwrap();
        assert_eq!(diff.total_delta_bytes, 2700);
        assert_eq!(diff.grown_count, 1);
        assert_eq!(diff.new_count, 1);
        assert_eq!(diff.removed_count, 1);
        assert_eq!(diff.grown[0].name, "uch-wt");
        assert_eq!(diff.grown[0].delta_bytes, 2000);
        assert_eq!(diff.grown[1].status, SpaceChangeStatus::New);
        assert_eq!(diff.shrunk[0].name, "old-cache");
        assert_eq!(diff.shrunk[0].status, SpaceChangeStatus::Removed);

        assert!(delete_snapshot_in_dir(tmp.path(), "../evil").is_err());
        assert!(delete_snapshot_in_dir(tmp.path(), &s1.id).unwrap());
        assert_eq!(list_snapshots_in_dir(tmp.path(), Some("D:")).len(), 1);
    }
}
