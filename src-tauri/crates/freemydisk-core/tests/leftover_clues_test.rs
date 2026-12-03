//! The leftover scan on a folder layout shaped like Microsoft Office's, which
//! keeps its data under `Microsoft\Office` rather than under its display name.

use freemydisk_core::applications::leftovers::filesystem::FilesystemLeftoverScanner;
use freemydisk_core::applications::leftovers::{AppClues, LeftoverCandidate, LeftoverConfidence};
use std::path::{Path, PathBuf};

struct Layout {
    _root: tempfile::TempDir,
    local: PathBuf,
    roaming: PathBuf,
    program_files: PathBuf,
}

fn file(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![0u8; bytes]).unwrap();
}

fn office_layout() -> Layout {
    let root = tempfile::tempdir().unwrap();
    let local = root.path().join("Local");
    let roaming = root.path().join("Roaming");
    let program_files = root.path().join("Program Files");

    file(
        &local.join(r"Microsoft\Office\SolutionPackages\pkg\a.bin"),
        4000,
    );
    file(&local.join(r"Microsoft\Office\16.0\cache.dat"), 1000);
    file(&local.join(r"Microsoft\Office\UnsavedFiles\Book1.asd"), 10);
    file(&local.join(r"Microsoft\Edge\User Data\prefs"), 10);
    file(&roaming.join(r"Microsoft\Office\Recent\report.lnk"), 10);
    file(&roaming.join(r"Microsoft\Office\16.0\settings.xml"), 10);
    file(&roaming.join(r"Microsoft\Templates\Normal.dotm"), 10);
    std::fs::create_dir_all(program_files.join(r"Common Files\microsoft shared\ClickToRun\sub"))
        .unwrap();

    Layout {
        _root: root,
        local,
        roaming,
        program_files,
    }
}

fn clues(layout: &Layout, remaining: &[&str]) -> AppClues {
    let mut clues = AppClues::new(
        "Microsoft Office Professional Plus 2021 - en-us",
        Some("Microsoft Corporation"),
        Some(
            &layout
                .program_files
                .join("Microsoft Office")
                .to_string_lossy(),
        ),
    );
    clues.app_folders = vec![layout
        .program_files
        .join(r"Common Files\microsoft shared\ClickToRun")];
    clues.remaining_publishers = remaining.iter().map(|s| s.to_string()).collect();
    clues
}

fn scan(layout: &Layout, clues: &AppClues) -> Vec<LeftoverCandidate> {
    FilesystemLeftoverScanner::scan_for_app_in(
        clues,
        &[
            (layout.local.clone(), "AppData Local"),
            (layout.roaming.clone(), "AppData Roaming"),
        ],
        None,
    )
}

fn find<'a>(items: &'a [LeftoverCandidate], path: &Path) -> Option<&'a LeftoverCandidate> {
    let key = path.to_string_lossy();
    items
        .iter()
        .find(|i| i.path_or_key.eq_ignore_ascii_case(&key))
}

#[test]
fn office_data_under_the_vendor_folder_is_found() {
    let layout = office_layout();
    let items = scan(&layout, &clues(&layout, &["Microsoft"]));

    let packages = find(
        &items,
        &layout.local.join(r"Microsoft\Office\SolutionPackages"),
    )
    .expect("SolutionPackages is offered");
    assert_eq!(packages.size_bytes, 4000);
    assert!(find(&items, &layout.local.join(r"Microsoft\Office\16.0")).is_some());
    assert!(find(&items, &layout.roaming.join(r"Microsoft\Office\16.0")).is_some());
}

#[test]
fn folders_shared_with_other_apps_from_the_vendor_are_not_preselected() {
    let layout = office_layout();
    let items = scan(&layout, &clues(&layout, &["Microsoft"]));
    let packages = find(
        &items,
        &layout.local.join(r"Microsoft\Office\SolutionPackages"),
    )
    .unwrap();
    assert_eq!(packages.confidence, LeftoverConfidence::Medium);

    // With no other Microsoft app installed, the same folder is a sure leftover.
    let items = scan(&layout, &clues(&layout, &[]));
    let packages = find(
        &items,
        &layout.local.join(r"Microsoft\Office\SolutionPackages"),
    )
    .unwrap();
    assert_eq!(packages.confidence, LeftoverConfidence::High);
}

#[test]
fn the_users_own_files_are_never_offered() {
    let layout = office_layout();
    let items = scan(&layout, &clues(&layout, &[]));

    // Folders that hold personal files are not offered whole...
    assert!(find(&items, &layout.local.join(r"Microsoft\Office")).is_none());
    assert!(find(&items, &layout.roaming.join(r"Microsoft\Office")).is_none());
    // ...and their personal subfolders are left out.
    assert!(find(&items, &layout.local.join(r"Microsoft\Office\UnsavedFiles")).is_none());
    assert!(find(&items, &layout.roaming.join(r"Microsoft\Office\Recent")).is_none());
    assert!(!items.iter().any(|i| i.path_or_key.contains("Templates")));
}

#[test]
fn other_apps_of_the_vendor_are_left_alone() {
    let layout = office_layout();
    let items = scan(&layout, &clues(&layout, &[]));
    assert!(!items.iter().any(|i| i.path_or_key.contains("Edge")));
    assert!(find(&items, &layout.local.join("Microsoft")).is_none());
}

#[test]
fn the_empty_uninstaller_folder_is_offered() {
    let layout = office_layout();
    let folder = layout
        .program_files
        .join(r"Common Files\microsoft shared\ClickToRun");
    let items = scan(&layout, &clues(&layout, &["Microsoft"]));
    let item = find(&items, &folder).expect("the empty ClickToRun folder is offered");
    assert_eq!(item.confidence, LeftoverConfidence::High);

    // Once it holds a file, it is not "empty" any more and is not offered.
    file(&folder.join("sub").join("x.dll"), 1);
    let items = scan(&layout, &clues(&layout, &["Microsoft"]));
    assert!(find(&items, &folder).is_none());
}
