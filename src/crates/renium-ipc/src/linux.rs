//! Linux as seen by the engine and its caller under Wine.
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
use windows_sys::Win32::System::Memory::*;

/// Wine hides VK_* from Windows. The Linux starter sets RENIUM_LAVAPIPE
/// unless the caller chose a Vulkan driver.
pub fn vulkan_hint() -> Option<&'static str> {
    processes()?;
    (std::env::var_os("RENIUM_STARTER").is_some() && std::env::var_os("RENIUM_LAVAPIPE").is_none())
        .then_some("Unset VK_DRIVER_FILES and VK_ICD_FILENAMES and restart Renium to use the included Vulkan driver.")
}

/// Where Linux says what its processes do; none in Windows.
pub fn processes() -> Option<&'static Path> {
    static THERE: OnceLock<bool> = OnceLock::new();
    let proc = Path::new(r"\\?\unix\proc");
    THERE.get_or_init(|| proc.exists()).then_some(proc)
}

/// How long the process or thread whose folder this is has worked, to a hundredth of a second.
pub fn worked(of: &Path) -> Option<Duration> {
    Some(times(&std::fs::File::open(of.join("stat")).ok()?)?.0)
}

/// CPU time and start time in ticks since boot. Read from the beginning for a fresh sample.
pub fn times(file: &std::fs::File) -> Option<(Duration, u64)> {
    let mut buf = [0; 512];
    let n = file.seek_read(&mut buf, 0).ok()?;
    let stat = std::str::from_utf8(&buf[..n]).ok()?;
    // Fields 14, 15 and 22, counted from behind the name (field 2).
    let mut fields = stat.rsplit_once(") ")?.1.split_whitespace();
    let user = fields.nth(11)?.parse::<u64>().ok()?;
    let kernel = fields.next()?.parse::<u64>().ok()?;
    let start = fields.nth(6)?.parse().ok()?;
    Some((Duration::from_millis((user + kernel) * 10), start))
}

/// Under Wine this process's number in Linux, for whoever knows the one in Windows (see `number`). Wine's server opens all files, so one in `/proc/self` would be about the server. But
/// each process looks up names itself, and in its own `task` are only its own threads.
pub fn leave_number() -> Option<()> {
    let wide = |s: String| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let mut all = std::fs::read_dir(processes()?).ok()?.flatten();
    // SAFETY: strings that end with 0, and a mapping of one number that stays until the process ends.
    unsafe {
        let own = all.find_map(|p| {
            let number: u32 = p.file_name().to_str()?.parse().ok()?;
            let own = wide(format!(r"\\?\unix\proc\self\task\{number}"));
            (GetFileAttributesW(own.as_ptr()) != INVALID_FILE_ATTRIBUTES).then_some(number)
        })?;
        let name = wide(format!("renium-{}", std::process::id()));
        let none = std::ptr::null();
        let map = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            none,
            PAGE_READWRITE,
            0,
            4,
            name.as_ptr(),
        );
        let place = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, 4)
            .Value
            .cast::<u32>();
        (!place.is_null()).then(|| place.write_volatile(own))
    }
}

/// The number in Linux that the process `pid` left with `leave_number`, a moment after its start.
pub fn number(pid: u32) -> Option<u32> {
    let name: Vec<u16> = format!("renium-{pid}\0").encode_utf16().collect();
    // SAFETY: a mapping of one number, which is closed again.
    unsafe {
        let map = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
        if map.is_null() {
            return None;
        }
        let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, 4);
        let unix = view.Value.cast::<u32>();
        let unix = (!unix.is_null()).then(|| unix.read_volatile());
        UnmapViewOfFile(view);
        CloseHandle(map);
        unix.filter(|&unix| unix != 0)
    }
}
