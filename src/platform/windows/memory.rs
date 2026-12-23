//! Memory use and cleaning on Windows. See `crate::memory`.

use crate::memory::{self, Usage};
use std::ffi::c_void;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, GetLastError, HANDLE, LUID, NTSTATUS, WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Memory::SetSystemFileCacheSize;
use windows::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32EnumProcesses, K32GetPerformanceInfo, K32GetProcessMemoryInfo,
    PERFORMANCE_INFORMATION, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, PROCESS_ACCESS_RIGHTS,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// Closes the handle when dropped.
struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own the handle and nothing uses it afterwards.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn usage() -> Option<Usage> {
    let mut p = PERFORMANCE_INFORMATION::default();
    let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
    // SAFETY: `p` is a valid, correctly sized out structure.
    if !unsafe { K32GetPerformanceInfo(&mut p, size) }.as_bool() {
        return None;
    }
    let pages = |n: usize| n as u64 * p.PageSize as u64;
    Some(Usage {
        total: pages(p.PhysicalTotal),
        free: pages(p.PhysicalAvailable),
        commit: pages(p.CommitTotal),
        commit_max: pages(p.CommitLimit),
    })
}

fn pids() -> Vec<u32> {
    let mut v = vec![0u32; 2048];
    loop {
        let mut got = 0;
        let size = (v.len() * 4) as u32;
        // SAFETY: the buffer is `size` bytes long.
        if !unsafe { K32EnumProcesses(v.as_mut_ptr(), size, &mut got) }.as_bool() {
            return Vec::new();
        }
        if got < size {
            v.truncate(got as usize / 4);
            v.retain(|p| *p != 0);
            return v;
        }
        v.resize(v.len() * 2, 0);
    }
}

fn open(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<Owned> {
    // SAFETY: plain call; refused processes give an error.
    unsafe { OpenProcess(rights, false, pid) }.ok().map(Owned)
}

/// `chrome.exe`
fn name_of(p: &Owned) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    // SAFETY: `n` is the buffer's length and receives the text's.
    unsafe {
        QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n)
            .ok()?;
    }
    let path = String::from_utf16_lossy(&buf[..n as usize]);
    path.rsplit('\\').next().map(str::to_string)
}

/// RAM only this process uses (what Task Manager shows), or everything it
/// has in memory on Windows versions that don't tell.
fn bytes_of(p: &Owned) -> Option<u64> {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
    let ptr = (&raw mut m).cast::<PROCESS_MEMORY_COUNTERS>();
    let full = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // SAFETY: `m` starts with the smaller structure and is `full` bytes long.
    unsafe {
        if K32GetProcessMemoryInfo(p.0, ptr, full).as_bool() {
            return Some(m.PrivateWorkingSetSize as u64);
        }
        let small = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(p.0, ptr, small)
            .as_bool()
            .then_some(m.WorkingSetSize as u64)
    }
}

pub fn processes() -> Vec<(String, u64)> {
    pids()
        .into_iter()
        .filter_map(|pid| {
            let p = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            Some((name_of(&p)?, bytes_of(&p)?))
        })
        .collect()
}

/// The process whose window is in front.
pub fn front_process() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    // SAFETY: a null window just leaves `pid` at 0.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
    }
    pid
}

/// Clean here and now; returns the areas that failed.
pub fn clean(areas: u32, keep: &[String], skip: u32) -> u32 {
    let system = areas & !memory::APPS != 0;
    if system {
        // Administrators have these rights, but switched off.
        for name in [
            w!("SeProfileSingleProcessPrivilege"),
            w!("SeIncreaseQuotaPrivilege"),
        ] {
            enable(name);
        }
        // Lets the apps area reach Windows' own services too.
        enable(w!("SeDebugPrivilege"));
    }
    let steps: [(u32, &dyn Fn() -> bool); 8] = [
        (memory::APPS, &|| trim_apps(keep, skip)),
        // SAFETY: the documented way to empty the cache (both sizes -1).
        (memory::FILE_CACHE, &|| unsafe {
            SetSystemFileCacheSize(usize::MAX, usize::MAX, 0).is_ok()
        }),
        (memory::WRITES, &flush_drives),
        (memory::MODIFIED, &|| memory_list(3)),
        (memory::STANDBY_LOW, &|| memory_list(5)),
        (memory::STANDBY, &|| memory_list(4)),
        (memory::COMBINE, &combine),
        (memory::REGISTRY, &|| {
            set_system(155, std::ptr::null_mut(), 0)
        }),
    ];
    steps
        .iter()
        .filter(|(bit, run)| areas & bit != 0 && !run())
        .fold(0, |f, (bit, _)| f | bit)
}

