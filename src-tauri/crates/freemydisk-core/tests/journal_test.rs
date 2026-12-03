use freemydisk_core::filesystem::journal::{CrashRecoveryJournal, RemediationOutcome};
use std::fs;
use tempfile::tempdir;

#[test]
fn test_journal_intent_and_completion() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("journal.db");
    let journal = CrashRecoveryJournal::open(&db_path).unwrap();

    let target = dir.path().join("cache.dat");
    let id = journal
        .write_intent("session_1", &target, None, "trash")
        .unwrap();

    let in_flight = journal.list_in_flight().unwrap();
    assert_eq!(in_flight.len(), 1);
    assert_eq!(in_flight[0].id, id);
    assert_eq!(in_flight[0].status, "in_flight");

    journal.mark_completed(id).unwrap();
    let remaining = journal.list_in_flight().unwrap();
    assert_eq!(remaining.len(), 0);
}

#[test]
fn test_recovery_dismiss_single_show_semantics() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("journal.db");
    let journal = CrashRecoveryJournal::open(&db_path).unwrap();

    let target = dir.path().join("cache2.dat");
    journal
        .write_intent("session_2", &target, None, "trash")
        .unwrap();

    let in_flight_before = journal.list_in_flight().unwrap();
    assert_eq!(in_flight_before.len(), 1);

    // User clicks dismiss
    let acknowledged = journal.acknowledge_in_flight().unwrap();
    assert_eq!(acknowledged, 1);

    // Subsequent query on next launch should find 0 in-flight records
    let in_flight_after = journal.list_in_flight().unwrap();
    assert_eq!(
        in_flight_after.len(),
        0,
        "Banner must not repeat on subsequent queries"
    );
}

#[test]
fn test_staged_crash_rollback_branch_a_target_free() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("journal.db");
    let journal = CrashRecoveryJournal::open(&db_path).unwrap();

    let target = dir.path().join("important_cache.bin");
    let staging = dir.path().join(".fmd-staging-12345");

    // Simulate file moved to staging before crash
    fs::write(&staging, b"cache content").unwrap();
    assert!(!target.exists());
    assert!(staging.exists());

    let id = journal
        .write_intent("session_3", &target, Some(&staging), "permanent")
        .unwrap();

    // Run recovery
    let remediations = journal.remediate_staged_crashes().unwrap();
    assert_eq!(remediations.len(), 1);
    assert_eq!(remediations[0].id, id);

    match &remediations[0].outcome {
        RemediationOutcome::RestoredToOriginalPath(p) => {
            assert_eq!(p, &target);
        }
        _ => panic!("Expected RestoredToOriginalPath"),
    }

    // Verify file was moved back to original path
    assert!(target.exists());
    assert!(!staging.exists());
}

#[test]
fn test_staged_crash_rollback_branch_b_target_recreated_conflict() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("journal.db");
    let journal = CrashRecoveryJournal::open(&db_path).unwrap();

    let target = dir.path().join("conflict_cache.bin");
    let staging = dir.path().join(".fmd-staging-conflict");

    // Simulate staging file exists AND target was recreated by an external process
    fs::write(&staging, b"staged old version").unwrap();
    fs::write(&target, b"newly created version").unwrap();

    let id = journal
        .write_intent("session_4", &target, Some(&staging), "permanent")
        .unwrap();

    let remediations = journal.remediate_staged_crashes().unwrap();
    assert_eq!(remediations.len(), 1);
    assert_eq!(remediations[0].id, id);

    match &remediations[0].outcome {
        RemediationOutcome::ConflictTargetExistsRequiresManualReview(s) => {
            assert_eq!(s, &staging);
        }
        _ => panic!("Expected ConflictTargetExistsRequiresManualReview"),
    }

    // Target must NOT be overwritten!
    assert_eq!(fs::read(&target).unwrap(), b"newly created version");
    assert!(staging.exists());

    // User resolves conflict manually
    journal.mark_resolved_manual(id).unwrap();
}

#[test]
fn test_30_day_retention_purge() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("journal.db");
    let journal = CrashRecoveryJournal::open(&db_path).unwrap();

    let target = dir.path().join("old.bin");
    let id = journal
        .write_intent("session_old", &target, None, "trash")
        .unwrap();
    journal.mark_completed(id).unwrap();

    // 0 days retention should purge completed records immediately
    let purged = journal.purge_old_records(0).unwrap();
    assert!(purged >= 1);
}

