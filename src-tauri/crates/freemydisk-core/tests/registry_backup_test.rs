//! Leftover registry keys are exported before they are removed.

#[cfg(target_os = "windows")]
#[test]
fn a_key_is_exported_to_a_reg_file() {
    use freemydisk_core::applications::leftovers::registry::backup_registry_key;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let sub = format!(r"Software\FmdBackupTest{}", std::process::id());
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(&sub).unwrap();
    key.set_value("Marker", &"kept-in-backup").unwrap();

    let dir = std::env::temp_dir().join(format!("fmd_reg_backup_{}", std::process::id()));
    let file = backup_registry_key(&format!(r"HKCU\{}", sub), &dir).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    // reg export writes UTF-16LE.
    let words: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let text = String::from_utf16_lossy(&words);
    assert!(text.contains("kept-in-backup"));

    // A missing key cannot be exported, so it would not be deleted either.
    assert!(backup_registry_key(r"HKCU\Software\FmdNoSuchKeyForBackupTest", &dir).is_err());

    hkcu.delete_subkey_all(&sub).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
