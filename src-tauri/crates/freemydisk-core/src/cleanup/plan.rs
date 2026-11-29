use crate::cleanup::rule_engine::RuleScanCandidate;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupPlanItem {
    pub original_path: PathBuf,
    pub canonical_path: PathBuf,
    pub size_bytes: u64,
    pub is_dir: bool,
    pub matched_rules: Vec<String>,
    pub default_action: String,
    pub verified_rebuildable: bool,
    pub protect_subpaths: Vec<String>,
    pub risk: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupPlan {
    pub items: Vec<CleanupPlanItem>,
    pub total_reclaimable_bytes: u64,
    pub total_items: usize,
}

impl CleanupPlan {
    /// Creates a deduplicated cleanup plan from raw rule scan candidates.
    /// Deduplicates by canonical absolute path to guarantee zero double-counting
    /// and zero redundant deletion attempts.
    pub fn from_candidates(candidates: Vec<RuleScanCandidate>) -> Self {
        let mut map: HashMap<PathBuf, CleanupPlanItem> = HashMap::new();

        for candidate in candidates {
            let canon = dunce::canonicalize(&candidate.path)
                .unwrap_or_else(|_| dunce::simplified(&candidate.path).to_path_buf());

            if let Some(existing) = map.get_mut(&canon) {
                // Path matched by multiple rules! Merge with strictest safety attributes
                if !existing.matched_rules.contains(&candidate.rule_id) {
                    existing.matched_rules.push(candidate.rule_id);
                }

                // Strictest action: If ANY rule specifies trash, enforce trash
                if candidate.default_action == "trash" {
                    existing.default_action = "trash".to_string();
                }

                // Strictest rebuildable: Must be true in ALL rules to stay true
                if !candidate.verified_rebuildable {
                    existing.verified_rebuildable = false;
                }

                // Strictest risk: escalate if needed
                if candidate.risk == "dangerous" || existing.risk == "dangerous" {
                    existing.risk = "dangerous".to_string();
                } else if candidate.risk == "caution" || existing.risk == "caution" {
                    existing.risk = "caution".to_string();
                }

                // Union of protected subpaths
                for pat in candidate.protect_subpaths {
                    if !existing.protect_subpaths.contains(&pat) {
                        existing.protect_subpaths.push(pat);
                    }
                }
            } else {
                map.insert(
                    canon.clone(),
                    CleanupPlanItem {
                        original_path: candidate.path,
                        canonical_path: canon,
                        size_bytes: candidate.size_bytes,
                        is_dir: candidate.is_dir,
                        matched_rules: vec![candidate.rule_id],
                        default_action: candidate.default_action,
                        verified_rebuildable: candidate.verified_rebuildable,
                        protect_subpaths: candidate.protect_subpaths,
                        risk: candidate.risk,
                    },
                );
            }
        }

        let mut items: Vec<CleanupPlanItem> = map.into_values().collect();
        // Stable sort by canonical path for deterministic plan execution
        items.sort_by(|a, b| a.canonical_path.cmp(&b.canonical_path));

        // Items inside a folder that is also in the plan are counted once, with
        // that folder.
        let total_reclaimable_bytes = nested_free_total(
            items
                .iter()
                .map(|i| (i.canonical_path.as_path(), i.size_bytes)),
        )
        .0;
        let total_items = items.len();

        Self {
            items,
            total_reclaimable_bytes,
            total_items,
        }
    }
}

/// Case-insensitive, separator-neutral key for one spelling of a path.
fn path_key(path: &Path) -> String {
    dunce::simplified(path)
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// Bytes and item count of `items` with every path counted once: an exact repeat
/// is skipped, and so is an item inside a folder that is itself in the list.
/// Several rules can match the same cache folder, or one rule can match a folder
/// that another rule matches inside, so summing per-rule totals double-counts.
pub fn nested_free_total<'a, I>(items: I) -> (u64, usize)
where
    I: IntoIterator<Item = (&'a Path, u64)>,
{
    let mut entries: Vec<(String, u64)> = items
        .into_iter()
        .map(|(path, size)| (path_key(path), size))
        .collect();
    // Shorter keys first, so every folder is recorded before anything inside it.
    entries.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut kept: HashSet<String> = HashSet::new();
    let (mut bytes, mut count) = (0u64, 0usize);
    for (key, size) in entries {
        if kept.contains(&key) {
            continue;
        }
        let inside_kept = key
            .match_indices('\\')
            .any(|(idx, _)| kept.contains(&key[..idx]));
        if inside_kept {
            continue;
        }
        kept.insert(key);
        bytes = bytes.saturating_add(size);
        count += 1;
    }
    (bytes, count)
}

/// [`nested_free_total`] over rule scan candidates.
pub fn deduped_candidate_total(candidates: &[RuleScanCandidate]) -> (u64, usize) {
    nested_free_total(candidates.iter().map(|c| (c.path.as_path(), c.size_bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_and_nested_paths_are_counted_once() {
        let items = [
            (Path::new(r"C:\u\Local\Temp\chocolatey"), 100u64),
            (Path::new(r"C:\u\Local\Temp\chocolatey\pkg.nupkg"), 60),
            (Path::new(r"c:/u/local/temp/CHOCOLATEY/"), 100),
            (Path::new(r"C:\u\Local\D3DSCache\a"), 10),
            (Path::new(r"C:\u\Local\D3DSCache\a"), 10),
            (Path::new(r"C:\u\Local\Temp\chocolatey extra"), 5),
        ];
        assert_eq!(nested_free_total(items), (115, 3));
    }

    #[test]
    fn plan_total_does_not_count_items_inside_planned_folders() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Temp").join("chocolatey");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("pkg.nupkg");
        std::fs::write(&file, b"x").unwrap();
        let cand = |path: &Path, size: u64, rule: &str| RuleScanCandidate {
            path: path.to_path_buf(),
            size_bytes: size,
            is_dir: path.is_dir(),
            rule_id: rule.to_string(),
            rule_name: rule.to_string(),
            category: "system".to_string(),
            risk: "safe".to_string(),
            verified_rebuildable: true,
            default_action: "trash".to_string(),
            protect_subpaths: Vec::new(),
        };
        let plan = CleanupPlan::from_candidates(vec![
            cand(&folder, 500, "temp"),
            cand(&file, 500, "chocolatey"),
        ]);
        assert_eq!(plan.total_reclaimable_bytes, 500);
    }
}
