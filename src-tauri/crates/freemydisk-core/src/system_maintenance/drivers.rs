//! Superseded Windows DriverStore package scanner & safe pruner (`pnputil`).
//!
//! Parser design adapted from `TriptoAfsin/dev-cleaner` (MIT License) for FreeMyDisk.
//! Safety invariants:
//! - Locale-independent parsing of `pnputil /enum-drivers` (works on Russian, English,
//!   and any other Windows display language).
//! - Always keeps the newest version of every `(original_inf, provider, class)` group.
//! - Cross-checks `pnputil /enum-devices /connected` to protect any `oemNN.inf` bound
//!   to an active connected device.
//! - Deletes strictly via `pnputil /delete-driver <oemNN.inf>` — NEVER `/force`, so
//!   Windows itself refuses removal if any device still depends on the package.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverPackage {
    /// Published INF name (`oemNN.inf`), the argument accepted by `pnputil /delete-driver`.
    pub published: String,
    pub version: String,
    pub date: String,
    pub size_bytes: u64,
    /// True when this is the newest version in its group (never eligible for deletion).
    pub keep: bool,
    /// True when bound to a currently connected device via `pnputil /enum-devices /connected`.
    pub in_use: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverGroup {
    pub key: String,
    pub original: String,
    pub provider: String,
    pub class: String,
    /// Newest first.
    pub versions: Vec<DriverPackage>,
    /// Bytes reclaimable by deleting strictly older, inactive packages.
    pub reclaimable_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DriverScanReport {
    pub supported: bool,
    pub groups: Vec<DriverGroup>,
    pub total_superseded_count: usize,
    pub total_reclaimable_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DriverPruneResult {
    pub removed: Vec<String>,
    pub refused: Vec<String>,
    pub freed_bytes: u64,
    pub needs_elevation: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPnpEntry {
    pub published: String,
    pub original: String,
    pub provider: String,
    pub class: String,
    pub version: String,
    pub date: String,
}

/// Validates a published OEM INF identifier (`oem<digits>.inf`).
pub fn is_valid_oem_inf(v: &str) -> bool {
    let l = v.trim().to_ascii_lowercase();
    l.starts_with("oem")
        && l.ends_with(".inf")
        && l.len() > 7
        && l[3..l.len() - 4].chars().all(|c| c.is_ascii_digit())
}

/// Parses `"04/20/2022 22.20.0.0"` or `"20.04.2022 22.20.0.0"` into `(date, version)`.
fn split_date_version(v: &str) -> Option<(String, String)> {
    let mut parts = v.split_whitespace();
    let date = parts.next()?;
    let ver = parts.next()?;
    let date_ok = date.chars().filter(|c| c.is_ascii_digit()).count() >= 6
        && date.chars().any(|c| !c.is_ascii_digit());
    let ver_ok = ver.contains('.') && ver.chars().all(|c| c.is_ascii_digit() || c == '.');
    (date_ok && ver_ok).then(|| (date.to_string(), ver.to_string()))
}

/// Locale-independent parser for `pnputil /enum-drivers`.
/// Does not rely on English field labels (works on any Windows display language).
pub fn parse_pnputil_drivers(text: &str) -> Vec<RawPnpEntry> {
    let mut out = Vec::new();
    let normalized = text.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let values: Vec<&str> = block
            .lines()
            .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim()))
            .filter(|v| !v.is_empty())
            .collect();
        let Some(pi) = values.iter().position(|v| is_valid_oem_inf(v)) else {
            continue;
        };
        let rest = &values[pi + 1..];
        let Some(oi) = rest
            .iter()
            .position(|v| v.to_ascii_lowercase().ends_with(".inf"))
        else {
            continue;
        };
        let Some((date, version)) = values.iter().find_map(|v| split_date_version(v)) else {
            continue;
        };
        let after = &rest[oi + 1..];
        out.push(RawPnpEntry {
            published: values[pi].to_ascii_lowercase(),
            original: rest[oi].to_ascii_lowercase(),
            provider: after.first().map(|s| (*s).to_string()).unwrap_or_default(),
            class: after.get(1).map(|s| (*s).to_string()).unwrap_or_default(),
            version,
            date,
        });
    }
    out
}

