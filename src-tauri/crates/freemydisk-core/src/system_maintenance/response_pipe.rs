//! Channel for the elevated helper's response.
//!
//! The helper used to write its response to a file in %TEMP% whose path the
//! unelevated app chose. A process running as the user could plant a link at
//! that path and have the administrator process write somewhere else. A named
//! pipe created by the app first (and only once) needs no file system path:
//! the helper can only connect to it and write.

/// Prefix every response pipe name starts with. The helper refuses others.
pub const PIPE_PREFIX: &str = r"\\.\pipe\freemydisk-elev-";

/// A one-instance inbound pipe the elevated helper writes its response to.
#[cfg(target_os = "windows")]
pub struct ResponsePipe {
    name: String,
    reader: std::thread::JoinHandle<Vec<u8>>,
}

#[cfg(target_os = "windows")]
impl ResponsePipe {
    /// Creates the pipe under a random name and starts waiting for the helper.
    pub fn create() -> std::io::Result<Self> {
        use std::io::Read;
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND,
        };
        use windows_sys::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_BYTE, PIPE_WAIT,
        };

        let name = format!("{}{}", PIPE_PREFIX, uuid::Uuid::new_v4());
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // FILE_FLAG_FIRST_PIPE_INSTANCE: fails if another process already
        // created this name, so the pipe cannot be squatted.
        let handle = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                64 * 1024,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let mut pipe = unsafe { std::fs::File::from_raw_handle(handle as _) };

        let reader = std::thread::spawn(move || {
            const ERROR_NO_DATA: u32 = 232;
            const ERROR_PIPE_CONNECTED: u32 = 535;
            // ERROR_PIPE_CONNECTED: the writer connected before this call.
            // ERROR_NO_DATA: it also already closed; what it wrote is still buffered.
            let connected = unsafe {
                ConnectNamedPipe(pipe.as_raw_handle() as _, std::ptr::null_mut()) != 0
                    || matches!(GetLastError(), ERROR_PIPE_CONNECTED | ERROR_NO_DATA)
            };
            let mut data = Vec::new();
            if connected {
                let mut buf = [0u8; 4096];
                // The writer closing its end ends the read (ERROR_BROKEN_PIPE).
                while let Ok(n) = pipe.read(&mut buf) {
                    if n == 0 || data.len() > 1024 * 1024 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
            }
            data
        });

        Ok(Self { name, reader })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns what the helper wrote. Call after the helper process has ended:
    /// if it never connected (the UAC prompt was cancelled), the wait is ended
    /// by connecting once from here, and the response is empty.
    pub fn finish(self) -> Vec<u8> {
        if !self.reader.is_finished() {
            let _ = std::fs::OpenOptions::new().write(true).open(&self.name);
        }
        self.reader.join().unwrap_or_default()
    }
}

/// True for a name made by [`ResponsePipe::create`]: the prefix and a UUID.
pub fn is_response_pipe_name(name: &str) -> bool {
    name.strip_prefix(PIPE_PREFIX)
        .is_some_and(|id| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
}

#[cfg(test)]
mod tests {
    use super::is_response_pipe_name;

    #[test]
    fn only_response_pipe_names_are_accepted() {
        assert!(is_response_pipe_name(
            r"\\.\pipe\freemydisk-elev-0f8b1c2a-3d4e-4f50-8a6b-7c8d9e0f1a2b"
        ));
        assert!(!is_response_pipe_name(r"C:\Windows\System32\x.json"));
        assert!(!is_response_pipe_name(r"\\.\pipe\other"));
        assert!(!is_response_pipe_name(
            r"\\.\pipe\freemydisk-elev-..\..\..\Windows\System32\drivers"
        ));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn the_response_written_to_the_pipe_is_read() {
        use std::io::Write;
        let pipe = super::ResponsePipe::create().unwrap();
        let mut w = std::fs::OpenOptions::new()
            .write(true)
            .open(pipe.name())
            .unwrap();
        w.write_all(br#"{"success":true,"message":"ok"}"#).unwrap();
        drop(w);
        assert_eq!(pipe.finish(), br#"{"success":true,"message":"ok"}"#);

        // Nobody connects: finish still returns, with nothing.
        let empty = super::ResponsePipe::create().unwrap();
        assert!(empty.finish().is_empty());
    }
}
