//! Per-user Windows Explorer context menu integration ("Analyze with FreeMyDisk").
//!
//! Inspired by MangoDisk's per-user Explorer integration (GPL-3.0). Registers
//! HKCU-only shell verbs under
//! `Software\Classes\{Directory,Directory\Background,Drive}\shell` so it
//! requires no UAC/HKLM privileges, no shell-extension DLLs, and stays portable.

use serde::{Deserialize, Serialize};

const VERB_NAME: &str = "FreeMyDisk.Analyze";
const DEFAULT_MENU_TITLE: &str = "Analyze with FreeMyDisk";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplorerMenuStatus {
    pub enabled: bool,
    pub menu_title: String,
    pub registered_executable: Option<String>,
    pub current_executable: String,
    pub executable_matches: bool,
    pub classic_menu_enabled: bool,
}

#[cfg(windows)]
fn normalize_exe(p: &str) -> String {
    p.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_ascii_lowercase()
}

#[cfg(windows)]
fn extract_exe_from_command(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(rest[..end].to_string())
    } else {
        trimmed.split_whitespace().next().map(str::to_string)
    }
}

#[cfg(windows)]
fn is_classic_win11_menu_enabled() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(
            r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32",
        )
        .is_ok()
}

#[cfg(windows)]
pub fn get_explorer_menu_status() -> ExplorerMenuStatus {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let current_exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let verb_key_path = format!(r"Software\Classes\Directory\shell\{VERB_NAME}");
    let cmd_key_path = format!(r"{verb_key_path}\command");

    let (enabled, menu_title, registered_executable) = match hkcu.open_subkey(&verb_key_path) {
        Ok(vk) => {
            let title: String = vk
                .get_value("MUIVerb")
                .or_else(|_| vk.get_value(""))
                .unwrap_or_else(|_| DEFAULT_MENU_TITLE.to_string());
            let cmd = hkcu
                .open_subkey(&cmd_key_path)
                .ok()
                .and_then(|ck| ck.get_value::<String, _>("").ok());
            let exe = cmd.as_deref().and_then(extract_exe_from_command);
            (exe.is_some(), title, exe)
        }
        Err(_) => (false, DEFAULT_MENU_TITLE.to_string(), None),
    };

    let executable_matches = registered_executable
        .as_deref()
        .is_some_and(|reg| normalize_exe(reg) == normalize_exe(&current_exe));

    ExplorerMenuStatus {
        enabled,
        menu_title,
        registered_executable,
        current_executable: current_exe,
        executable_matches,
        classic_menu_enabled: is_classic_win11_menu_enabled(),
    }
}

#[cfg(not(windows))]
pub fn get_explorer_menu_status() -> ExplorerMenuStatus {
    ExplorerMenuStatus {
        enabled: false,
        menu_title: DEFAULT_MENU_TITLE.to_string(),
        registered_executable: None,
        current_executable: String::new(),
        executable_matches: false,
        classic_menu_enabled: false,
    }
}

