//! What is known about an uninstalled app, and the rules that turn it into
//! places to look for leftovers.
//!
//! Many apps keep their data in a vendor folder named after a short product
//! name (`AppData\Local\Microsoft\Office`), not after the long display name
//! ("Microsoft Office Professional Plus 2021 - en-us"), and their publisher is
//! registered with a company suffix ("Microsoft Corporation"). The clues below
//! close that gap, and the guards keep shared vendor folders and the user's own
//! files from being pre-selected.

use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// What is known about an uninstalled app.
#[derive(Debug, Clone, Default)]
pub struct AppClues {
    pub app_name: String,
    pub publisher: Option<String>,
    pub install_location: Option<String>,
    /// Folders the app's own files lived in besides the install folder: the
    /// uninstaller's folder and the icon's folder. They are often left empty.
    pub app_folders: Vec<PathBuf>,
    /// Cleaned publisher names of the apps that are still installed.
    pub remaining_publishers: Vec<String>,
}

impl AppClues {
    pub fn new(app_name: &str, publisher: Option<&str>, install_location: Option<&str>) -> Self {
        Self {
            app_name: app_name.to_string(),
            publisher: publisher.map(str::to_string),
            install_location: install_location.map(str::to_string),
            ..Self::default()
        }
    }

    /// The publisher without its company suffix.
    pub fn vendor(&self) -> Option<String> {
        self.publisher.as_deref().and_then(clean_publisher)
    }

    /// True when another installed app comes from `vendor`, so a folder under
    /// that vendor may be shared with it.
    pub fn vendor_still_installed(&self, vendor: &str) -> bool {
        let v = norm(vendor);
        !v.is_empty() && self.remaining_publishers.iter().any(|p| norm(p) == v)
    }
}

/// A place to look, relative to a data root such as `%LOCALAPPDATA%`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativeCandidate {
    pub segments: Vec<String>,
    /// The vendor folder it sits in, when it is nested in one.
    pub vendor: Option<String>,
}

/// Letters and digits only, lower case: "Microsoft Office" -> "microsoftoffice".
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// "Microsoft Corporation" -> "Microsoft", "Adobe Inc." -> "Adobe".
pub fn clean_publisher(raw: &str) -> Option<String> {
    const SUFFIXES: [&str; 18] = [
        "corporation",
        "incorporated",
        "corp.",
        "corp",
        "inc.",
        "inc",
        "llc",
        "l.l.c.",
        "ltd.",
        "ltd",
        "limited",
        "gmbh",
        "co.",
        "s.r.o.",
        "b.v.",
        "ag",
        "s.a.",
        "plc",
    ];
    let mut s = raw.trim().to_string();
    loop {
        let trimmed = s.trim_end_matches([' ', ',', '.']).to_string();
        let lower = trimmed.to_lowercase();
        let cut = SUFFIXES.iter().find_map(|suffix| {
            let base = suffix.trim_end_matches('.');
            lower
                .strip_suffix(base)
                .filter(|rest| rest.ends_with([' ', ',']))
                .map(|rest| rest.len())
        });
        match cut {
            Some(len) => s = trimmed[..len].to_string(),
            None => {
                s = trimmed;
                break;
            }
        }
    }
    let s = s.trim_end_matches([' ', ',']).trim().to_string();
    (norm(&s).len() >= 2).then_some(s)
}

/// Folder names that are never a product on their own.
const GENERIC_NAMES: &[&str] = &[
    "bin",
    "app",
    "apps",
    "application",
    "applications",
    "program",
    "programs",
    "program files",
    "program files (x86)",
    "programdata",
    "common files",
    "shared",
    "microsoft shared",
    "x64",
    "x86",
    "current",
    "data",
    "files",
    "setup",
    "install",
    "installer",
    "update",
    "updates",
    "cache",
    "temp",
    "tools",
    "windows",
    "users",
    "appdata",
    "local",
    "locallow",
    "roaming",
    "system32",
    "syswow64",
];

pub fn is_generic_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    norm(&lower).len() < 3 || GENERIC_NAMES.contains(&lower.as_str())
}

fn push_unique(out: &mut Vec<RelativeCandidate>, segments: Vec<String>, vendor: Option<String>) {
    let key: Vec<String> = segments.iter().map(|s| s.to_lowercase()).collect();
    if out.iter().any(|c| {
        c.segments
            .iter()
            .map(|s| s.to_lowercase())
            .collect::<Vec<_>>()
            == key
    }) {
        return;
    }
    out.push(RelativeCandidate { segments, vendor });
}