#[test]
fn test_emergency_wal_flush_and_disk_space_guard() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("journal.db");
    let journal = CrashRecoveryJournal::open(&db_path).unwrap();

    let target = dir.path().join("file.bin");
    let _id = journal
        .write_intent("session_flush", &target, None, "trash")
        .unwrap();

    // Emergency flush should succeed without errors
    assert!(journal.emergency_flush().is_ok());

    // Disk space guard with 0 bytes required should succeed on existing volume
    let guard_res = CrashRecoveryJournal::check_disk_space_guard(dir.path(), 1024);
    assert!(guard_res.is_ok());

    // Disk space guard with an absurdly huge required size (10,000 TB) must trigger DiskSpaceExhaustionGuard
    let huge_req = 10_000_000_000_000_000u64;
    let guard_fail = CrashRecoveryJournal::check_disk_space_guard(dir.path(), huge_req);
    assert!(
        guard_fail.is_err(),
        "Exceeding disk space must trigger guard"
    );
}

#[test]
fn test_rows_without_staged_copy_are_closed_after_remediation() {
    let dir = tempdir().unwrap();
    let journal = CrashRecoveryJournal::open(&dir.path().join("journal.db")).unwrap();

    // Trash route: no staging path at all.
    journal
        .write_intent("s", &dir.path().join("a.bin"), None, "trash")
        .unwrap();
    // Permanent route whose staging folder is already gone.
    let gone = dir.path().join(".fmd-staging-gone");
    journal
        .write_intent("s", &dir.path().join("b.bin"), Some(&gone), "permanent")
        .unwrap();

    let results = journal.remediate_staged_crashes().unwrap();
    assert_eq!(results.len(), 2);
    assert!(results
        .iter()
        .all(|r| matches!(r.outcome, RemediationOutcome::StagingMissingNoOp)));
    assert!(
        journal.list_in_flight().unwrap().is_empty(),
        "the recovery banner must not return on the next boot"
    );
}

#[test]
fn test_clear_history_keeps_rows_awaiting_manual_review() {
    let dir = tempdir().unwrap();
    let journal = CrashRecoveryJournal::open(&dir.path().join("journal.db")).unwrap();

    let target = dir.path().join("cache.bin");
    let staging = dir.path().join(".fmd-staging-review");
    fs::write(&staging, b"staged").unwrap();
    fs::write(&target, b"recreated").unwrap();
    journal
        .write_intent("s", &target, Some(&staging), "permanent")
        .unwrap();
    let done = journal
        .write_intent("s", &dir.path().join("x.bin"), None, "trash")
        .unwrap();
    journal.mark_completed(done).unwrap();

    journal.remediate_staged_crashes().unwrap();
    assert_eq!(journal.clear_history().unwrap(), 1);

    let left = journal.list_recent_history(10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].status, "requires_manual_review");
    assert_eq!(left[0].staging_path.as_deref(), Some(staging.as_path()));
}

#[test]
fn unresolved_staged_copies_are_restored_or_recycled() {
    use std::cell::RefCell;
    let dir = tempdir().unwrap();
    let journal = CrashRecoveryJournal::open(&dir.path().join("journal.db")).unwrap();

    // Conflict: the target was recreated, so the staged copy is recycled.
    let taken = dir.path().join("taken.dat");
    let staged_taken = dir.path().join(".fmd-staging-a");
    fs::write(&taken, b"new").unwrap();
    fs::write(&staged_taken, b"old").unwrap();
    journal
        .write_intent("s", &taken, Some(&staged_taken), "permanent")
        .unwrap();
    journal.remediate_staged_crashes().unwrap();

    // Banner dismissed while the target is free: the copy goes back.
    let free = dir.path().join("free.dat");
    let staged_free = dir.path().join(".fmd-staging-b");
    fs::write(&staged_free, b"kept").unwrap();
    journal
        .write_intent("s", &free, Some(&staged_free), "permanent")
        .unwrap();
    journal.acknowledge_in_flight().unwrap();

    let recycled = RefCell::new(Vec::new());
    let settled = journal
        .release_unresolved_staging(&|p| {
            recycled.borrow_mut().push(p.to_path_buf());
            fs::remove_file(p).map_err(|e| e.to_string())
        })
        .unwrap();

    assert_eq!(settled, 2);
    assert_eq!(recycled.into_inner(), vec![staged_taken.clone()]);
    assert_eq!(fs::read(&taken).unwrap(), b"new");
    assert_eq!(fs::read(&free).unwrap(), b"kept");
    assert!(!staged_free.exists());
    // Nothing is left to settle on the next start.
    assert_eq!(journal.release_unresolved_staging(&|_| Ok(())).unwrap(), 0);
}