#[cfg(windows)]
pub fn set_explorer_menu_enabled(
    enabled: bool,
    title: Option<&str>,
) -> Result<ExplorerMenuStatus, String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let contexts: [(&str, &str); 3] = [
        (r"Directory", "%1"),
        (r"Directory\Background", "%V"),
        (r"Drive", "%1"),
    ];

    if !enabled {
        for (ctx, _) in &contexts {
            let path = format!(r"Software\Classes\{ctx}\shell\{VERB_NAME}");
            let _ = hkcu.delete_subkey_all(&path);
        }
        return Ok(get_explorer_menu_status());
    }

    let menu_title = title
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .unwrap_or(DEFAULT_MENU_TITLE);

    let exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate the FreeMyDisk executable: {e}"))?;
    let exe_str = exe.to_string_lossy().into_owned();
    let icon_val = format!("\"{exe_str}\",0");

    for (ctx, placeholder) in &contexts {
        let verb_path = format!(r"Software\Classes\{ctx}\shell\{VERB_NAME}");
        let cmd_path = format!(r"{verb_path}\command");
        let (vk, _) = hkcu
            .create_subkey(&verb_path)
            .map_err(|e| format!("Failed to create Explorer context menu key ({ctx}): {e}"))?;
        vk.set_value("", &menu_title)
            .map_err(|e| format!("Failed to write Explorer menu label: {e}"))?;
        vk.set_value("MUIVerb", &menu_title)
            .map_err(|e| format!("Failed to write Explorer MUIVerb: {e}"))?;
        vk.set_value("Icon", &icon_val)
            .map_err(|e| format!("Failed to write Explorer menu icon: {e}"))?;

        let (ck, _) = hkcu
            .create_subkey(&cmd_path)
            .map_err(|e| format!("Failed to create Explorer command key ({ctx}): {e}"))?;
        let command_line = format!("\"{exe_str}\" --analyze \"{placeholder}\"");
        ck.set_value("", &command_line)
            .map_err(|e| format!("Failed to write Explorer command line: {e}"))?;
    }

    Ok(get_explorer_menu_status())
}

#[cfg(not(windows))]
pub fn set_explorer_menu_enabled(
    _enabled: bool,
    _title: Option<&str>,
) -> Result<ExplorerMenuStatus, String> {
    Err("Windows-only feature".to_string())
}

fn normalize_analyze_target(raw: &str) -> Option<String> {
    let mut cleaned = raw.trim().trim_matches('"').trim().to_string();
    if cleaned.is_empty() {
        return None;
    }
    // Windows Explorer expands `"%1"` on drive roots as `"D:\"`, whose trailing
    // `\"` is unescaped by CommandLineToArgvW into `D:"`. After trimming quotes
    // we get `D:`, which must be normalized back to the drive root `D:\`.
    let bytes = cleaned.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        cleaned.push('\\');
    }
    Some(cleaned)
}

/// Parses `--analyze <path>` or `--analyze=<path>` from command-line arguments.
pub fn parse_analyze_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.as_ref();
        if s.eq_ignore_ascii_case("--analyze") {
            if let Some(target) = iter.next() {
                if let Some(cleaned) = normalize_analyze_target(target.as_ref()) {
                    return Some(cleaned);
                }
            }
        } else if let Some(rest) = s
            .strip_prefix("--analyze=")
            .or_else(|| s.strip_prefix("--ANALYZE="))
        {
            if let Some(cleaned) = normalize_analyze_target(rest) {
                return Some(cleaned);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_analyze_cli_arguments() {
        assert_eq!(
            parse_analyze_arg(["freemydisk.exe", "--analyze", r"D:\Projects\demo"]),
            Some(r"D:\Projects\demo".to_string())
        );
        assert_eq!(
            parse_analyze_arg(["freemydisk.exe", r"--analyze=C:\Users\Alice\Downloads"]),
            Some(r"C:\Users\Alice\Downloads".to_string())
        );
        assert_eq!(
            parse_analyze_arg(["freemydisk.exe", "--analyze", "D:\""]),
            Some(r"D:\".to_string())
        );
        assert_eq!(parse_analyze_arg(["freemydisk.exe", "--analyze", ""]), None);
        assert_eq!(parse_analyze_arg(["freemydisk.exe"]), None);
    }

    #[cfg(windows)]
    #[test]
    fn extracts_quoted_and_unquoted_executable_from_shell_command() {
        assert_eq!(
            extract_exe_from_command(
                r#""C:\Program Files\FreeMyDisk\freemydisk.exe" --analyze "%1""#
            ),
            Some(r"C:\Program Files\FreeMyDisk\freemydisk.exe".to_string())
        );
        assert_eq!(
            extract_exe_from_command(r#"C:\Tools\freemydisk.exe --analyze "%1""#),
            Some(r"C:\Tools\freemydisk.exe".to_string())
        );
    }
}