/// Places under a data root where the app may have left data, beyond its
/// exact display name:
/// - `<Vendor>\<App name>`, with the publisher's company suffix removed;
/// - the install folder's name (`Microsoft Office`);
/// - the install folder with its parent (`Adobe\Acrobat DC`);
/// - the install folder split into vendor and product (`Microsoft\Office`).
pub fn relative_candidates(clues: &AppClues) -> Vec<RelativeCandidate> {
    let mut out = Vec::new();
    let vendor = clues.vendor();

    if let Some(v) = &vendor {
        push_unique(
            &mut out,
            vec![v.clone(), clues.app_name.clone()],
            Some(v.clone()),
        );
    }

    let Some(loc) = clues.install_location.as_deref() else {
        return out;
    };
    let path = PathBuf::from(loc.trim().trim_matches('"'));
    if !path.is_absolute() || path.components().count() < 3 {
        return out;
    }
    let Some(last) = path.file_name().map(|s| s.to_string_lossy().to_string()) else {
        return out;
    };
    if is_generic_name(&last) {
        return out;
    }
    push_unique(&mut out, vec![last.clone()], None);

    if let Some(parent) = path
        .parent()
        .filter(|p| p.components().count() >= 3)
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .filter(|p| !is_generic_name(p))
    {
        push_unique(
            &mut out,
            vec![parent.clone(), last.clone()],
            Some(parent.clone()),
        );
    }

    if let Some(v) = &vendor {
        let lower = last.to_lowercase();
        let prefix = format!("{} ", v.to_lowercase());
        if let Some(product) = lower
            .starts_with(&prefix)
            .then(|| last[prefix.len()..].trim().to_string())
            .filter(|p| !is_generic_name(p))
        {
            push_unique(&mut out, vec![v.clone(), product], Some(v.clone()));
        }
    }
    out
}

/// Subfolders that hold the user's own work or history, never app data.
const PERSONAL_DIRS: &[&str] = &[
    "templates",
    "recent",
    "documents",
    "my documents",
    "unsavedfiles",
    "autorecover",
    "backup",
    "backups",
    "saves",
    "savegames",
    "save games",
    "projects",
    "drafts",
];

/// File types that are the user's own documents and creations.
const PERSONAL_EXTENSIONS: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "dotm", "xls", "xlsx", "xlsm", "xlt", "xltx", "xltm",
    "ppt", "pptx", "pptm", "pot", "potx", "potm", "one", "pdf", "odt", "ods", "odp", "rtf", "psd",
    "ai", "indd", "blend", "kra", "xcf", "sav",
];

/// Most entries looked at when checking a folder for personal files.
const PERSONAL_SCAN_LIMIT: usize = 50_000;

