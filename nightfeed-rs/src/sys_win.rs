//! Windows OS integration: single-instance mutex, Launch-on-Startup registry key,
//! and Crash Watchdog (`session.lock` + `NightfeedCrashRestart` scheduled task).

use crate::store::{app_data_dir, append_log};
use std::fs;
use std::path::PathBuf;

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;

fn session_lock_path() -> PathBuf {
    app_data_dir().join("session.lock")
}

/// Holds a Windows named mutex so two copies of Nightfeed cannot run at the same time.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: isize,
}

impl SingleInstanceGuard {
    #[cfg(windows)]
    pub fn acquire() -> Option<Self> {
        extern "system" {
            fn CreateMutexW(
                lp_mutex_attributes: *mut std::ffi::c_void,
                b_initial_owner: i32,
                lp_name: *const u16,
            ) -> isize;
            fn GetLastError() -> u32;
            fn CloseHandle(h_object: isize) -> i32;
        }
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let name: Vec<u16> = std::ffi::OsStr::new("Local\\NightfeedRustSingleInstance")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let h = unsafe { CreateMutexW(std::ptr::null_mut(), 1, name.as_ptr()) };
        if h == 0 {
            return Some(Self { handle: 0 });
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(h);
            }
            return None;
        }
        Some(Self { handle: h })
    }

    #[cfg(not(windows))]
    pub fn acquire() -> Option<Self> {
        Some(Self {})
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.handle != 0 {
            extern "system" {
                fn CloseHandle(h_object: isize) -> i32;
            }
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Write current PID to `%APPDATA%\Nightfeed\session.lock` for the crash watchdog.
pub fn write_session_lock() {
    let dir = app_data_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(session_lock_path(), std::process::id().to_string());
}

/// Remove `session.lock` on graceful exit so the crash watchdog knows we exited cleanly.
pub fn clear_session_lock() {
    let _ = fs::remove_file(session_lock_path());
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit: i32, process_id: u32) -> isize;
        fn GetExitCodeProcess(h_process: isize, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h == 0 {
        return false;
    }
    let mut code: u32 = 0;
    let ok = unsafe { GetExitCodeProcess(h, &mut code) };
    unsafe {
        CloseHandle(h);
    }
    ok != 0 && code == STILL_ACTIVE
}

#[cfg(not(windows))]
fn is_pid_alive(_pid: u32) -> bool {
    false
}

/// Invoked when Nightfeed is started with `--crash-watchdog` by Task Scheduler.
/// If `session.lock` exists and the recorded PID is dead, relaunches Nightfeed detached.
pub fn run_crash_watchdog_check() {
    let Ok(raw) = fs::read_to_string(session_lock_path()) else {
        return;
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return;
    };
    if is_pid_alive(pid) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        append_log(
            "watchdog",
            &format!("Detected unexpected exit (PID {} dead) — relaunching Nightfeed", pid),
        );
        let mut cmd = std::process::Command::new(exe);
        #[cfg(windows)]
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
        let _ = cmd.spawn();
    }
}

/// Register or unregister Nightfeed under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn sync_launch_on_startup(enabled: bool) {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if enabled {
            let val = format!("\"{}\"", exe.display());
            let _ = std::process::Command::new("reg.exe")
                .args(["add", key, "/v", "Nightfeed", "/t", "REG_SZ", "/d", &val, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        } else {
            let _ = std::process::Command::new("reg.exe")
                .args(["delete", key, "/v", "Nightfeed", "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }
    #[cfg(not(windows))]
    let _ = enabled;
}

/// Register or delete the `NightfeedCrashRestart` current-user Task Scheduler watchdog.
pub fn sync_crash_watchdog(enabled: bool) {
    #[cfg(windows)]
    {
        let task_name = "NightfeedCrashRestart";
        if !enabled {
            let _ = std::process::Command::new("schtasks.exe")
                .args(["/Delete", "/TN", task_name, "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let tr = format!("\"{}\" --crash-watchdog", exe.display());
        let _ = std::process::Command::new("schtasks.exe")
            .args([
                "/Create",
                "/F",
                "/SC",
                "MINUTE",
                "/MO",
                "1",
                "/TN",
                task_name,
                "/TR",
                &tr,
                "/RL",
                "LIMITED",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    #[cfg(not(windows))]
    let _ = enabled;
}
