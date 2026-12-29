//! The Microsoft Store (MSIX) builds of the AI apps run in an app container.
//!
//! A program in that container gets a private copy of each NEW file below `%APPDATA%`. SQLite makes the files
//! `rasidu.db-wal` and `rasidu.db-shm` next to the database. A private copy of them, together with the real
//! database, can damage the data. So the server never opens the database inside a container:
//! it starts itself again outside, and passes stdin and stdout on. When that is not possible, each call
//! gives an error and the database stays closed.

/// The largest number of new starts. The first one can only set the rule for its own child.
pub const MAX_HOPS: u32 = 2;

#[cfg(not(windows))]
pub fn in_package() -> bool {
    false
}

#[cfg(not(windows))]
pub fn start_outside(_hop: u32) -> Option<i32> {
    None
}

/// `true` when this process has a package identity.
#[cfg(windows)]
pub fn in_package() -> bool {
    use windows_sys::core::{s, w};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    const APPMODEL_ERROR_NO_PACKAGE: i32 = 15700;
    type GetName = unsafe extern "system" fn(*mut u32, *mut u16) -> i32;
    // SAFETY: kernel32 is always loaded. Windows 7 does not have the function: then there are no packages.
    unsafe {
        let module = GetModuleHandleW(w!("kernel32.dll"));
        if module.is_null() {
            return false;
        }
        let Some(f) = GetProcAddress(module, s!("GetCurrentPackageFullName")) else {
            return false;
        };
        let f: GetName = std::mem::transmute(f);
        let mut len = 0u32;
        f(&mut len, std::ptr::null_mut()) != APPMODEL_ERROR_NO_PACKAGE
    }
}

/// Starts this program again with the rule "children run outside of the container", with the same stdin,
/// stdout and stderr, and waits for it. Gives its exit code, or `None` when the start failed.
#[cfg(windows)]
pub fn start_outside(hop: u32) -> Option<i32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, SetHandleInformation, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
        CREATE_NO_WINDOW, EXTENDED_STARTUPINFO_PRESENT, INFINITE, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW,
    };
    /// ProcThreadAttributeValue(ProcThreadAttributeDesktopAppPolicy = 18, input).
    const DESKTOP_APP_POLICY: usize = 0x0002_0012;
    /// PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_ENABLE_PROCESS_TREE.
    static ENABLE_BREAKAWAY: u32 = 0x01;

    let exe: Vec<u16> = std::env::current_exe()
        .ok()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: all pointers point to live local data, and the sizes come from the API itself.
    unsafe {
        // The same command line, with the new hop number at the end (the last value counts).
        let raw = GetCommandLineW();
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let mut line: Vec<u16> = std::slice::from_raw_parts(raw, len).to_vec();
        line.extend(format!(" --hop {}", hop + 1).encode_utf16());
        line.push(0);

        let mut size = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        if size == 0 {
            return None;
        }
        // usize elements give the alignment that the list needs.
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = buffer.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
            return None;
        }
        if UpdateProcThreadAttribute(
            list,
            0,
            DESKTOP_APP_POLICY,
            (&raw const ENABLE_BREAKAWAY).cast(),
            size_of::<u32>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) == 0
        {
            DeleteProcThreadAttributeList(list);
            return None;
        }
        let mut info: STARTUPINFOEXW = std::mem::zeroed();
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        info.StartupInfo.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        info.StartupInfo.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        info.StartupInfo.hStdError = GetStdHandle(STD_ERROR_HANDLE);
        for h in [
            info.StartupInfo.hStdInput,
            info.StartupInfo.hStdOutput,
            info.StartupInfo.hStdError,
        ] {
            SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        }
        info.lpAttributeList = list;
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            std::ptr::null(),
            std::ptr::null(),
            &info.StartupInfo,
            &mut process,
        );
        DeleteProcThreadAttributeList(list);
        if ok == 0 {
            return None;
        }
        CloseHandle(process.hThread);
        let mut code = 1u32;
        if WaitForSingleObject(process.hProcess, INFINITE) == WAIT_OBJECT_0 {
            GetExitCodeProcess(process.hProcess, &mut code);
        }
        CloseHandle(process.hProcess);
        Some(code as i32)
    }
}