/// Why `path` holds the user's own files, or None when it does not. A folder
/// too large to check counts as personal, so it is never pre-selected on a guess.
pub fn personal_content(path: &Path) -> Option<String> {
    for (i, entry) in WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .enumerate()
    {
        if i > PERSONAL_SCAN_LIMIT {
            return Some("too many files to check".to_string());
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if entry.file_type().is_dir() {
            if PERSONAL_DIRS.contains(&name.as_str()) {
                return Some(format!(
                    "a '{}' folder",
                    entry.file_name().to_string_lossy()
                ));
            }
        } else if let Some(ext) = Path::new(&name).extension().and_then(|e| e.to_str()) {
            if PERSONAL_EXTENSIONS.contains(&ext) {
                return Some(format!(".{} files", ext));
            }
        }
    }
    None
}

/// True when `path` is a folder with no files anywhere under it.
pub fn is_empty_tree(path: &Path) -> bool {
    path.is_dir()
        && WalkDir::new(path)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
            .all(|e| !e.file_type().is_file())
}

/// The folder of the executable in an uninstall or icon string:
/// `"C:\X\un.exe" /S` and `C:\X\app.exe,0` both give `C:\X`.
pub fn executable_folder(command: &str) -> Option<PathBuf> {
    let s = command.trim();
    let exe = if let Some(rest) = s.strip_prefix('"') {
        rest.split('"').next()?.to_string()
    } else {
        let lower = s.to_lowercase();
        let end = lower.find(".exe").map(|i| i + 4).unwrap_or(s.len());
        s[..end].split(',').next()?.trim().to_string()
    };
    let path = PathBuf::from(exe);
    path.is_absolute()
        .then(|| path.parent().map(Path::to_path_buf))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publisher_suffixes_are_removed() {
        assert_eq!(
            clean_publisher("Microsoft Corporation").as_deref(),
            Some("Microsoft")
        );
        assert_eq!(clean_publisher("Adobe Inc.").as_deref(), Some("Adobe"));
        assert_eq!(
            clean_publisher("JetBrains s.r.o.").as_deref(),
            Some("JetBrains")
        );
        assert_eq!(clean_publisher("Valve Corp.").as_deref(), Some("Valve"));
        assert_eq!(clean_publisher("Foo, Inc.").as_deref(), Some("Foo"));
        assert_eq!(clean_publisher("Mozilla").as_deref(), Some("Mozilla"));
        // A suffix glued to the name is part of the name.
        assert_eq!(clean_publisher("Lincorp").as_deref(), Some("Lincorp"));
    }

    #[test]
    fn office_install_folder_points_to_microsoft_office() {
        let clues = AppClues::new(
            "Microsoft Office Professional Plus 2021 - en-us",
            Some("Microsoft Corporation"),
            Some(r"C:\Program Files\Microsoft Office"),
        );
        let segs: Vec<Vec<String>> = relative_candidates(&clues)
            .into_iter()
            .map(|c| c.segments)
            .collect();
        assert!(segs.contains(&vec!["Microsoft".to_string(), "Office".to_string()]));
        assert!(segs.contains(&vec!["Microsoft Office".to_string()]));
        // "Program Files" is never a vendor folder.
        assert!(!segs
            .iter()
            .any(|s| s[0].eq_ignore_ascii_case("Program Files")));
    }

    #[test]
    fn vendor_and_product_folders_come_from_the_install_path() {
        let clues = AppClues::new(
            "Adobe Acrobat (64-bit)",
            Some("Adobe Inc."),
            Some(r"C:\Program Files\Adobe\Acrobat DC"),
        );
        let segs: Vec<Vec<String>> = relative_candidates(&clues)
            .into_iter()
            .map(|c| c.segments)
            .collect();
        assert!(segs.contains(&vec!["Adobe".to_string(), "Acrobat DC".to_string()]));
        assert!(segs.contains(&vec![
            "Adobe".to_string(),
            "Adobe Acrobat (64-bit)".to_string()
        ]));
    }

    #[test]
    fn generic_install_folders_give_no_clue() {
        let clues = AppClues::new("Tool", None, Some(r"C:\Program Files\bin"));
        assert!(relative_candidates(&clues).is_empty());
        let clues = AppClues::new("Tool", None, Some(r"C:\Program Files"));
        assert!(relative_candidates(&clues).is_empty());
    }

    #[test]
    fn executable_folders_are_parsed() {
        assert_eq!(
            executable_folder(
                r#""C:\Program Files\Common Files\microsoft shared\ClickToRun\OfficeClickToRun.exe" scenario=install"#
            ),
            Some(PathBuf::from(
                r"C:\Program Files\Common Files\microsoft shared\ClickToRun"
            ))
        );
        assert_eq!(
            executable_folder(r"C:\Apps\Tool\tool.exe,0"),
            Some(PathBuf::from(r"C:\Apps\Tool"))
        );
        assert_eq!(executable_folder("MsiExec.exe /X{GUID}"), None);
    }

    #[test]
    fn personal_folders_and_documents_are_detected() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        std::fs::create_dir_all(a.join("cache")).unwrap();
        std::fs::write(a.join("cache").join("x.bin"), b"x").unwrap();
        assert_eq!(personal_content(&a), None);

        std::fs::create_dir_all(a.join("UnsavedFiles")).unwrap();
        assert!(personal_content(&a).unwrap().contains("UnsavedFiles"));

        let b = root.path().join("b");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("report.docx"), b"x").unwrap();
        assert!(personal_content(&b).unwrap().contains("docx"));
    }

    #[test]
    fn empty_trees_have_no_files() {
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("ClickToRun");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        assert!(is_empty_tree(&d));
        std::fs::write(d.join("sub").join("f"), b"x").unwrap();
        assert!(!is_empty_tree(&d));
    }
}