fn trim_apps(keep: &[String], skip: u32) -> bool {
    let me = std::process::id();
    let mut any = false;
    for pid in pids() {
        if pid == skip || pid == me {
            continue;
        }
        // Protected and other people's processes just can't be opened.
        let Some(p) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA) else {
            continue;
        };
        if !keep.is_empty() && name_of(&p).is_none_or(|n| memory::is_kept(keep, &n)) {
            continue;
        }
        // SAFETY: a valid handle with the rights the call asks for.
        any |= unsafe { K32EmptyWorkingSet(p.0) }.as_bool();
    }
    any
}

/// Write waiting changes of every fixed drive to the disk.
fn flush_drives() -> bool {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_WRITE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FlushFileBuffers, GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING,
    };
    const FIXED: u32 = 3;
    let mut any = false;
    // SAFETY: plain calls with strings that outlive them; the volume is
    // opened only to flush it.
    unsafe {
        let drives = GetLogicalDrives();
        for i in (0..26u8).filter(|i| drives & (1 << i) != 0) {
            let c = (b'A' + i) as char;
            if GetDriveTypeW(&HSTRING::from(format!("{c}:\\"))) != FIXED {
                continue;
            }
            let vol = CreateFileW(
                &HSTRING::from(format!(r"\\.\{c}:")),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            );
            if let Ok(h) = vol {
                let h = Owned(h);
                any |= FlushFileBuffers(h.0).is_ok();
            }
        }
    }
    any
}

/// `NtSetSystemInformation`: undocumented, but the only way to these areas
/// (Sysinternals' RAMMap uses it too).
fn set_system(class: i32, data: *mut c_void, len: u32) -> bool {
    windows::core::link!("ntdll.dll" "system" fn NtSetSystemInformation(class: i32, data: *mut c_void, len: u32) -> NTSTATUS);
    // SAFETY: callers pass a buffer of `len` bytes in the class's format.
    unsafe { NtSetSystemInformation(class, data, len) }.is_ok()
}

/// SystemMemoryListInformation: 3 writes modified pages, 4 drops the
/// standby list, 5 only its low-priority part.
fn memory_list(mut command: i32) -> bool {
    set_system(80, (&raw mut command).cast(), 4)
}

/// SystemCombinePhysicalMemoryInformation.
fn combine() -> bool {
    #[repr(C)]
    #[derive(Default)]
    struct Combine {
        event: usize,
        combined: usize,
        flags: u32,
    }
    let mut c = Combine::default();
    set_system(130, (&raw mut c).cast(), size_of::<Combine>() as u32)
}

fn enable(name: PCWSTR) -> bool {
    // SAFETY: valid out pointers; the token handle is closed by `Owned`.
    unsafe {
        let mut token = HANDLE::default();
        let rights = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
        if OpenProcessToken(GetCurrentProcess(), rights, &mut token).is_err() {
            return false;
        }
        let token = Owned(token);
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, name, &mut luid).is_err() {
            return false;
        }
        let new = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        AdjustTokenPrivileges(token.0, false, Some(&new), 0, None, None).is_ok()
    }
}

/// Run this program as administrator (Windows asks the user) and wait.
pub fn run_elevated(args: &str) -> Result<u32, String> {
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    super::shell::com_init();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (exe, args) = (HSTRING::from(exe.as_os_str()), HSTRING::from(args));
    // Owned by Swift's window, or the prompt may only blink in the taskbar.
    let owner = if front_process() == std::process::id() {
        // SAFETY: plain query.
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
    } else {
        Default::default()
    };
    let mut info = SHELLEXECUTEINFOW {
        hwnd: owner,
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        ..Default::default()
    };
    // SAFETY: the strings outlive the call; we own the returned handle.
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            return Err(
                if GetLastError() == ERROR_CANCELLED || e.code() == ERROR_CANCELLED.to_hresult() {
                    "You didn't allow it, so nothing was cleaned. Pick only \"Apps\" to clean without being asked".into()
                } else {
                    format!("Could not start cleaning: {}", e.message())
                },
            );
        }
        if info.hProcess.is_invalid() {
            return Err("Could not start cleaning".into());
        }
        let p = Owned(info.hProcess);
        if WaitForSingleObject(p.0, 180_000) != WAIT_OBJECT_0 {
            return Err("Cleaning is taking very long. It goes on in the background".into());
        }
        let mut code = 0;
        GetExitCodeProcess(p.0, &mut code).map_err(|e| e.message())?;
        Ok(code)
    }
}