/// Extracts all `oemNN.inf` names referenced by `pnputil /enum-devices /connected`.
pub fn parse_connected_driver_infs(text: &str) -> HashSet<String> {
    let mut active = HashSet::new();
    for line in text.lines() {
        if let Some((_, val)) = line.split_once(':') {
            let trimmed = val.trim();
            if is_valid_oem_inf(trimmed) {
                active.insert(trimmed.to_ascii_lowercase());
            }
        }
    }
    active
}

/// Extracts `DriverVer = 12/26/2024,1.0.0.3` from an INF file body.
pub fn parse_inf_driver_ver(text: &str) -> Option<(String, String)> {
    for line in text.lines() {
        let l = line.trim();
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        if !k.trim().eq_ignore_ascii_case("DriverVer") {
            continue;
        }
        let v = v.split(';').next().unwrap_or("").trim();
        let (d, ver) = v.split_once(',')?;
        return Some((d.trim().to_string(), ver.trim().to_string()));
    }
    None
}

/// Sort key: dotted numeric version, then date (`mm/dd/yyyy`, `dd.mm.yyyy`, or `yyyy-mm-dd`).
pub fn version_sort_key(version: &str, date: &str) -> (Vec<u64>, u64) {
    let v: Vec<u64> = version
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect();
    let nums: Vec<u64> = date
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    let d = match nums.as_slice() {
        [a, b, y] if *y > 999 => {
            let (m, day) = if *a > 12 { (*b, *a) } else { (*a, *b) };
            y * 10_000 + m * 100 + day
        }
        [y, m, day] if *y > 999 => y * 10_000 + m * 100 + day,
        _ => 0,
    };
    (v, d)
}

/// Pure grouping & classification logic (unit-testable without running `pnputil`).
pub fn build_driver_groups(
    entries: &[RawPnpEntry],
    active_infs: &HashSet<String>,
    sizes: &HashMap<String, u64>,
) -> Vec<DriverGroup> {
    let mut groups: HashMap<String, DriverGroup> = HashMap::new();
    for e in entries {
        let key = format!(
            "{}|{}|{}",
            e.original,
            e.provider.to_ascii_lowercase(),
            e.class.to_ascii_lowercase()
        );
        let group = groups.entry(key.clone()).or_insert_with(|| DriverGroup {
            key,
            original: e.original.clone(),
            provider: e.provider.clone(),
            class: e.class.clone(),
            versions: Vec::new(),
            reclaimable_bytes: 0,
        });
        let in_use = active_infs.contains(&e.published);
        group.versions.push(DriverPackage {
            published: e.published.clone(),
            version: e.version.clone(),
            date: e.date.clone(),
            size_bytes: sizes.get(&e.published).copied().unwrap_or(0),
            keep: false,
            in_use,
        });
    }

    let mut out: Vec<DriverGroup> = groups
        .into_values()
        .filter(|g| g.versions.len() > 1)
        .map(|mut g| {
            g.versions
                .sort_by_key(|v| std::cmp::Reverse(version_sort_key(&v.version, &v.date)));
            if let Some(newest) = g.versions.first_mut() {
                newest.keep = true;
            }
            g.reclaimable_bytes = g
                .versions
                .iter()
                .filter(|v| !v.keep && !v.in_use)
                .map(|v| v.size_bytes)
                .sum();
            g
        })
        .filter(|g| g.versions.iter().any(|v| !v.keep && !v.in_use))
        .collect();

    out.sort_by(|a, b| {
        b.reclaimable_bytes
            .cmp(&a.reclaimable_bytes)
            .then_with(|| a.original.cmp(&b.original))
    });
    out
}

