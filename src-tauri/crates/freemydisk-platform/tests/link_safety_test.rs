//! Trashing a symlink or junction must act on the link, never on its target.

use freemydisk_platform::traits::{is_link_or_reparse_point, link_preserving_path};
use std::path::Path;
use tempfile::tempdir;

/// Creates a directory link at `link` pointing to `target`: a junction on
/// Windows (no special privilege needed), a symlink elsewhere.
fn make_dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[test]
fn link_path_is_kept_and_target_is_not_resolved() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("user_project");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("keep.txt"), b"important").unwrap();
    let cache = dir.path().join("cache");
    std::fs::create_dir(&cache).unwrap();
    let link = cache.join("linked");
    assert!(make_dir_link(&target, &link), "could not create test link");

    assert!(is_link_or_reparse_point(&link));
    assert!(!is_link_or_reparse_point(&target));

    let resolved = link_preserving_path(&link);
    assert_eq!(resolved.file_name(), link.file_name());
    assert_eq!(
        resolved.parent().map(|p| dunce::canonicalize(p).unwrap()),
        Some(dunce::canonicalize(&cache).unwrap())
    );
    assert_ne!(
        dunce::canonicalize(&resolved).unwrap(),
        resolved,
        "the returned path must name the link, not its resolved target"
    );
}

/// End to end: the real Recycle Bin call removes the junction and leaves the
/// folder it points to, with its files, where it was.
#[cfg(windows)]
#[test]
fn trashing_a_junction_keeps_its_target() {
    use freemydisk_platform::traits::PlatformFilesystem;

    let dir = tempdir().unwrap();
    let target = dir.path().join("user_project");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("keep.txt"), b"important").unwrap();
    let link = dir.path().join("junction_in_cache");
    assert!(
        make_dir_link(&target, &link),
        "could not create test junction"
    );

    let platform = freemydisk_platform::get_platform();
    platform
        .trash_path(&link)
        .expect("junction should be trashed");

    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "the junction itself must be gone"
    );
    assert_eq!(
        std::fs::read(target.join("keep.txt")).unwrap(),
        b"important",
        "the junction target must be untouched"
    );
}

#[test]
fn plain_paths_are_unchanged_apart_from_the_parent() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(
        link_preserving_path(&file),
        dunce::canonicalize(&file).unwrap()
    );
    assert!(!is_link_or_reparse_point(&file));
}
