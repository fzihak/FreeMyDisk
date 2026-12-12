//! Fast whole-volume NTFS layout scanner using Win32 `FSCTL_QUERY_FILE_LAYOUT`.
//!
//! Adapted from MangoDisk (`mangodisk-platform/src/windows/file_layout`, GPL-3.0-only,
//! Copyright (C) harry0703) for DiskSpace (GPL-3.0).
//!
//! Only runs for a complete NTFS volume root (`C:\`, `E:\`, `G:\`) when the process
//! can open a read-only volume handle (typically elevated). For non-NTFS volumes
//! (e.g. ReFS Dev Drive), subdirectories, or non-elevated runs, returns `Ok(None)`
//! so the caller transparently falls back to Win32 `FindFirstFileExW` traversal.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{c_void, OsString};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_HANDLE_EOF, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetVolumeInformationW, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{
    FILE_LAYOUT_ENTRY, FILE_LAYOUT_NAME_ENTRY_DOS, FILE_LAYOUT_NAME_ENTRY_PRIMARY,
    FSCTL_QUERY_FILE_LAYOUT, QUERY_FILE_LAYOUT_FILTER_TYPE_NONE, QUERY_FILE_LAYOUT_INCLUDE_NAMES,
    QUERY_FILE_LAYOUT_INCLUDE_STREAMS,
    QUERY_FILE_LAYOUT_INCLUDE_STREAMS_WITH_NO_CLUSTERS_ALLOCATED, QUERY_FILE_LAYOUT_INPUT,
    QUERY_FILE_LAYOUT_OUTPUT, QUERY_FILE_LAYOUT_RESTART,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const OUTPUT_BUFFER_BYTES: usize = 8 * 1024 * 1024;
const NTFS_DATA_ATTRIBUTE: u32 = 0x80;
const SUPPORTED_FILE_LAYOUT_VERSION: u32 = 1;
const SUPPORTED_STREAM_LAYOUT_VERSION: u32 = 1;
const RESERVED_NTFS_RECORD_COUNT: u64 = 24;
const FILE_REFERENCE_NUMBER_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
const MAX_NAME_CHAIN_LENGTH: usize = 4_096;
const MAX_STREAM_CHAIN_LENGTH: usize = 4_096;
const MAX_DIRECTORY_RECORDS: usize = 3_000_000;
const MAX_LAYOUT_ENTRIES: u64 = 12_000_000;
const MAX_DIRECT_FILES_PER_DIR: usize = 160;

#[derive(Debug, Clone)]
pub struct LayoutDirectorySummary {
    pub file_id: u64,
    pub parent_id: u64,
    pub name: String,
    pub path: PathBuf,
    pub depth: usize,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub is_link: bool,
}

