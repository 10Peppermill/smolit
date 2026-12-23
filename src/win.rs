//! The few Win32 calls we need, declared by hand to avoid dependencies.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

const HKCU: isize = 0x8000_0001u32 as i32 as isize;
const HKLM: isize = 0x8000_0002u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x2; // REG_EXPAND_SZ values are expanded for us
const TOKEN_QUERY: u32 = 0x8;
const TOKEN_ELEVATION: u32 = 20;
const TH32CS_SNAPPROCESS: u32 = 0x2;
const CP_OEMCP: u32 = 1;

#[repr(C)]
struct ProcessEntry32W {
    size: u32,
    usage: u32,
    pid: u32,
    heap_id: usize,
    module_id: u32,
    threads: u32,
    parent_pid: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn CloseHandle(h: Handle) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(snap: Handle, entry: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(snap: Handle, entry: *mut ProcessEntry32W) -> i32;
    fn ExpandEnvironmentStringsW(src: *const u16, dst: *mut u16, len: u32) -> u32;
    fn GetLongPathNameW(src: *const u16, dst: *mut u16, len: u32) -> u32;
    fn MultiByteToWideChar(cp: u32, flags: u32, src: *const u8, n: i32, dst: *mut u16, m: i32) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(token: Handle, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn until_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Is this process (and so the shell that launched it) elevated?
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let (mut elevated, mut len) = (0u32, 0u32);
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION,
            &mut elevated as *mut u32 as *mut c_void,
            4,
            &mut len,
        );
        CloseHandle(token);
        ok != 0 && elevated != 0
    }
}

/// Lowercase executable names of our ancestors, nearest first.
pub fn ancestors() -> Vec<String> {
    let mut procs = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == -1 {
            return Vec::new();
        }
        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut more = Process32FirstW(snap, &mut entry);
        while more != 0 {
            procs.insert(entry.pid, (entry.parent_pid, until_nul(&entry.exe).to_lowercase()));
            more = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    let mut names = Vec::new();
    let mut pid = procs.get(&std::process::id()).map(|p| p.0);
    // Bounded, because recycled pids can form a cycle.
    while let Some((parent, name)) = pid.and_then(|p| procs.get(&p)) {
        if names.len() == 32 {
            break;
        }
        names.push(name.clone());
        pid = Some(*parent);
    }
    names
}

fn reg_string(root: isize, subkey: &str, name: &str) -> Option<String> {
    let (subkey, name) = (wide(subkey), wide(name));
    let mut buf = vec![0u16; 32768];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr() as *mut c_void,
            &mut size,
        )
    };
    (rc == 0).then(|| until_nul(&buf))
}

/// The persisted machine-wide value of a variable.
pub fn machine_var(name: &str) -> Option<String> {
    reg_string(
        HKLM,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        name,
    )
}

/// The persisted per-user values of a variable.
pub fn user_vars(name: &str) -> impl Iterator<Item = String> {
    [
        reg_string(HKCU, "Environment", name),
        reg_string(HKCU, "Volatile Environment", name),
    ]
    .into_iter()
    .flatten()
}

/// Expand `%VAR%` references; unknown ones are left alone.
pub fn expand(s: &str) -> String {
    let src = wide(s);
    let mut buf = vec![0u16; 32768];
    let n = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize > buf.len() {
        s.to_string()
    } else {
        until_nul(&buf)
    }
}

/// Turn 8.3 names (`PROGRA~1`) into long ones, for as much of the path as exists.
pub fn long_path(s: &str) -> String {
    if !s.contains('~') {
        return s.to_string();
    }
    let src = wide(s);
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetLongPathNameW(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n != 0 && n as usize <= buf.len() {
        return until_nul(&buf);
    }
    match s.rsplit_once('\\') {
        Some((parent, name)) => format!("{}\\{name}", long_path(parent)),
        None => s.to_string(),
    }
}

/// Decode piped bytes: UTF-8 if valid, otherwise the console's OEM code page.
pub fn decode(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.trim_start_matches('\u{feff}').to_string();
    }
    let len = bytes.len() as i32;
    unsafe {
        let n = MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, null::<u16>() as *mut u16, 0);
        let mut buf = vec![0u16; n.max(0) as usize];
        MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, buf.as_mut_ptr(), n);
        String::from_utf16_lossy(&buf)
    }
}
