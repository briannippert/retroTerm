//! What is running in a terminal besides its shell.

/// Stands in for a program whose name can't be read.
const UNNAMED: &str = "A program";

/// The program in the foreground of the terminal behind `pty`, or None while
/// `child` (what the terminal was started with) is waiting at its prompt.
/// `login`: `child` is macOS's login(1), and the shell is its child.
#[cfg(unix)]
pub fn foreground(pty: &std::fs::File, child: u32, login: bool) -> Option<String> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor is open for as long as `pty` is borrowed.
    let group = unsafe { libc::tcgetpgrp(pty.as_raw_fd()) };
    // 0 or -1: no foreground group, as once the shell has exited.
    if group <= 0 || group as u32 == child || (login && parent(group) == Some(child)) {
        return None;
    }
    Some(name(group).unwrap_or_else(|| UNNAMED.into()))
}

#[cfg(target_os = "macos")]
fn parent(pid: i32) -> Option<u32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: `info` is a writable buffer of `size` bytes.
    let n =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (n == size).then_some(info.pbi_ppid)
}

/// Only macOS starts shells through login(1).
#[cfg(all(unix, not(target_os = "macos")))]
fn parent(_: i32) -> Option<u32> {
    None
}

#[cfg(target_os = "macos")]
fn name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is writable for the length given.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn name(pid: i32) -> Option<String> {
    let comm = std::fs::read(format!("/proc/{pid}/comm")).ok()?;
    let name = String::from_utf8_lossy(&comm).trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// Windows has no foreground group: any child of the shell counts.
#[cfg(windows)]
pub fn child_of(shell: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: `entry` is a plain struct with its size set, as the calls need,
    // and the snapshot handle is checked before use and closed once.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 && found.is_none() {
            if entry.th32ParentProcessID == shell {
                let exe = &entry.szExeFile;
                let len = exe.iter().position(|&c| c == 0).unwrap_or(exe.len());
                let exe = String::from_utf16_lossy(&exe[..len]);
                let name = exe.strip_suffix(".exe").unwrap_or(&exe);
                found = Some(if name.is_empty() { UNNAMED } else { name }.to_string());
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        found
    }
}

/// Whether a command line starts a shell that waits at a prompt, rather than
/// a program (or a shell running a script or `-c` command).
pub fn is_prompt(program: &str, args: &[String]) -> bool {
    const SHELLS: [&str; 13] = [
        "sh",
        "bash",
        "zsh",
        "fish",
        "dash",
        "ksh",
        "tcsh",
        "csh",
        "nu",
        "elvish",
        "cmd",
        "powershell",
        "pwsh",
    ];
    let name = std::path::Path::new(program)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    SHELLS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
        && args.iter().all(|a| a.starts_with('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_told_from_programs() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_prompt("/bin/bash", &[]));
        assert!(is_prompt("zsh", &args(&["-l"])));
        assert!(!is_prompt("sh", &args(&["build.sh"])));
        assert!(!is_prompt("bash", &args(&["-c", "make"])));
        assert!(!is_prompt("vim", &[]));
    }
}