#[derive(Debug, Clone)]
pub struct LayoutDirectFile {
    pub name: String,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct NtfsVolumeLayout {
    pub root_id: u64,
    pub directories: HashMap<u64, LayoutDirectorySummary>,
    pub children_by_parent: HashMap<u64, Vec<u64>>,
    pub direct_files: HashMap<u64, Vec<LayoutDirectFile>>,
    pub page_count: u64,
    pub entry_count: u64,
}

struct VolumePaths {
    device: String,
    root: PathBuf,
}

impl VolumePaths {
    fn from_scan_root(scan_root: &Path) -> Option<Self> {
        let mut components = scan_root.components();
        let Component::Prefix(prefix) = components.next()? else {
            return None;
        };
        let drive = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return None,
        };
        if !matches!(components.next(), Some(Component::RootDir)) {
            return None;
        }
        if components.next().is_some() {
            return None;
        }
        let letter = char::from(drive).to_ascii_uppercase();
        Some(Self {
            device: format!(r"\\.\{letter}:"),
            root: PathBuf::from(format!(r"{letter}:\")),
        })
    }
}

struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn open_volume(device: &str) -> io::Result<Self> {
        let wide: Vec<u16> = device.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` is NUL-terminated; all parameters match Win32 `CreateFileW` contract.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn open_directory(path: &Path) -> io::Result<Self> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is NUL-terminated; `FILE_FLAG_BACKUP_SEMANTICS` allows opening a directory.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
            // SAFETY: Handle was returned by `CreateFileW` and is closed exactly once on Drop.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct AlignedBuffer {
    words: Vec<u64>,
}

impl AlignedBuffer {
    fn new(bytes: usize) -> Self {
        Self {
            words: vec![0u64; bytes.div_ceil(size_of::<u64>())],
        }
    }

    fn as_mut_ptr(&mut self) -> *mut c_void {
        self.words.as_mut_ptr().cast()
    }

    fn capacity_bytes(&self) -> usize {
        self.words.len() * size_of::<u64>()
    }

    fn as_bytes(&self, initialized_bytes: usize) -> Option<&[u8]> {
        if initialized_bytes > self.capacity_bytes() {
            return None;
        }
        // SAFETY: `words` is a valid contiguous allocation of `capacity_bytes() >= initialized_bytes` bytes.
        Some(unsafe {
            std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), initialized_bytes)
        })
    }
}

/// # Safety
/// Implement only for fixed-layout `#[repr(C)]` types whose fields accept any bit pattern.
// SAFETY: Trait contract documented above; all impls are #[repr(C)] POD integer structs.
unsafe trait RawLayoutValue: Copy {}

fn read_copy<T: RawLayoutValue>(bytes: &[u8], offset: usize) -> Option<T> {
    let end = offset.checked_add(size_of::<T>())?;
    let source = bytes.get(offset..end)?;
    // SAFETY: `source` has exact length `size_of::<T>()` and `T: RawLayoutValue` accepts any bit pattern.
    Some(unsafe { ptr::read_unaligned(source.as_ptr().cast::<T>()) })
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FileLayoutNameHeader {
    next_name_offset: u32,
    flags: u32,
    parent_file_reference_number: u64,
    file_name_length: u32,
    _reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StreamLayoutHeader {
    version: u32,
    next_stream_offset: u32,
    _flags: u32,
    _extent_information_offset: u32,
    allocation_size: i64,
    end_of_file: i64,
    _stream_information_offset: u32,
    attribute_type_code: u32,
    _attribute_flags: u32,
    stream_identifier_length: u32,
}

// SAFETY: All fields are plain integer primitives matching the Windows kernel ABI.
unsafe impl RawLayoutValue for QUERY_FILE_LAYOUT_OUTPUT {}
// SAFETY: All fields are plain integer primitives matching the Windows kernel ABI.
unsafe impl RawLayoutValue for FILE_LAYOUT_ENTRY {}
// SAFETY: All fields are plain integer primitives matching the Windows kernel ABI.
unsafe impl RawLayoutValue for FileLayoutNameHeader {}
// SAFETY: All fields are plain integer primitives matching the Windows kernel ABI.
unsafe impl RawLayoutValue for StreamLayoutHeader {}

fn is_ntfs_volume(volume_root: &Path) -> bool {
    let root: Vec<u16> = volume_root
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut fs_name = [0u16; 64];
    // SAFETY: `root` is NUL-terminated and `fs_name` buffer length matches `fs_name.len()`.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return false;
    }
    let len = fs_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name.len());
    OsString::from_wide(&fs_name[..len])
        .to_string_lossy()
        .eq_ignore_ascii_case("ntfs")
}

fn directory_file_id(path: &Path) -> io::Result<u64> {
    let handle = OwnedHandle::open_directory(path)?;
    // SAFETY: `BY_HANDLE_FILE_INFORMATION` is a plain C struct.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `handle.raw()` is a valid open directory handle.
    if unsafe { GetFileInformationByHandle(handle.raw(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow))
}

fn is_remote_placeholder_attributes(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

fn is_reserved_ntfs_record(file_reference_number: u64) -> bool {
    (file_reference_number & FILE_REFERENCE_NUMBER_MASK) < RESERVED_NTFS_RECORD_COUNT
}

fn checked_relative_offset(base: usize, relative: usize, len: usize) -> Result<usize, String> {
    let offset = base
        .checked_add(relative)
        .ok_or_else(|| "layout_offset_overflow".to_string())?;
    if relative == 0 || offset >= len {
        return Err("layout_offset_out_of_bounds".to_string());
    }
    Ok(offset)
}

fn read_utf16_os(bytes: &[u8], offset: usize, byte_len: usize) -> Option<OsString> {
    if byte_len % 2 != 0 {
        return None;
    }
    let end = offset.checked_add(byte_len)?;
    let raw = bytes.get(offset..end)?;
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if units.contains(&0) {
        return None;
    }
    Some(OsString::from_wide(&units))
}

fn is_single_path_component(name: &OsString) -> bool {
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

struct FileNameLink {
    parent_id: u64,
    name: OsString,
}

fn read_long_names(
    bytes: &[u8],
    file_offset: usize,
    relative_offset: usize,
) -> Result<Vec<FileNameLink>, String> {
    if relative_offset == 0 {
        return Ok(Vec::new());
    }
    if relative_offset < size_of::<FILE_LAYOUT_ENTRY>() {
        return Err("layout_name_offset_overlaps_entry".to_string());
    }
    let mut result = Vec::new();
    let mut name_offset = checked_relative_offset(file_offset, relative_offset, bytes.len())?;
    for _ in 0..MAX_NAME_CHAIN_LENGTH {
        let entry = read_copy::<FileLayoutNameHeader>(bytes, name_offset)
            .ok_or_else(|| "layout_name_truncated".to_string())?;
        let name_start = name_offset
            .checked_add(size_of::<FileLayoutNameHeader>())
            .ok_or_else(|| "layout_name_overflow".to_string())?;
        let name = read_utf16_os(bytes, name_start, entry.file_name_length as usize)
            .ok_or_else(|| "layout_name_invalid".to_string())?;
        if (entry.flags & FILE_LAYOUT_NAME_ENTRY_DOS == 0
            || entry.flags & FILE_LAYOUT_NAME_ENTRY_PRIMARY != 0)
            && name != "."
            && name != ".."
        {
            if !is_single_path_component(&name) {
                return Err("layout_name_is_not_a_component".to_string());
            }
            result.push(FileNameLink {
                parent_id: entry.parent_file_reference_number,
                name,
            });
        }
        if entry.next_name_offset == 0 {
            return Ok(result);
        }
        let min_next = size_of::<FileLayoutNameHeader>()
            .checked_add(entry.file_name_length as usize)
            .ok_or_else(|| "layout_name_overflow".to_string())?;
        if (entry.next_name_offset as usize) < min_next {
            return Err("layout_next_name_offset_overlaps_entry".to_string());
        }
        name_offset =
            checked_relative_offset(name_offset, entry.next_name_offset as usize, bytes.len())?;
    }
    Err("layout_name_chain_limit_exceeded".to_string())
}

fn read_default_data_size(
    bytes: &[u8],
    file_offset: usize,
    relative_offset: usize,
) -> Result<(u64, u64), String> {
    if relative_offset == 0 {
        return Ok((0, 0));
    }
    if relative_offset < size_of::<FILE_LAYOUT_ENTRY>() {
        return Err("layout_stream_offset_overlaps_entry".to_string());
    }
    let mut stream_offset = checked_relative_offset(file_offset, relative_offset, bytes.len())?;
    for _ in 0..MAX_STREAM_CHAIN_LENGTH {
        let stream = read_copy::<StreamLayoutHeader>(bytes, stream_offset)
            .ok_or_else(|| "layout_stream_truncated".to_string())?;
        if stream.version != SUPPORTED_STREAM_LAYOUT_VERSION {
            return Err(format!(
                "unsupported_stream_layout_version:{}",
                stream.version
            ));
        }
        let id_len = stream.stream_identifier_length as usize;
        let id_start = stream_offset
            .checked_add(size_of::<StreamLayoutHeader>())
            .ok_or_else(|| "layout_stream_overflow".to_string())?;
        let id_end = id_start
            .checked_add(id_len)
            .ok_or_else(|| "layout_stream_overflow".to_string())?;
        if id_len % 2 != 0 || bytes.get(id_start..id_end).is_none() {
            return Err("layout_stream_identifier_invalid".to_string());
        }
        if stream.attribute_type_code == NTFS_DATA_ATTRIBUTE && stream.stream_identifier_length == 0
        {
            if stream.end_of_file < 0 || stream.allocation_size < 0 {
                return Err("layout_stream_negative_size".to_string());
            }
            return Ok((stream.end_of_file as u64, stream.allocation_size as u64));
        }
        if stream.next_stream_offset == 0 {
            return Ok((0, 0));
        }
        let min_next = size_of::<StreamLayoutHeader>()
            .checked_add(id_len)
            .ok_or_else(|| "layout_stream_overflow".to_string())?;
        if (stream.next_stream_offset as usize) < min_next {
            return Err("layout_next_stream_offset_overlaps_entry".to_string());
        }
        stream_offset = checked_relative_offset(
            stream_offset,
            stream.next_stream_offset as usize,
            bytes.len(),
        )?;
    }
    Err("layout_stream_chain_limit_exceeded".to_string())
}

struct RawDirNode {
    parent_id: u64,
    name: OsString,
    is_link: bool,
    is_internal: bool,
}

#[derive(Default, Clone, Copy)]
struct RawTotals {
    logical_bytes: u64,
    allocated_bytes: u64,
    file_count: u64,
    dir_count: u64,
}

/// Attempts a fast whole-volume NTFS scan via `FSCTL_QUERY_FILE_LAYOUT`.
///
/// Returns `Ok(None)` when the path is not an NTFS volume root, when the process lacks
/// volume-handle access (not elevated), or when `FSCTL_QUERY_FILE_LAYOUT` fails so the
/// caller can fall back cleanly to Win32 `FindFirstFileExW` traversal.
/// Returns `Err("cancelled")` only when `is_cancelled()` triggers.
pub fn try_scan_ntfs_volume_layout<C, P>(
    root: &Path,
    max_depth: usize,
    is_cancelled: &C,
    on_progress: &P,
) -> Result<Option<NtfsVolumeLayout>, String>
where
    C: Fn() -> bool + Sync,
    P: Fn(u64, u64) + Sync,
{
    let Some(volume) = VolumePaths::from_scan_root(root) else {
        return Ok(None);
    };
    if !is_ntfs_volume(&volume.root) {
        return Ok(None);
    }
    let Ok(volume_handle) = OwnedHandle::open_volume(&volume.device) else {
        return Ok(None);
    };
    let Ok(root_id) = directory_file_id(&volume.root) else {
        return Ok(None);
    };
    let root_id_masked = root_id & FILE_REFERENCE_NUMBER_MASK;

    // SAFETY: `QUERY_FILE_LAYOUT_INPUT` is a plain Win32 C struct where all-zero bytes are valid.
    let mut input: QUERY_FILE_LAYOUT_INPUT = unsafe { std::mem::zeroed() };
    input.Anonymous.FilterEntryCount = 0;
    input.Flags = QUERY_FILE_LAYOUT_RESTART
        | QUERY_FILE_LAYOUT_INCLUDE_NAMES
        | QUERY_FILE_LAYOUT_INCLUDE_STREAMS
        | QUERY_FILE_LAYOUT_INCLUDE_STREAMS_WITH_NO_CLUSTERS_ALLOCATED;
    input.FilterType = QUERY_FILE_LAYOUT_FILTER_TYPE_NONE;

    let mut buffer = AlignedBuffer::new(OUTPUT_BUFFER_BYTES);
    let mut raw_dirs: HashMap<u64, RawDirNode> = HashMap::new();
    let mut totals: HashMap<u64, RawTotals> = HashMap::new();
    // Retain direct files only up to a small cap per directory; later pruned to depth < max_depth.
    let mut raw_files: HashMap<u64, Vec<LayoutDirectFile>> = HashMap::new();
    let mut page_count = 0u64;
    let mut entry_count = 0u64;
    let mut total_bytes_seen = 0u64;

    loop {
        if is_cancelled() {
            return Err("cancelled".to_string());
        }
        let mut returned = 0u32;
        // SAFETY: `volume_handle.raw()` is open; `input` and `buffer` match exact Win32 ABI sizes.
        let ok = unsafe {
            DeviceIoControl(
                volume_handle.raw(),
                FSCTL_QUERY_FILE_LAYOUT,
                ptr::from_ref(&input).cast(),
                size_of::<QUERY_FILE_LAYOUT_INPUT>() as u32,
                buffer.as_mut_ptr(),
                buffer.capacity_bytes() as u32,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            // SAFETY: Immediately retrieves last Win32 error from failed `DeviceIoControl`.
            let err = unsafe { GetLastError() };
            if err == ERROR_HANDLE_EOF {
                break;
            }
            return Ok(None);
        }
        let Some(page) = buffer.as_bytes(returned as usize) else {
            return Ok(None);
        };
        if page.is_empty() {
            return Ok(None);
        }
        page_count = page_count.saturating_add(1);

        let Some(output) = read_copy::<QUERY_FILE_LAYOUT_OUTPUT>(page, 0) else {
            return Ok(None);
        };
        if output.FileEntryCount == 0 {
            return Ok(None);
        }
        let mut offset = output.FirstFileOffset as usize;
        if offset < size_of::<QUERY_FILE_LAYOUT_OUTPUT>() {
            return Ok(None);
        }

        for idx in 0..output.FileEntryCount {
            if is_cancelled() {
                return Err("cancelled".to_string());
            }
            if entry_count >= MAX_LAYOUT_ENTRIES {
                return Ok(None);
            }
            let Some(file) = read_copy::<FILE_LAYOUT_ENTRY>(page, offset) else {
                return Ok(None);
            };
            if file.Version != SUPPORTED_FILE_LAYOUT_VERSION {
                return Ok(None);
            }
            let is_last = idx + 1 == output.FileEntryCount;
            let next_offset = if is_last {
                None
            } else {
                if (file.NextFileOffset as usize) < size_of::<FILE_LAYOUT_ENTRY>() {
                    return Ok(None);
                }
                match checked_relative_offset(offset, file.NextFileOffset as usize, page.len()) {
                    Ok(n) => Some(n),
                    Err(_) => return Ok(None),
                }
            };
            let entry_bytes = next_offset.map_or(page, |end| &page[..end]);
            let frn = file.FileReferenceNumber & FILE_REFERENCE_NUMBER_MASK;
            let is_dir = (file.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
            let is_reparse = (file.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
            let is_remote = is_remote_placeholder_attributes(file.FileAttributes);
            let is_internal = is_reserved_ntfs_record(frn);

            if is_dir {
                if let Ok(names) =
                    read_long_names(entry_bytes, offset, file.FirstNameOffset as usize)
                {
                    if let Some(first) = names.into_iter().next() {
                        if !raw_dirs.contains_key(&frn) && raw_dirs.len() >= MAX_DIRECTORY_RECORDS {
                            return Ok(None);
                        }
                        raw_dirs.entry(frn).or_insert(RawDirNode {
                            parent_id: first.parent_id & FILE_REFERENCE_NUMBER_MASK,
                            name: first.name,
                            is_link: is_reparse || is_remote,
                            is_internal,
                        });
                    }
                }
            } else if !is_internal && !is_reparse && !is_remote {
                let (logical, allocated) =
                    read_default_data_size(entry_bytes, offset, file.FirstStreamOffset as usize)
                        .unwrap_or_default();
                let effective_size = if allocated > 0 { allocated } else { logical };
                total_bytes_seen = total_bytes_seen.saturating_add(effective_size);
                if let Ok(names) =
                    read_long_names(entry_bytes, offset, file.FirstNameOffset as usize)
                {
                    for link in names {
                        let parent_frn = link.parent_id & FILE_REFERENCE_NUMBER_MASK;
                        let slot = totals.entry(parent_frn).or_default();
                        slot.logical_bytes = slot.logical_bytes.saturating_add(logical);
                        slot.allocated_bytes = slot.allocated_bytes.saturating_add(effective_size);
                        slot.file_count = slot.file_count.saturating_add(1);

                        // Keep only large direct files for near-root display (trimmed by depth below).
                        if effective_size > 0 {
                            let list = raw_files.entry(parent_frn).or_default();
                            if list.len() < MAX_DIRECT_FILES_PER_DIR {
                                list.push(LayoutDirectFile {
                                    name: link.name.to_string_lossy().into_owned(),
                                    logical_bytes: logical,
                                    allocated_bytes: effective_size,
                                });
                            } else if let Some((min_idx, min_item)) = list
                                .iter()
                                .enumerate()
                                .min_by_key(|(_, f)| f.allocated_bytes)
                            {
                                if effective_size > min_item.allocated_bytes {
                                    list[min_idx] = LayoutDirectFile {
                                        name: link.name.to_string_lossy().into_owned(),
                                        logical_bytes: logical,
                                        allocated_bytes: effective_size,
                                    };
                                }
                            }
                        }
                    }
                }
            }

            entry_count = entry_count.saturating_add(1);
            if let Some(n) = next_offset {
                offset = n;
            } else {
                break;
            }
        }

        on_progress(entry_count, total_bytes_seen);
        input.Flags &= !QUERY_FILE_LAYOUT_RESTART;
    }

    // Build parent -> children graph and resolve reachable non-link directories from root_id.
    let mut children_map: HashMap<u64, Vec<u64>> = HashMap::new();
    for (&dir_id, node) in &raw_dirs {
        if dir_id == root_id_masked || node.is_internal {
            continue;
        }
        children_map.entry(node.parent_id).or_default().push(dir_id);
    }

    let mut depth_map: HashMap<u64, usize> = HashMap::new();
    let mut path_map: HashMap<u64, PathBuf> = HashMap::new();
    let mut bfs_order: Vec<u64> = Vec::with_capacity(raw_dirs.len() + 1);
    let mut queue: VecDeque<u64> = VecDeque::new();
    let mut visited: HashSet<u64> = HashSet::new();

    depth_map.insert(root_id_masked, 0);
    path_map.insert(root_id_masked, volume.root.clone());
    visited.insert(root_id_masked);
    queue.push_back(root_id_masked);

    while let Some(curr) = queue.pop_front() {
        if is_cancelled() {
            return Err("cancelled".to_string());
        }
        bfs_order.push(curr);
        let curr_depth = depth_map[&curr];
        let curr_path = path_map[&curr].clone();
        if let Some(kids) = children_map.get(&curr) {
            for &kid in kids {
                if !visited.insert(kid) {
                    continue;
                }
                let Some(node) = raw_dirs.get(&kid) else {
                    continue;
                };
                // Skip NTFS system metadata folders that normal Win32 scans also omit
                let kid_name = node.name.to_string_lossy();
                if kid_name.eq_ignore_ascii_case("System Volume Information")
                    || kid_name.eq_ignore_ascii_case("$Recycle.Bin")
                {
                    continue;
                }
                let kid_path = curr_path.join(&node.name);
                depth_map.insert(kid, curr_depth + 1);
                path_map.insert(kid, kid_path);
                if !node.is_link {
                    queue.push_back(kid);
                }
            }
        }
    }

    // Bottom-up post-order aggregation (reverse BFS order guarantees every child precedes its parent).
    for &dir_id in bfs_order.iter().rev() {
        if dir_id == root_id_masked {
            continue;
        }
        let Some(node) = raw_dirs.get(&dir_id) else {
            continue;
        };
        let child_totals = totals.get(&dir_id).copied().unwrap_or_default();
        let parent_slot = totals.entry(node.parent_id).or_default();
        parent_slot.logical_bytes = parent_slot
            .logical_bytes
            .saturating_add(child_totals.logical_bytes);
        parent_slot.allocated_bytes = parent_slot
            .allocated_bytes
            .saturating_add(child_totals.allocated_bytes);
        parent_slot.file_count = parent_slot
            .file_count
            .saturating_add(child_totals.file_count);
        parent_slot.dir_count = parent_slot
            .dir_count
            .saturating_add(child_totals.dir_count)
            .saturating_add(1);
    }

    // Retain only directories up to `max_depth` and direct files up to `max_depth - 1`
    // so memory footprint stays minimal when returning to `StorageAnalyzer`.
    let mut directories = HashMap::new();
    let mut trimmed_children: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut trimmed_files: HashMap<u64, Vec<LayoutDirectFile>> = HashMap::new();

    for &dir_id in &bfs_order {
        let depth = depth_map[&dir_id];
        if depth > max_depth {
            continue;
        }
        let t = totals.get(&dir_id).copied().unwrap_or_default();
        let (parent_id, name, is_link) = if dir_id == root_id_masked {
            (
                root_id_masked,
                volume.root.to_string_lossy().into_owned(),
                false,
            )
        } else {
            let node = &raw_dirs[&dir_id];
            (
                node.parent_id,
                node.name.to_string_lossy().into_owned(),
                node.is_link,
            )
        };
        let path = path_map[&dir_id].clone();
        if dir_id != root_id_masked {
            trimmed_children.entry(parent_id).or_default().push(dir_id);
        }
        if depth < max_depth {
            if let Some(files) = raw_files.remove(&dir_id) {
                trimmed_files.insert(dir_id, files);
            }
        }
        directories.insert(
            dir_id,
            LayoutDirectorySummary {
                file_id: dir_id,
                parent_id,
                name,
                path,
                depth,
                logical_bytes: t.logical_bytes,
                allocated_bytes: t.allocated_bytes,
                file_count: t.file_count,
                dir_count: t.dir_count,
                is_link,
            },
        );
    }

    Ok(Some(NtfsVolumeLayout {
        root_id: root_id_masked,
        directories,
        children_by_parent: trimmed_children,
        direct_files: trimmed_files,
        page_count,
        entry_count,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_paths_accepts_only_drive_roots() {
        let root = VolumePaths::from_scan_root(Path::new(r"C:\")).expect("drive root");
        assert_eq!(root.device, r"\\.\C:");
        assert_eq!(root.root, PathBuf::from(r"C:\"));
        assert!(VolumePaths::from_scan_root(Path::new(r"C:\Users")).is_none());
        assert!(VolumePaths::from_scan_root(Path::new(r"\\server\share")).is_none());
    }

    #[test]
    fn reserved_ntfs_records_ignore_sequence_number() {
        assert!(is_reserved_ntfs_record((7u64 << 48) | 5));
        assert!(!is_reserved_ntfs_record((7u64 << 48) | 24));
    }

    #[test]
    fn aligned_buffer_bounds_checked() {
        let buf = AlignedBuffer::new(16);
        assert_eq!(buf.as_bytes(16).map(<[u8]>::len), Some(16));
        assert!(buf.as_bytes(17).is_none());
    }

    #[test]
    fn checked_relative_offset_rejects_zero_and_oob() {
        assert!(checked_relative_offset(0, 0, 100).is_err());
        assert!(checked_relative_offset(90, 10, 100).is_err());
        assert_eq!(checked_relative_offset(10, 20, 100).unwrap(), 30);
    }

    #[test]
    fn read_utf16_os_rejects_odd_length_and_embedded_nul() {
        assert!(read_utf16_os(&[65, 0, 66], 0, 3).is_none());
        assert!(read_utf16_os(&[65, 0, 0, 0, 66, 0], 0, 6).is_none());
        let ok = read_utf16_os(&[65, 0, 66, 0], 0, 4).expect("valid utf16");
        assert_eq!(ok, OsString::from("AB"));
    }

    #[test]
    fn non_ntfs_or_subfolder_returns_none_gracefully() {
        let dir = tempfile::tempdir().unwrap();
        let res = try_scan_ntfs_volume_layout(dir.path(), 3, &|| false, &|_, _| {}).unwrap();
        assert!(res.is_none());
    }
}
