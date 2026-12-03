//! Starting command line tools without a console window.

/// A `Command` for `program` that opens no console window on Windows.
/// The app has no console of its own, so without this flag every tool it
/// starts (rustup, conda, ...) flashes a window.
pub fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
