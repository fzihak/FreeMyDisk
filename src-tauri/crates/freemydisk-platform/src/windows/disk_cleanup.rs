//! Native Windows Disk Cleanup COM handlers (`IEmptyVolumeCache` / `IEmptyVolumeCache2`)
//! and System Restore point creation (`SRSetRestorePointW`).
//!
//! Adapted from `SSujitX/pc-toolkit-pro` (MIT License) for FreeMyDisk.
//! Driving Windows' registered `VolumeCaches` COM handlers directly reuses the
//! OS-owned cleanup logic for `WinSxS` (`Update Cleanup`), `Windows.old`
//! (`Previous Installations`), Delivery Optimization, Defender, and Error Reports
//! with honest preflight and post-purge verification.

use crate::traits::PlatformError;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::rc::Rc;
use std::thread::ThreadId;

use windows::core::{
    implement, Interface, Result as WinResult, GUID, HRESULT, HSTRING, PCWSTR, PWSTR,
};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, E_ABORT, E_ACCESSDENIED, REGDB_E_CLASSNOTREG,
    S_FALSE,
};
use windows::Win32::System::Com::{
    CLSIDFromString, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows::Win32::System::Restore::{
    SRSetRestorePointW, BEGIN_SYSTEM_CHANGE, END_SYSTEM_CHANGE, MODIFY_SETTINGS, RESTOREPOINTINFOW,
    RESTOREPOINTINFO_TYPE, STATEMGRSTATUS,
};
use windows::Win32::UI::LegacyWindowsEnvironmentFeatures::{
    IEmptyVolumeCache, IEmptyVolumeCache2, IEmptyVolumeCacheCallBack,
    IEmptyVolumeCacheCallBack_Impl, EMPTY_VOLUME_CACHE_FLAGS,
};
use winreg::enums::KEY_READ as WINREG_KEY_READ;
use winreg::RegKey;

const VOLUME_CACHES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeCacheKind {
    InternetCache,
    DeliveryOptimization,
    DefenderCache,
    UpdateCleanup,
    PreviousInstallations,
    ErrorReports,
    TemporarySetupFiles,
}

impl VolumeCacheKind {
    pub const ALL: [Self; 7] = [
        Self::UpdateCleanup,
        Self::PreviousInstallations,
        Self::DeliveryOptimization,
        Self::DefenderCache,
        Self::ErrorReports,
        Self::TemporarySetupFiles,
        Self::InternetCache,
    ];

    pub fn handler_name(self) -> &'static str {
        match self {
            Self::InternetCache => "Internet Cache Files",
            Self::DeliveryOptimization => "Delivery Optimization Files",
            Self::DefenderCache => "Windows Defender",
            Self::UpdateCleanup => "Update Cleanup",
            Self::PreviousInstallations => "Previous Installations",
            Self::ErrorReports => "Windows Error Reporting Files",
            Self::TemporarySetupFiles => "Temporary Setup Files",
        }
    }

    pub fn requires_admin(self) -> bool {
        matches!(
            self,
            Self::UpdateCleanup | Self::PreviousInstallations | Self::TemporarySetupFiles
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeCacheStatus {
    Ready,
    Empty,
    HandlerMissing,
    NeedsAdmin,
    SizeUnknown,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeCacheEstimate {
    pub kind: VolumeCacheKind,
    pub handler_name: String,
    pub status: VolumeCacheStatus,
    pub available: bool,
    pub bytes: u64,
    pub needs_admin: bool,
}

impl VolumeCacheEstimate {
    fn with_status(kind: VolumeCacheKind, status: VolumeCacheStatus, bytes: u64) -> Self {
        Self {
            kind,
            handler_name: kind.handler_name().to_string(),
            status,
            available: status == VolumeCacheStatus::Ready,
            bytes: if status == VolumeCacheStatus::Ready {
                bytes
            } else {
                0
            },
            needs_admin: status == VolumeCacheStatus::NeedsAdmin,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeCachePurgeStatus {
    Completed,
    Partial,
    NothingToPurge,
    Cancelled,
    NeedsAdmin,
    Unavailable,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeCachePurge {
    pub kind: VolumeCacheKind,
    pub status: VolumeCachePurgeStatus,
    pub released_bytes: u64,
    pub remaining_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestorePointOutcome {
    Created,
    /// Windows throttles restore points (default: one per 24 h) or System Restore is disabled.
    NotCreated,
}

/// Fast check for `%SystemDrive%\Windows.old` as a real directory (never a junction or symlink).
pub fn windows_old_present() -> bool {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    let path = std::path::PathBuf::from(format!("{}\\Windows.old", drive.trim_end_matches('\\')));
    match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta.is_dir() && !crate::traits::is_link_or_reparse_point(&path),
        Err(_) => false,
    }
}

fn purge_status(before: u64, after: Option<u64>) -> (VolumeCachePurgeStatus, u64, u64) {
    match after {
        Some(0) => (VolumeCachePurgeStatus::Completed, before, 0),
        Some(remaining) => (
            if remaining >= before {
                VolumeCachePurgeStatus::Failed
            } else {
                VolumeCachePurgeStatus::Partial
            },
            before.saturating_sub(remaining),
            remaining,
        ),
        None => (VolumeCachePurgeStatus::Partial, 0, before),
    }
}

struct CancelGate {
    active: Cell<bool>,
    thread: ThreadId,
    should_cancel: *const (dyn Fn() -> bool + 'static),
}

impl CancelGate {
    fn cancelled(&self) -> bool {
        if !self.active.get() || std::thread::current().id() != self.thread {
            return false;
        }
        // SAFETY: `active` is true only while GateGuard is alive on the creating thread.
        unsafe { (*self.should_cancel)() }
    }
}

struct GateGuard(Rc<CancelGate>);

impl Drop for GateGuard {
    fn drop(&mut self) {
        self.0.active.set(false);
    }
}

#[implement(IEmptyVolumeCacheCallBack)]
struct CancelCallback {
    gate: Rc<CancelGate>,
}

impl IEmptyVolumeCacheCallBack_Impl for CancelCallback_Impl {
    fn ScanProgress(&self, _space_used: u64, _flags: u32, _status: &PCWSTR) -> WinResult<()> {
        if self.gate.cancelled() {
            Err(E_ABORT.into())
        } else {
            Ok(())
        }
    }

    fn PurgeProgress(
        &self,
        _freed: u64,
        _to_free: u64,
        _flags: u32,
        _status: &PCWSTR,
    ) -> WinResult<()> {
        if self.gate.cancelled() {
            Err(E_ABORT.into())
        } else {
            Ok(())
        }
    }
}

fn make_callback(should_cancel: &dyn Fn() -> bool) -> (GateGuard, IEmptyVolumeCacheCallBack) {
    let short: *const (dyn Fn() -> bool + '_) = should_cancel;
    // SAFETY: lifetime erasure only; GateGuard clears `active` before `should_cancel` goes out of scope.
    let erased: *const (dyn Fn() -> bool + 'static) = unsafe { std::mem::transmute(short) };
    let gate = Rc::new(CancelGate {
        active: Cell::new(true),
        thread: std::thread::current().id(),
        should_cancel: erased,
    });
    let callback: IEmptyVolumeCacheCallBack = CancelCallback { gate: gate.clone() }.into();
    (GateGuard(gate), callback)
}

struct ComApartment {
    owned: bool,
}

impl ComApartment {
    fn enter() -> Self {
        // SAFETY: Initializes COM STA on the current thread; paired with CoUninitialize on drop.
        let owned = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self { owned }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: Matches the successful CoInitializeEx call on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct OwnedKey(HKEY);

impl Drop for OwnedKey {
    fn drop(&mut self) {
        // SAFETY: OwnedKey exclusively owns this open HKEY from RegOpenKeyExW.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn is_access_denied(hr: HRESULT) -> bool {
    hr == E_ACCESSDENIED || hr == HRESULT::from_win32(ERROR_ACCESS_DENIED.0)
}

fn system_volume() -> String {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\", drive.trim_end_matches('\\'))
}

fn handler_clsid(kind: VolumeCacheKind) -> Option<GUID> {
    let hklm = RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    let subkey = format!("{VOLUME_CACHES}\\{}", kind.handler_name());
    let key = hklm.open_subkey_with_flags(&subkey, WINREG_KEY_READ).ok()?;
    let text: String = key
        .get_value("")
        .ok()
        .filter(|v: &String| !v.trim().is_empty())
        .or_else(|| key.get_value("CLSID").ok())?;
    let wide = HSTRING::from(text.trim());
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 HSTRING.
    unsafe { CLSIDFromString(&wide) }.ok()
}

// SAFETY: Caller must pass a CoTaskMem-allocated PWSTR or null pointer.
unsafe fn free_co_string(value: PWSTR) {
    if !value.is_null() {
        CoTaskMemFree(Some(value.0 as *const core::ffi::c_void));
    }
}

struct Handler {
    cache: IEmptyVolumeCache,
    _key: OwnedKey,
}

impl Drop for Handler {
    fn drop(&mut self) {
        // SAFETY: `self.cache` is a live initialized COM IEmptyVolumeCache interface.
        let _ = unsafe { self.cache.Deactivate() };
    }
}

fn open_handler(kind: VolumeCacheKind) -> Result<Handler, VolumeCacheStatus> {
    let clsid = handler_clsid(kind).ok_or(VolumeCacheStatus::HandlerMissing)?;

    let mut raw_key = HKEY::default();
    let subkey = HSTRING::from(format!("{VOLUME_CACHES}\\{}", kind.handler_name()));
    // SAFETY: `subkey` is a valid HSTRING and `raw_key` is a valid stack out-pointer.
    let status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &subkey, Some(0), KEY_READ, &mut raw_key) };
    if status == ERROR_FILE_NOT_FOUND {
        return Err(VolumeCacheStatus::HandlerMissing);
    }
    if status == ERROR_ACCESS_DENIED {
        return Err(VolumeCacheStatus::NeedsAdmin);
    }
    if status.is_err() {
        return Err(VolumeCacheStatus::Failed);
    }
    let key = OwnedKey(raw_key);

    // SAFETY: COM STA is initialized by caller; `clsid` is a valid handler CLSID.
    let cache: IEmptyVolumeCache =
        match unsafe { CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER) } {
            Ok(cache) => cache,
            Err(error) if error.code() == REGDB_E_CLASSNOTREG => {
                return Err(VolumeCacheStatus::HandlerMissing);
            }
            Err(error) if is_access_denied(error.code()) => {
                return Err(VolumeCacheStatus::NeedsAdmin);
            }
            Err(_) => return Err(VolumeCacheStatus::Failed),
        };

    let volume = HSTRING::from(system_volume());
    let key_name = HSTRING::from(kind.handler_name());
    let mut display = PWSTR::null();
    let mut description = PWSTR::null();
    let mut button = PWSTR::null();
    let mut flags = EMPTY_VOLUME_CACHE_FLAGS(0);

    // SAFETY: All HSTRING pointers and stack PWSTR/flag out-parameters are valid for the call.
    let hr = unsafe {
        if let Ok(cache2) = cache.cast::<IEmptyVolumeCache2>() {
            (Interface::vtable(&cache2).InitializeEx)(
                Interface::as_raw(&cache2),
                key.0,
                PCWSTR(volume.as_ptr()),
                PCWSTR(key_name.as_ptr()),
                &mut display,
                &mut description,
                &mut button,
                &mut flags,
            )
        } else {
            (Interface::vtable(&cache).Initialize)(
                Interface::as_raw(&cache),
                key.0,
                PCWSTR(volume.as_ptr()),
                &mut display,
                &mut description,
                &mut flags,
            )
        }
    };
    // SAFETY: `display`, `description`, and `button` were returned by COM Initialize/InitializeEx (or remain null).
    unsafe {
        free_co_string(display);
        free_co_string(description);
        free_co_string(button);
    }

    if hr == S_FALSE {
        return Err(VolumeCacheStatus::Empty);
    }
    if is_access_denied(hr) {
        return Err(VolumeCacheStatus::NeedsAdmin);
    }
    if hr.is_err() {
        return Err(VolumeCacheStatus::Failed);
    }
    Ok(Handler { cache, _key: key })
}

fn space_used(
    handler: &Handler,
    callback: &IEmptyVolumeCacheCallBack,
) -> Result<u64, VolumeCacheStatus> {
    let mut bytes = 0u64;
    // SAFETY: `handler.cache` and `callback` are live COM interfaces and `bytes` is a valid out-pointer.
    let hr = unsafe {
        (Interface::vtable(&handler.cache).GetSpaceUsed)(
            Interface::as_raw(&handler.cache),
            &mut bytes,
            Interface::as_raw(callback),
        )
    };
    if hr == E_ABORT {
        return Err(VolumeCacheStatus::Cancelled);
    }
    if is_access_denied(hr) {
        return Err(VolumeCacheStatus::NeedsAdmin);
    }
    if hr.is_err() {
        return Err(VolumeCacheStatus::Failed);
    }
    if hr == S_FALSE || bytes == u64::MAX {
        return Err(VolumeCacheStatus::SizeUnknown);
    }
    Ok(bytes)
}

fn measure(
    kind: VolumeCacheKind,
    should_cancel: &dyn Fn() -> bool,
) -> Result<u64, VolumeCacheStatus> {
    let handler = open_handler(kind)?;
    let (_guard, callback) = make_callback(should_cancel);
    let result = space_used(&handler, &callback);
    drop(handler);
    result
}

/// Read-only size estimate for one Disk Cleanup category on the system drive.
pub fn volume_cache_estimate(kind: VolumeCacheKind) -> Result<VolumeCacheEstimate, PlatformError> {
    if kind.requires_admin() && !crate::windows::is_elevated_windows() {
        return Ok(VolumeCacheEstimate::with_status(
            kind,
            VolumeCacheStatus::NeedsAdmin,
            0,
        ));
    }
    let _apartment = ComApartment::enter();
    Ok(match measure(kind, &|| false) {
        Ok(bytes) => VolumeCacheEstimate::with_status(kind, VolumeCacheStatus::Ready, bytes),
        Err(status) => VolumeCacheEstimate::with_status(kind, status, 0),
    })
}

/// Purge one Disk Cleanup category via COM and verify released bytes with a fresh instance.
pub fn volume_cache_purge(
    kind: VolumeCacheKind,
    should_cancel: &dyn Fn() -> bool,
) -> Result<VolumeCachePurge, PlatformError> {
    let result = |status, released, remaining| VolumeCachePurge {
        kind,
        status,
        released_bytes: released,
        remaining_bytes: remaining,
    };
    if kind.requires_admin() && !crate::windows::is_elevated_windows() {
        return Ok(result(VolumeCachePurgeStatus::NeedsAdmin, 0, 0));
    }
    let _apartment = ComApartment::enter();

    let handler = match open_handler(kind) {
        Ok(handler) => handler,
        Err(VolumeCacheStatus::Empty) => {
            return Ok(result(VolumeCachePurgeStatus::NothingToPurge, 0, 0));
        }
        Err(VolumeCacheStatus::NeedsAdmin) => {
            return Ok(result(VolumeCachePurgeStatus::NeedsAdmin, 0, 0));
        }
        Err(VolumeCacheStatus::Failed) => {
            return Ok(result(VolumeCachePurgeStatus::Failed, 0, 0));
        }
        Err(_) => return Ok(result(VolumeCachePurgeStatus::Unavailable, 0, 0)),
    };
    let (guard, callback) = make_callback(should_cancel);
    let before = match space_used(&handler, &callback) {
        Ok(0) => return Ok(result(VolumeCachePurgeStatus::NothingToPurge, 0, 0)),
        Ok(bytes) => bytes,
        Err(VolumeCacheStatus::Cancelled) => {
            return Ok(result(VolumeCachePurgeStatus::Cancelled, 0, 0));
        }
        Err(VolumeCacheStatus::NeedsAdmin) => {
            return Ok(result(VolumeCachePurgeStatus::NeedsAdmin, 0, 0));
        }
        Err(VolumeCacheStatus::Failed) => {
            return Ok(result(VolumeCachePurgeStatus::Failed, 0, 0));
        }
        Err(_) => return Ok(result(VolumeCachePurgeStatus::Unavailable, 0, 0)),
    };
    if should_cancel() {
        return Ok(result(VolumeCachePurgeStatus::Cancelled, 0, before));
    }

    // SAFETY: `handler.cache` and `callback` are live COM interfaces for the duration of Purge.
    let hr = unsafe {
        (Interface::vtable(&handler.cache).Purge)(
            Interface::as_raw(&handler.cache),
            before,
            Interface::as_raw(&callback),
        )
    };
    drop(handler);
    drop(guard);
    let cancelled = hr == E_ABORT;
    if is_access_denied(hr) {
        return Ok(result(VolumeCachePurgeStatus::NeedsAdmin, 0, before));
    }

    let after = match measure(kind, &|| false) {
        Ok(bytes) => Some(bytes),
        Err(VolumeCacheStatus::Empty) => Some(0),
        Err(_) => None,
    };
    let (mut status, released, remaining) = purge_status(before, after);
    if cancelled {
        status = VolumeCachePurgeStatus::Cancelled;
    } else if hr.is_err() && status != VolumeCachePurgeStatus::Completed {
        status = VolumeCachePurgeStatus::Failed;
    }
    Ok(result(status, released, remaining))
}

/// Create a native Windows System Restore point via `SRSetRestorePointW`.
/// Requires administrator privileges.
pub fn create_restore_point(description: &str) -> Result<RestorePointOutcome, PlatformError> {
    if !crate::windows::is_elevated_windows() {
        return Err(PlatformError::ElevationRequired(
            "Administrator privileges are required to create a Windows System Restore point."
                .to_string(),
        ));
    }
    let mut text = [0u16; 256];
    for (slot, ch) in text.iter_mut().zip(description.encode_utf16().take(63)) {
        *slot = ch;
    }
    let info = RESTOREPOINTINFOW {
        dwEventType: BEGIN_SYSTEM_CHANGE,
        dwRestorePtType: MODIFY_SETTINGS,
        llSequenceNumber: 0,
        szDescription: text,
    };
    let mut status = STATEMGRSTATUS::default();
    // SAFETY: `info` and `status` are valid stack structs matching Win32 SRSetRestorePointW.
    let ok = unsafe { SRSetRestorePointW(&info, &mut status) }.as_bool();
    if !ok {
        return Ok(RestorePointOutcome::NotCreated);
    }
    let end = RESTOREPOINTINFOW {
        dwEventType: END_SYSTEM_CHANGE,
        dwRestorePtType: RESTOREPOINTINFO_TYPE(0),
        llSequenceNumber: status.llSequenceNumber,
        ..Default::default()
    };
    let mut end_status = STATEMGRSTATUS::default();
    // SAFETY: Closes the restore-point sequence opened above with valid stack structs.
    let _ = unsafe { SRSetRestorePointW(&end, &mut end_status) };
    Ok(RestorePointOutcome::Created)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_names_are_unique() {
        let mut names: Vec<_> = VolumeCacheKind::ALL
            .iter()
            .map(|k| k.handler_name())
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), VolumeCacheKind::ALL.len());
    }

    #[test]
    fn servicing_kinds_require_admin() {
        assert!(VolumeCacheKind::UpdateCleanup.requires_admin());
        assert!(VolumeCacheKind::PreviousInstallations.requires_admin());
        assert!(!VolumeCacheKind::InternetCache.requires_admin());
    }

    #[test]
    fn estimate_only_reports_bytes_when_ready() {
        let est = VolumeCacheEstimate::with_status(
            VolumeCacheKind::InternetCache,
            VolumeCacheStatus::Failed,
            42,
        );
        assert!(!est.available);
        assert_eq!(est.bytes, 0);
        let est = VolumeCacheEstimate::with_status(
            VolumeCacheKind::UpdateCleanup,
            VolumeCacheStatus::NeedsAdmin,
            0,
        );
        assert!(est.needs_admin);
        assert!(!est.available);
    }

    #[test]
    fn purge_status_reports_verified_bytes_only() {
        assert_eq!(
            purge_status(100, Some(0)),
            (VolumeCachePurgeStatus::Completed, 100, 0)
        );
        assert_eq!(
            purge_status(100, Some(40)),
            (VolumeCachePurgeStatus::Partial, 60, 40)
        );
        assert_eq!(
            purge_status(100, Some(100)),
            (VolumeCachePurgeStatus::Failed, 0, 100)
        );
        assert_eq!(
            purge_status(100, None),
            (VolumeCachePurgeStatus::Partial, 0, 100)
        );
    }
}