#[cfg(target_os = "windows")]
fn decode_windows_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(target_os = "windows")]
fn dir_bytes_no_links(root: &Path) -> u64 {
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

#[cfg(target_os = "windows")]
fn run_pnputil(args: &[&str]) -> Option<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let windir = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("WINDIR"))
        .unwrap_or_else(|_| r"C:\Windows".to_string());
    let exe = PathBuf::from(windir).join(r"System32\pnputil.exe");
    std::process::Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
}

/// Scans `DriverStore` for superseded third-party OEM driver packages.
pub fn scan_superseded_drivers() -> DriverScanReport {
    #[cfg(not(target_os = "windows"))]
    {
        DriverScanReport::default()
    }

    #[cfg(target_os = "windows")]
    {
        let Some(out) = run_pnputil(&["/enum-drivers"]) else {
            return DriverScanReport::default();
        };
        let text = decode_windows_text(&out.stdout);
        let entries = parse_pnputil_drivers(&text);
        if entries.is_empty() {
            return DriverScanReport {
                supported: true,
                ..Default::default()
            };
        }

        let active_infs = run_pnputil(&["/enum-devices", "/connected"])
            .map(|o| parse_connected_driver_infs(&decode_windows_text(&o.stdout)))
            .unwrap_or_default();

        let windir = std::env::var("SystemRoot")
            .or_else(|_| std::env::var("WINDIR"))
            .unwrap_or_else(|_| r"C:\Windows".to_string());
        let root = PathBuf::from(windir);
        let inf_dir = root.join("INF");
        let repo = root.join(r"System32\DriverStore\FileRepository");

        let mut repo_folders: HashMap<String, Vec<PathBuf>> = HashMap::new();
        if let Ok(rd) = std::fs::read_dir(&repo) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if let Some(idx) = name.find(".inf_") {
                    repo_folders
                        .entry(name[..idx + 4].to_string())
                        .or_default()
                        .push(e.path());
                }
            }
        }

        let mut counts: HashMap<(&str, &str, &str), usize> = HashMap::new();
        for e in &entries {
            *counts
                .entry((&e.original, &e.provider, &e.class))
                .or_insert(0) += 1;
        }

        let mut used_folders: HashSet<PathBuf> = HashSet::new();
        let mut sizes: HashMap<String, u64> = HashMap::new();
        for e in &entries {
            if counts
                .get(&(e.original.as_str(), e.provider.as_str(), e.class.as_str()))
                .copied()
                .unwrap_or(0)
                <= 1
            {
                continue;
            }
            let oem_bytes = std::fs::read(inf_dir.join(&e.published)).ok();
            let inf_ver = oem_bytes
                .as_ref()
                .and_then(|b| parse_inf_driver_ver(&decode_windows_text(b)))
                .unwrap_or_else(|| (e.date.clone(), e.version.clone()));

            if let Some(cands) = repo_folders.get(&e.original) {
                let matched = oem_bytes
                    .as_ref()
                    .and_then(|bytes| {
                        cands.iter().find(|f| {
                            !used_folders.contains(*f)
                                && std::fs::read(f.join(&e.original)).ok().as_ref() == Some(bytes)
                        })
                    })
                    .or_else(|| {
                        cands.iter().find(|f| {
                            !used_folders.contains(*f)
                                && std::fs::read(f.join(&e.original))
                                    .ok()
                                    .and_then(|b| parse_inf_driver_ver(&decode_windows_text(&b)))
                                    == Some(inf_ver.clone())
                        })
                    });
                if let Some(folder) = matched {
                    used_folders.insert(folder.clone());
                    sizes.insert(e.published.clone(), dir_bytes_no_links(folder));
                }
            }
        }

        let groups = build_driver_groups(&entries, &active_infs, &sizes);
        let total_superseded_count = groups
            .iter()
            .flat_map(|g| g.versions.iter())
            .filter(|v| !v.keep && !v.in_use)
            .count();
        let total_reclaimable_bytes = groups.iter().map(|g| g.reclaimable_bytes).sum();

        DriverScanReport {
            supported: true,
            groups,
            total_superseded_count,
            total_reclaimable_bytes,
        }
    }
}

