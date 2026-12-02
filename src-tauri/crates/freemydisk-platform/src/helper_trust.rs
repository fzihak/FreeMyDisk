//! Decides whether the elevated helper may be started from where it is.
//!
//! The helper runs with administrator rights. If it sits in a folder the user's
//! account can write to (a per-user install under `%LOCALAPPDATA%\Programs`),
//! any program running as that user could replace it, and the next UAC prompt
//! would run the replacement as administrator. So it is only started from the
//! Program Files folders, which only administrators can change.

use std::path::{Path, PathBuf};

/// True when `path` is inside one of `roots`, compared by whole path
/// components and without regard to letter case.
pub fn is_within_any(path: &Path, roots: &[PathBuf]) -> bool {
    let key = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let path_parts = key(path);
    roots.iter().any(|root| {
        let root_parts = key(root);
        !root_parts.is_empty()
            && path_parts.len() > root_parts.len()
            && path_parts.starts_with(&root_parts)
    })
}

/// The Program Files folders, read from HKLM (which only administrators can
/// change) rather than from environment variables, and resolved to their
/// final paths.
#[cfg(target_os = "windows")]
pub fn program_files_roots() -> Vec<PathBuf> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    use winreg::RegKey;

    let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion",
        KEY_READ | KEY_WOW64_64KEY,
    ) else {
        return Vec::new();
    };
    [
        "ProgramFilesDir",
        "ProgramFilesDir (x86)",
        "ProgramW6432Dir",
    ]
    .iter()
    .filter_map(|name| key.get_value::<String, _>(name).ok())
    .filter(|v| !v.trim().is_empty())
    .map(|v| dunce::canonicalize(&v).unwrap_or_else(|_| PathBuf::from(v)))
    .collect()
}

#[cfg(not(target_os = "windows"))]
pub fn program_files_roots() -> Vec<PathBuf> {
    Vec::new()
}

/// True when the helper at `helper` may be started with administrator rights:
/// its final path (links resolved) lies inside a Program Files folder.
pub fn is_trusted_helper_location(helper: &Path) -> bool {
    match dunce::canonicalize(helper) {
        Ok(resolved) => is_within_any(&resolved, &program_files_roots()),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_within_any;
    use std::path::{Path, PathBuf};

    #[test]
    fn only_paths_inside_a_root_are_trusted() {
        let roots = vec![
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
        ];
        assert!(is_within_any(
            Path::new(r"C:\program files\FreeMyDisk\freemydisk-elevated.exe"),
            &roots
        ));
        assert!(!is_within_any(
            Path::new(r"C:\Users\me\AppData\Local\Programs\FreeMyDisk\freemydisk-elevated.exe"),
            &roots
        ));
        // A sibling whose name only starts with the root's name is outside it.
        assert!(!is_within_any(
            Path::new(r"C:\Program Files Evil\freemydisk-elevated.exe"),
            &roots
        ));
        // The root itself is not a file inside it.
        assert!(!is_within_any(Path::new(r"C:\Program Files"), &roots));
        assert!(!is_within_any(Path::new(r"C:\Program Files\x.exe"), &[]));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn program_files_is_trusted_and_the_temp_folder_is_not() {
        let roots = super::program_files_roots();
        assert!(!roots.is_empty());
        assert!(is_within_any(
            &roots[0].join("FreeMyDisk").join("helper.exe"),
            &roots
        ));
        let temp_helper = std::env::temp_dir().join("fmd-trust-test-helper.exe");
        std::fs::write(&temp_helper, b"x").unwrap();
        assert!(!super::is_trusted_helper_location(&temp_helper));
        let _ = std::fs::remove_file(&temp_helper);
    }
}
