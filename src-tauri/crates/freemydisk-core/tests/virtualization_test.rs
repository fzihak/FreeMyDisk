use freemydisk_core::virtualization::{
    get_virtualization_overview, DockerManager, HyperVScanner, WslManager,
};

#[test]
fn test_wsl_distribution_discovery() {
    let distros = WslManager::list_distributions();
    assert!(distros.is_ok());

    if let Ok(d_list) = distros {
        for d in &d_list {
            assert!(!d.name.is_empty());
            assert!(
                d.vhdx_path.to_string_lossy().ends_with(".vhdx")
                    || !d.vhdx_path.as_os_str().is_empty()
            );
        }
    }
}

#[test]
fn test_docker_info_resilience() {
    // Must return cleanly and never panic regardless of whether Docker is installed or daemon is stopped
    let info = DockerManager::get_docker_info();
    if !info.is_installed || !info.is_running {
        assert_eq!(info.categories.len(), 0);
    }
}

#[test]
fn test_hyperv_scanner() {
    let disks = HyperVScanner::scan_vm_disks();
    for disk in disks {
        assert!(!disk.vm_name.is_empty());
        assert!(disk.disk_path.exists());
    }
}

#[test]
fn test_virtualization_overview_aggregation() {
    // Checks only that the totals add up. A registered distribution can have no
    // disk file (its folder was deleted), so its size is 0 and the total may be 0.
    let overview = get_virtualization_overview();
    assert_eq!(
        overview.wsl_installed,
        !overview.wsl_distributions.is_empty()
    );
    let wsl_sum: u64 = overview
        .wsl_distributions
        .iter()
        .map(|d| d.vhdx_actual_bytes)
        .sum();
    assert_eq!(overview.total_wsl_bytes, wsl_sum);
    for d in &overview.wsl_distributions {
        assert!(d.reclaimable_estimate <= d.vhdx_actual_bytes);
    }
}

#[test]
fn test_wsl_compaction_validation_guards() {
    // 1. Empty string must fail gracefully with descriptive error
    let res_empty = WslManager::compact_distribution("");
    assert!(res_empty.is_err());
    assert!(res_empty
        .unwrap_err()
        .to_string()
        .contains("cannot be empty"));

    // 2. Whitespace-only string must also fail gracefully
    let res_spaces = WslManager::compact_distribution("   ");
    assert!(res_spaces.is_err());
    assert!(res_spaces
        .unwrap_err()
        .to_string()
        .contains("cannot be empty"));

    // 3. Nonexistent distro name must cleanly report not found without panicking
    let res_fake = WslManager::compact_distribution("__fmd_nonexistent_distro_xyz123__");
    assert!(res_fake.is_err());
    let err_msg = res_fake.unwrap_err().to_string();
    assert!(err_msg.contains("not found"));
}

#[test]
fn docker_prune_rejects_unknown_targets() {
    // A typo must never fall back to `docker system prune`.
    assert!(DockerManager::prune_args("imagez").is_none());
    assert!(DockerManager::prune_args("").is_none());
    assert!(DockerManager::prune("imagez").is_err());
    assert_eq!(
        DockerManager::prune_args("all"),
        Some(&["system", "prune", "-f"][..])
    );
    assert_eq!(
        DockerManager::prune_args("volumes"),
        Some(&["volume", "prune", "-f"][..])
    );
}