/// Prunes the specified superseded OEM INF packages using `pnputil /delete-driver` (never `/force`).
/// Re-verifies every requested `oemNN.inf` against a fresh scan so newest or active drivers
/// can never be deleted even if passed by a caller.
pub fn prune_superseded_drivers(requested: &[String]) -> DriverPruneResult {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = requested;
        DriverPruneResult {
            message: "DriverStore pruning is only supported on Windows.".to_string(),
            ..Default::default()
        }
    }

    #[cfg(target_os = "windows")]
    {
        let scan = scan_superseded_drivers();
        let eligible: HashMap<String, u64> = scan
            .groups
            .iter()
            .flat_map(|g| g.versions.iter())
            .filter(|v| !v.keep && !v.in_use)
            .map(|v| (v.published.to_ascii_lowercase(), v.size_bytes))
            .collect();

        let targets: Vec<String> = if requested.is_empty() {
            eligible.keys().cloned().collect()
        } else {
            requested
                .iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| is_valid_oem_inf(s) && eligible.contains_key(s))
                .collect()
        };

        if targets.is_empty() {
            return DriverPruneResult {
                message: "No eligible superseded inactive driver packages found to remove."
                    .to_string(),
                ..Default::default()
            };
        }

        if !freemydisk_platform::windows::is_elevated_windows() {
            let payload = targets.join(",");
            match super::ElevatedClient::execute_action("driver_store_prune", &payload) {
                Ok(resp) => {
                    let after = scan_superseded_drivers();
                    let still_present: HashSet<String> = after
                        .groups
                        .iter()
                        .flat_map(|g| g.versions.iter())
                        .map(|v| v.published.to_ascii_lowercase())
                        .collect();
                    let mut removed = Vec::new();
                    let mut refused = Vec::new();
                    let mut freed_bytes = 0u64;
                    for t in &targets {
                        if still_present.contains(t) {
                            refused.push(t.clone());
                        } else {
                            freed_bytes =
                                freed_bytes.saturating_add(eligible.get(t).copied().unwrap_or(0));
                            removed.push(t.clone());
                        }
                    }
                    return DriverPruneResult {
                        removed,
                        refused,
                        freed_bytes,
                        needs_elevation: !resp.success,
                        message: resp.message,
                    };
                }
                Err(e) => {
                    return DriverPruneResult {
                        needs_elevation: true,
                        message: format!(
                            "Administrator privileges are required to prune DriverStore ({}).",
                            e
                        ),
                        ..Default::default()
                    };
                }
            }
        }

        let mut removed = Vec::new();
        let mut refused = Vec::new();
        let mut freed_bytes = 0u64;
        for oem in &targets {
            let ok = run_pnputil(&["/delete-driver", oem])
                .map(|o| o.status.success())
                .unwrap_or(false);
            if ok {
                removed.push(oem.clone());
                freed_bytes = freed_bytes.saturating_add(eligible.get(oem).copied().unwrap_or(0));
            } else {
                refused.push(oem.clone());
            }
        }
        let message = format!(
            "Removed {} superseded driver package(s); {} refused or still in use.",
            removed.len(),
            refused.len()
        );
        DriverPruneResult {
            removed,
            refused,
            freed_bytes,
            needs_elevation: false,
            message,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_english_and_russian_pnputil_output() {
        let english = "\
Microsoft PnP Utility

Published Name:     oem12.inf
Original Name:      nv_dispig.inf
Provider Name:      NVIDIA
Class Name:         Display adapters
Class GUID:         {4d36e968-e325-11ce-bfc1-08002be10318}
Driver Version:     05/12/2025 32.0.15.7640
Signer Name:        Microsoft Windows Hardware Compatibility Publisher

Published Name:     oem4.inf
Original Name:      nv_dispig.inf
Provider Name:      NVIDIA
Class Name:         Display adapters
Class GUID:         {4d36e968-e325-11ce-bfc1-08002be10318}
Driver Version:     01/10/2024 31.0.15.5123
Signer Name:        Microsoft Windows Hardware Compatibility Publisher
";
        let entries = parse_pnputil_drivers(english);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].published, "oem12.inf");
        assert_eq!(entries[0].original, "nv_dispig.inf");
        assert_eq!(entries[0].version, "32.0.15.7640");

        let russian = "\
Служебная программа Microsoft PnP

