//! Import-slot discovery and redirection in mapped images, by module and symbol name.
//!
//! This applies the same structural rule as `renium-prep`: the slot is found through the
//! image's own import descriptors, never by a recorded offset. A slot is redirected only
//! while it still holds exactly what `GetProcAddress` returns for that module and name.
use core::ffi::c_void;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

/// # Safety
/// `base + offset` must be readable for `T`.
unsafe fn read<T: Copy>(base: *const u8, offset: usize) -> T {
    // SAFETY: caller contract.
    unsafe { base.add(offset).cast::<T>().read_unaligned() }
}

/// NUL-terminated ASCII at `base + rva`, compared case-insensitively against `want`.
///
/// # Safety
/// The string must be readable.
unsafe fn name_is(base: *const u8, rva: usize, want: &str, case: bool) -> bool {
    let want = want.as_bytes();
    for (i, &w) in want.iter().enumerate() {
        // SAFETY: stops at the first mismatch or NUL.
        let b: u8 = unsafe { read(base, rva + i) };
        let same = if case {
            b == w
        } else {
            b.eq_ignore_ascii_case(&w)
        };
        if !same {
            return false;
        }
    }
    // SAFETY: one past the compared prefix is the terminator or more text.
    unsafe { read::<u8>(base, rva + want.len()) == 0 }
}

/// The IAT slot through which the image at `module` imports `symbol` from `dll`.
///
/// # Safety
/// `module` must be the base of a mapped AMD64 image with bound imports.
pub unsafe fn slot(module: *const u8, dll: &str, symbol: &str) -> Option<*mut usize> {
    // SAFETY: headers of a mapped image.
    unsafe {
        let nt: u32 = read(module, 0x3C);
        let optional = nt as usize + 24;
        if read::<u16>(module, optional) != 0x20B {
            return None;
        }
        let directory = optional + 112 + 8;
        let (rva, size): (u32, u32) = (read(module, directory), read(module, directory + 4));
        if rva == 0 || size == 0 {
            return None;
        }
        let mut desc = rva as usize;
        loop {
            let [lookup, _, _, name, first]: [u32; 5] = read(module, desc);
            if name == 0 {
                return None;
            }
            if lookup != 0 && name_is(module, name as usize, dll, false) {
                for i in 0.. {
                    let thunk: u64 = read(module, lookup as usize + 8 * i);
                    if thunk == 0 {
                        break;
                    }
                    // Studio imports these of Winsock by ordinal. redirect also verifies
                    // the target against the export by name.
                    let found = if thunk >> 63 == 0 {
                        name_is(module, thunk as usize + 2, symbol, true)
                    } else {
                        dll == "ws2_32.dll"
                            && matches!(
                                (symbol, thunk as u16),
                                ("closesocket", 3)
                                    | ("connect", 4)
                                    | ("recv", 16)
                                    | ("select", 18)
                                    | ("send", 19)
                                    | ("sendto", 20)
                            )
                    };
                    if found {
                        return Some(module.add(first as usize + 8 * i) as *mut usize);
                    }
                }
            }
            desc += 20;
        }
    }
}

pub enum Redirect {
    /// The module does not import the symbol.
    Absent,
    /// The slot now points at the hook; this was its verified previous value.
    Done(usize),
}

/// Point the import slot at `hook` after checking it holds the genuine export.
///
/// # Safety
/// `module` must be a mapped image, and `hook` must match the import's signature.
pub unsafe fn redirect(
    module: *const u8,
    dll: &str,
    symbol: &str,
    hook: usize,
) -> Result<Redirect, String> {
    // SAFETY: caller contract.
    let Some(slot) = (unsafe { slot(module, dll, symbol) }) else {
        return Ok(Redirect::Absent);
    };
    let cdll = format!("{dll}\0");
    let csym = format!("{symbol}\0");
    // SAFETY: NUL-terminated names; GetModuleHandleA never loads a module.
    let genuine = unsafe {
        let target = GetModuleHandleA(cdll.as_ptr());
        if target.is_null() {
            return Err(format!("{dll} is not loaded"));
        }
        GetProcAddress(target, csym.as_ptr()).map_or(0, |f| f as usize)
    };
    // SAFETY: the slot is inside the mapped image.
    let current = unsafe { slot.read_volatile() };
    if current == hook {
        return Ok(Redirect::Done(genuine));
    }
    if genuine == 0 || current != genuine {
        return Err(format!(
            "{dll}!{symbol} slot holds {current:#x}, GetProcAddress gives {genuine:#x}"
        ));
    }
    let mut old = 0;
    // SAFETY: one pointer-sized slot inside the image; protection is restored.
    unsafe {
        if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old) == 0 {
            return Err(format!("VirtualProtect {dll}!{symbol} failed"));
        }
        slot.write_volatile(hook);
        VirtualProtect(slot as *const c_void, 8, old, &mut old);
    }
    Ok(Redirect::Done(genuine))
}
