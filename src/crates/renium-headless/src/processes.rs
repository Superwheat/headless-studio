//! What `status` says of an engine's processes.
use renium_ipc::linux;
use serde_json::{Value, json};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::*;

/// Add to each process, known by its `pid`, what it uses now and, under Wine, its number in Linux.
/// One that has ended goes.
pub fn measure(processes: &mut Vec<Value>) {
    if let Some(proc) = linux::processes() {
        processes.retain_mut(|p| in_linux(proc, p).is_some());
    } else {
        processes.retain_mut(|p| in_windows(p).is_some());
    }
}

/// Whether `status` still tells of the process `pid`.
pub fn listed(pid: u32) -> bool {
    let mut one = vec![json!({ "pid": pid })];
    measure(&mut one);
    !one.is_empty()
}

/// End the programs called `name` that this process has started.
pub fn end_children(name: &str) {
    let began = |process| {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: four outputs of the call's own type.
        let told =
            unsafe { GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user) };
        (told != 0).then(|| ticks(start))
    };
    // SAFETY: the handles are owned here, and the entry has the size it says.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if all == INVALID_HANDLE_VALUE {
            return;
        }
        let all = OwnedHandle::from_raw_handle(all);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(all.as_raw_handle(), &mut entry);
        while more != 0 {
            let file = entry.szExeFile.iter().copied().take_while(|&c| c != 0);
            if entry.th32ParentProcessID == std::process::id() && file.eq(name.encode_utf16()) {
                let rights = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
                let child = OpenProcess(rights, 0, entry.th32ProcessID);
                if !child.is_null() {
                    let child = OwnedHandle::from_raw_handle(child);
                    // An older one is of somebody who had this process's number before.
                    if began(child.as_raw_handle()) >= began(GetCurrentProcess()) {
                        TerminateProcess(child.as_raw_handle(), 1);
                    }
                }
            }
            more = Process32NextW(all.as_raw_handle(), &mut entry);
        }
    }
}

/// Whether the process `pid` has not ended.
pub fn runs(pid: u32) -> bool {
    running(pid).is_some()
}

fn running(pid: u32) -> Option<OwnedHandle> {
    let mut code = 0;
    // SAFETY: a new process handle, owned here once OpenProcess succeeds.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let owned = OwnedHandle::from_raw_handle(process);
        (GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE as u32)
            .then_some(owned)
    }
}

/// For one question about processes Wine reads every thread of every program, which takes up to a
/// second beside a few Studios. Two files of Linux say the same about one process.
fn in_linux(proc: &Path, p: &mut Value) -> Option<()> {
    let pid = p["pid"].as_u64()? as u32;
    let Some(unix) = linux::number(pid) else {
        // It has only just begun. The numbers come with the next question.
        return runs(pid).then_some(());
    };
    let own = proc.join(unix.to_string());
    let status = std::fs::read_to_string(own.join("status")).ok()?;
    let kb = |what| {
        let line = status.lines().find_map(|l| l.strip_prefix(what))?;
        line.trim().strip_suffix(" kB")?.parse::<u64>().ok()
    };
    p["private_mb"] = json!((kb("RssAnon:")? + kb("VmSwap:")?) >> 10);
    p["working_set_mb"] = json!(kb("VmRSS:")? >> 10);
    p["peak_working_set_mb"] = json!(kb("VmHWM:")? >> 10);
    p["cpu_ms"] = json!(linux::worked(&own)?.as_millis() as u64);
    p["unix_pid"] = unix.into();
    Some(())
}

fn ticks(t: FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

/// Query only this session. A system snapshot includes every thread of every Studio,
/// and can keep outgrowing its buffer while other editors start.
fn in_windows(p: &mut Value) -> Option<()> {
    let process = running(p["pid"].as_u64()? as u32)?;
    let h = process.as_raw_handle();
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut m = PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: the handle stays open and each output has the indicated size.
    unsafe {
        if K32GetProcessMemoryInfo(h, &mut m, size_of_val(&m) as u32) == 0
            || GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) == 0
        {
            return None;
        }
    }
    p["private_mb"] = json!(m.PagefileUsage >> 20);
    p["working_set_mb"] = json!(m.WorkingSetSize >> 20);
    p["peak_working_set_mb"] = json!(m.PeakWorkingSetSize >> 20);
    p["cpu_ms"] = json!((ticks(kernel) + ticks(user)) / 10_000);
    Some(())
}