Опубликованное имя:     oem21.inf
Исходное имя:           nv_dispig.inf
Имя поставщика:         NVIDIA
Имя класса:             Видеоадаптеры
GUID класса:            {4d36e968-e325-11ce-bfc1-08002be10318}
Версия драйвера:        15.03.2026 32.0.15.8100
Имя подписывающего:     Microsoft Windows Hardware Compatibility Publisher

Опубликованное имя:     oem19.inf
Исходное имя:           nv_dispig.inf
Имя поставщика:         NVIDIA
Имя класса:             Видеоадаптеры
GUID класса:            {4d36e968-e325-11ce-bfc1-08002be10318}
Версия драйвера:        10.01.2025 32.0.15.6614
Имя подписывающего:     Microsoft Windows Hardware Compatibility Publisher
";
        let ru_entries = parse_pnputil_drivers(russian);
        assert_eq!(ru_entries.len(), 2);
        assert_eq!(ru_entries[0].published, "oem21.inf");
        assert_eq!(ru_entries[1].published, "oem19.inf");
    }

    #[test]
    fn keeps_newest_and_protects_connected_device_driver() {
        let entries = vec![
            RawPnpEntry {
                published: "oem10.inf".into(),
                original: "nv_dispig.inf".into(),
                provider: "NVIDIA".into(),
                class: "Display".into(),
                version: "31.0.1.0".into(),
                date: "01/01/2024".into(),
            },
            RawPnpEntry {
                published: "oem11.inf".into(),
                original: "nv_dispig.inf".into(),
                provider: "NVIDIA".into(),
                class: "Display".into(),
                version: "32.0.2.0".into(),
                date: "06/01/2025".into(),
            },
            RawPnpEntry {
                published: "oem12.inf".into(),
                original: "nv_dispig.inf".into(),
                provider: "NVIDIA".into(),
                class: "Display".into(),
                version: "32.0.5.0".into(),
                date: "01/01/2026".into(),
            },
        ];
        let connected = parse_connected_driver_infs(
            "Instance ID: PCI\\VEN_10DE\nDriver Name: oem11.inf\nStatus: Started\n",
        );
        let sizes = HashMap::from([
            ("oem10.inf".to_string(), 800_000_000),
            ("oem11.inf".to_string(), 850_000_000),
            ("oem12.inf".to_string(), 900_000_000),
        ]);

        let groups = build_driver_groups(&entries, &connected, &sizes);
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g.versions[0].published, "oem12.inf");
        assert!(g.versions[0].keep);
        assert!(g.versions[1].in_use);
        assert!(!g.versions[2].keep && !g.versions[2].in_use);
        assert_eq!(g.reclaimable_bytes, 800_000_000);
    }

    #[test]
    fn validates_oem_inf_strictly() {
        assert!(is_valid_oem_inf("oem12.inf"));
        assert!(is_valid_oem_inf("OEM0.INF"));
        assert!(!is_valid_oem_inf("nv_dispig.inf"));
        assert!(!is_valid_oem_inf("oem12.inf /force"));
        assert!(!is_valid_oem_inf("../oem1.inf"));
    }
}
