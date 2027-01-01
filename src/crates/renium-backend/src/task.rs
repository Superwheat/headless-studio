//! Studio's tasks have stacks of their own. One that waits for a lock of Studio's goes on on
//! whichever thread is free, so what belongs to a call that is under way is kept by its stack here,
//! not by thread.
use std::cell::Cell;
use std::ffi::CStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS, EXCEPTION_RECORD,
    RtlLookupFunctionEntry, UnhandledExceptionFilter,
};
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

/// The stack that this runs on: a thread's or a task's.
pub fn stack() -> usize {
    let base;
    // SAFETY: reads `StackBase` of the thread's block, which the engine sets for each task.
    unsafe { std::arch::asm!("mov {}, gs:[8]", out(reg) base, options(nostack, readonly)) };
    base
}

/// A value for the calls inside of another one.
pub struct Local<T> {
    count: AtomicUsize,
    all: Mutex<Vec<(usize, T)>>,
}

impl<T> Local<T> {
    pub const fn new() -> Self {
        Self {
            count: AtomicUsize::new(0),
            all: Mutex::new(Vec::new()),
        }
    }

    /// Run `f` with `value` there for the calls in it, and give the value back.
    pub fn with<R>(&self, value: T, f: impl FnOnce() -> R) -> (R, T) {
        /// Also when an exception of Studio's ends `f`.
        struct Entry<'a, T>(&'a Local<T>);
        impl<T> Drop for Entry<'_, T> {
            fn drop(&mut self) {
                drop(self.0.take());
            }
        }
        self.all.lock().unwrap().push((stack(), value));
        self.count.fetch_add(1, Relaxed);
        let entry = Entry(self);
        let done = f();
        std::mem::forget(entry);
        (done, self.take())
    }

    /// Use the innermost value that is there for this call. `f` must not call Studio.
    pub fn get<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        if self.count.load(Relaxed) == 0 {
            return None;
        }
        let (own, mut all) = (stack(), self.all.lock().unwrap());
        all.iter_mut().rfind(|a| a.0 == own).map(|a| f(&mut a.1))
    }

    pub fn there(&self) -> bool {
        self.get(|_| ()).is_some()
    }

    fn take(&self) -> T {
        let own = stack();
        let mut all = self.all.lock().unwrap();
        let at = all.iter().rposition(|a| a.0 == own).unwrap();
        self.count.fetch_sub(1, Relaxed);
        all.remove(at).1
    }
}

// As `__try { f(data); return 0; } __except (cpp(..)) { return 1; }`, for which Rust has no words.
// `cpp` finds `when` in the frame.
std::arch::global_asm!(
    ".text",
    ".p2align 4",
    ".globl renium_try",
    ".def renium_try; .scl 2; .type 32; .endef",
    "renium_try:",
    ".seh_proc renium_try",
    "sub rsp, 40",
    ".seh_stackalloc 40",
    ".seh_endprologue",
    "mov [rsp + 32], r8",
    ".Lrenium_try_from:",
    "mov rax, rcx",
    "mov rcx, rdx",
    "call rax",
    "nop",
    ".Lrenium_try_to:",
    "xor eax, eax",
    "add rsp, 40",
    "ret",
    ".Lrenium_try_caught:",
    "mov eax, 1",
    "add rsp, 40",
    "ret",
    ".seh_handler __C_specific_handler, @except",
    ".seh_handlerdata",
    ".long 1",
    ".long .Lrenium_try_from@IMGREL",
    ".long .Lrenium_try_to@IMGREL",
    ".long {cpp}@IMGREL",
    ".long .Lrenium_try_caught@IMGREL",
    ".text",
    ".seh_endproc",
    cpp = sym cpp,
);

unsafe extern "C-unwind" {
    fn renium_try(f: unsafe extern "C-unwind" fn(usize), data: usize, when: When) -> u32;
}

/// Whether an exception ends the call, or goes on to who catches it outside.
pub type When = extern "C" fn() -> bool;

/// Whether to catch it: a C++ exception, not an access violation or a panic of ours.
unsafe extern "system" fn cpp(about: *const EXCEPTION_POINTERS, frame: usize) -> i32 {
    // SAFETY: the system's record of the exception, and the frame of `renium_try`. What was thrown
    // lives until it is caught.
    unsafe {
        let record = &*(*about).ExceptionRecord;
        if record.ExceptionCode as u32 != THROW {
            return 0;
        }
        SAID.set(said(record));
        if !(*((frame + 32) as *const When))() {
            return 0;
        }
    }
    EXCEPTION_EXECUTE_HANDLER
}

/// What the C++ runtime raises for `throw`, of which Rust's panics are a kind.
const THROW: u32 = 0xE06D_7363;

thread_local! {
    /// What the exception that was caught last says of itself.
    static SAID: Cell<Option<String>> = const { Cell::new(None) };
}

/// The text of a `std::exception` or of what is derived from it.
unsafe fn said(record: &EXCEPTION_RECORD) -> Option<String> {
    let [_, thrown, about, image, ..] = record.ExceptionInformation;
    if record.NumberParameters < 4 || about == 0 {
        return None;
    }
    let at = |rva: i32| image + rva as usize;
    // SAFETY: what the compiler writes down for each `throw`: the types that would catch it, each
    // with its name and where in the object it begins.
    unsafe {
        let types = at(*((about + 12) as *const i32)) as *const i32;
        let mut types = (1..=*types as usize).map(|n| at(*types.add(n)) as *const i32);
        let standard = types.find(|&of| {
            let name = at(*of.add(1)) + 16;
            CStr::from_ptr(name as *const i8) == c".?AVexception@std@@"
        })?;
        let thrown = thrown + *standard.add(2) as usize;
        type What = unsafe extern "C-unwind" fn(usize) -> *const i8;
        let what = *((*(thrown as *const usize) + 8) as *const What);
        let text = CStr::from_ptr(what(thrown));
        Some(text.to_string_lossy().into_owned())
    }
}

/// [`completes`], or what Studio's exception says.
///
/// # Safety
/// The same.
pub unsafe fn told(f: impl FnMut()) -> Result<(), String> {
    // SAFETY: the caller's word.
    unsafe { told_when(always, f) }
}

/// [`told`], for the exceptions that `when` is true for.
///
/// # Safety
/// The same.
pub unsafe fn told_when(when: When, mut f: impl FnMut()) -> Result<(), String> {
    // SAFETY: the caller's word.
    match unsafe { renium_try(of(&f), &raw mut f as usize, when) } {
        0 => Ok(()),
        _ => Err(SAID.take().unwrap_or_default()),
    }
}

/// Whether what the exception that a [`When`] is asked about says begins with this.
pub fn says(text: &str) -> bool {
    let said = SAID.take();
    let same = said.as_ref().is_some_and(|said| said.starts_with(text));
    SAID.set(said);
    same
}

extern "C" fn always() -> bool {
    true
}

/// Run `f`, and say whether it came to its end: false if Studio threw an exception. A thread of
/// ours has nobody else who would catch that, and Studio would end.
///
/// # Safety
/// `f` has nothing to drop, and does not panic.
pub unsafe fn completes(mut f: impl FnMut()) -> bool {
    // SAFETY: as above.
    unsafe { renium_try(of(&f), &raw mut f as usize, always) == 0 }
}

fn of<F: FnMut()>(_: &F) -> unsafe extern "C-unwind" fn(usize) {
    unsafe extern "C-unwind" fn call<F: FnMut()>(f: usize) {
        // SAFETY: the closure whose address goes with this, which waits for it.
        unsafe { (*(f as *mut F))() }
    }
    call::<F>
}

// `renium_on_stack(f, data, top, end)`: `f(data)` on another stack, of which the thread's block then
// tells, as with a fiber. A fiber of Windows' would also hide what the C library holds for the thread.
// Windows looks for handlers on that stack alone, so its first function asks the last of them.
std::arch::global_asm!(
    ".text",
    ".p2align 4",
    ".globl renium_on_stack",
    ".def renium_on_stack; .scl 2; .type 32; .endef",
    "renium_on_stack:",
    ".seh_proc renium_on_stack",
    "push rbp",
    ".seh_pushreg rbp",
    "mov rbp, rsp",
    ".seh_setframe rbp, 0",
    ".seh_endprologue",
    "push qword ptr gs:[0x08]",
    "push qword ptr gs:[0x10]",
    "push qword ptr gs:[0x1478]",
    "lea rax, [r8 - 0x1000]",
    "mov gs:[0x1478], r9",
    "mov gs:[0x10], rax",
    "mov gs:[0x08], r8",
    "lea rsp, [r8 - 32]",
    "call renium_first",
    "lea rsp, [rbp - 24]",
    "pop qword ptr gs:[0x1478]",
    "pop qword ptr gs:[0x10]",
    "pop qword ptr gs:[0x08]",
    "pop rbp",
    "ret",
    ".seh_endproc",
    ".p2align 4",
    ".def renium_first; .scl 3; .type 32; .endef",
    "renium_first:",
    ".seh_proc renium_first",
    "sub rsp, 40",
    ".seh_stackalloc 40",
    ".seh_endprologue",
    ".Lrenium_first_from:",
    "mov rax, rcx",
    "mov rcx, rdx",
    "call rax",
    "nop",
    ".Lrenium_first_to:",
    "add rsp, 40",
    "ret",
    ".seh_handler __C_specific_handler, @except",
    ".seh_handlerdata",
    ".long 1",
    ".long .Lrenium_first_from@IMGREL",
    ".long .Lrenium_first_to@IMGREL",
    ".long {last}@IMGREL",
    ".long .Lrenium_first_to@IMGREL",
    ".text",
    ".seh_endproc",
    last = sym last,
);

unsafe extern "C-unwind" {
    fn renium_on_stack(f: unsafe extern "C-unwind" fn(usize), data: usize, top: usize, end: usize);
}

/// Nobody caught it: what the first function of a thread does.
unsafe extern "system" fn last(about: *const EXCEPTION_POINTERS, _frame: usize) -> i32 {
    // SAFETY: the system's own arguments.
    unsafe {
        let wish = UnhandledExceptionFilter(about);
        if wish == EXCEPTION_EXECUTE_HANDLER {
            let code = (*(*about).ExceptionRecord).ExceptionCode;
            TerminateProcess(GetCurrentProcess(), code as u32);
        }
        wish
    }
}

/// Room for one that gets its pages as it uses them, as a thread's stack does.
pub struct Stack {
    pub end: usize,
    pub top: usize,
}

impl Stack {
    /// `size` is whole pages. A page table covers 2 MB: Linux frees the one of a stack that goes
    /// only if no other stack has a part of it.
    pub fn new(size: usize) -> Option<Self> {
        let mut borders = MEM_ADDRESS_REQUIREMENTS {
            Alignment: 2 << 20,
            ..Default::default()
        };
        let mut wish = MEM_EXTENDED_PARAMETER::default();
        wish.Anonymous1._bitfield = MemExtendedParameterAddressRequirements as u64;
        wish.Anonymous2.Pointer = (&raw mut borders).cast();
        // SAFETY: memory of our own.
        unsafe {
            let (any, own) = (std::ptr::null(), GetCurrentProcess());
            let end =
                VirtualAlloc2(own, any, size, MEM_RESERVE, PAGE_READWRITE, &mut wish, 1) as usize;
            if end == 0 {
                return None;
            }
            let (top, guard) = (end + size, (end + size - 0x2000) as _);
            let there = !VirtualAlloc(guard, 0x2000, MEM_COMMIT, PAGE_READWRITE).is_null()
                && VirtualProtect(guard, 0x1000, PAGE_READWRITE | PAGE_GUARD, &mut 0) != 0;
            there.then_some(Self { end, top })
        }
    }

    /// Take all its pages now, for one who runs there when no memory is left.
    pub fn filled(self) -> Option<Self> {
        let (at, size) = (self.end as _, self.top - self.end);
        // SAFETY: this very room.
        let there = unsafe { VirtualAlloc(at, size, MEM_COMMIT, PAGE_READWRITE) };
        (!there.is_null()).then_some(self)
    }

    /// Run `f` there. The memory stays.
    ///
    /// # Safety
    /// `f` does not panic.
    pub unsafe fn run(self, mut f: impl FnMut()) {
        // SAFETY: as above, on a stack that nobody uses.
        unsafe { renium_on_stack(of(&f), &raw mut f as usize, self.top, self.end) }
    }
}

/// Have a thread that came to a fault throw there instead, as if it had called [`throws`]. The
/// clean-up of Studio's functions runs for exceptions alone.
///
/// # Safety
/// The context of a fault in Studio's code, from the handler that goes on with it.
pub unsafe fn throw_at(context: &mut CONTEXT) -> bool {
    let own_frame = |rip: u64| {
        // SAFETY: a plain question.
        let entry = unsafe { RtlLookupFunctionEntry(rip, &mut 0, std::ptr::null_mut()) };
        !entry.is_null()
    };
    match (own_frame(context.Rip), context.Rsp % 16) {
        (true, 0) => {
            context.Rsp -= 8;
            // SAFETY: below what the thread uses of its stack.
            unsafe { *(context.Rsp as *mut u64) = context.Rip };
        }
        // A function without a frame still has the address of its caller there. That one throws.
        (false, 8) => {}
        // Among its first or last instructions.
        _ => return false,
    }
    context.Rip = throws as *const () as u64;
    true
}

/// Stands for a function of Studio's, whatever its arguments, that throws.
pub unsafe extern "C-unwind" fn throws() {
    use windows_sys::Win32::System::Diagnostics::Debug::RaiseException;
    type Raise = unsafe extern "C-unwind" fn(u32, u32, u32, *const usize);
    // SAFETY: the same function, of which this knows that it does not return. What `throw` does, for
    // a type that nobody asks for.
    unsafe {
        let raise: Raise = std::mem::transmute(RaiseException as *const ());
        raise(THROW, 0, 0, std::ptr::null());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, RemoveVectoredExceptionHandler,
    };
    use windows_sys::Win32::System::Threading::{
        ConvertThreadToFiber, CreateFiber, GetCurrentThreadId, SwitchToFiber,
    };

    #[test]
    fn a_value_goes_with_the_task() {
        static VALUE: Local<Vec<u32>> = Local::new();
        static BACK: AtomicUsize = AtomicUsize::new(0);
        static OVER: AtomicBool = AtomicBool::new(false);
        /// Go on when the next thread takes this up.
        fn wait() {
            // SAFETY: the fiber of the thread that runs this one.
            unsafe { SwitchToFiber(BACK.load(Relaxed) as _) };
        }
        unsafe extern "system" fn task(_: *mut std::ffi::c_void) {
            // SAFETY: a plain question.
            let thread = || unsafe { GetCurrentThreadId() };
            let first = thread();
            let (inner, outer) = VALUE.with(vec![1], || {
                wait();
                assert_ne!(first, thread());
                VALUE.get(|v| v.push(2)).unwrap();
                let ((), inner) = VALUE.with(vec![10], || {
                    wait();
                    VALUE.get(|v| v.push(11)).unwrap();
                });
                VALUE.get(|v| v.push(3)).unwrap();
                inner
            });
            assert_eq!((inner, outer), (vec![10, 11], vec![1, 2, 3]));
            assert!(!VALUE.there());
            OVER.store(true, Relaxed);
            wait();
        }
        // SAFETY: a fiber that only ends with this program.
        let fiber = unsafe { CreateFiber(0, Some(task), std::ptr::null()) } as usize;
        for _ in 0..3 {
            let turn = std::thread::spawn(move || {
                // SAFETY: one thread at a time runs it.
                unsafe {
                    BACK.store(ConvertThreadToFiber(std::ptr::null()) as usize, Relaxed);
                    SwitchToFiber(fiber as _);
                }
                assert!(!VALUE.there());
            });
            turn.join().unwrap();
        }
        assert!(OVER.load(Relaxed));
        assert!(VALUE.all.lock().unwrap().is_empty());
    }

    #[test]
    fn a_large_stack_grows_and_the_first_one_is_back() {
        #[inline(never)]
        fn deep(n: usize) -> usize {
            let room = std::hint::black_box([n; 64]);
            if n == 0 {
                0
            } else {
                deep(n - 1) + room[63] / n
            }
        }
        let (own, mut there, mut levels, mut caught) = (stack(), 0, 0, false);
        // SAFETY: nothing here panics.
        unsafe {
            Stack::new(16 << 20).unwrap().run(|| {
                there = stack();
                // Over 2.5 MB, more than a thread of a test has.
                levels = deep(5_000);
                caught = !completes(|| throws());
            });
        }
        assert_eq!((stack(), levels, caught), (own, 5_000, true));
        assert_ne!(there, own);
    }

    #[test]
    fn an_exception_of_studios_is_told() {
        static VALUE: Local<()> = Local::new();
        // SAFETY: caught below.
        let throw = || unsafe { throws() };
        let mut n = 0;
        // SAFETY: nothing to drop.
        unsafe {
            assert!(completes(|| n += 1));
            assert!(!completes(throw));
            // The clean-up on the way runs, and the next one is as good.
            assert!(!completes(|| VALUE.with((), throw).0));
            assert!(!VALUE.there());
            assert!(completes(|| n += 1));
            // One that is not for the inner call ends the outer one.
            extern "C" fn never() -> bool {
                false
            }
            assert!(!completes(|| assert!(told_when(never, throw).is_err())));
        }
        assert_eq!(n, 2);
    }

    std::arch::global_asm!(
        ".globl renium_test_reads",
        "renium_test_reads:",
        "mov rax, [rcx]",
        "ret",
    );
    unsafe extern "C-unwind" {
        /// Has no frame.
        fn renium_test_reads(at: *const usize) -> usize;
    }

    #[test]
    fn a_fault_becomes_an_exception() {
        const NOWHERE: *const usize = 0x7e8 as _;
        unsafe extern "system" fn hear(info: *mut EXCEPTION_POINTERS) -> i32 {
            // SAFETY: Windows' own arguments.
            unsafe {
                let ours = (*(*info).ExceptionRecord).ExceptionInformation[1] == NOWHERE as usize;
                -i32::from(ours && throw_at(&mut *(*info).ContextRecord))
            }
        }
        static VALUE: Local<()> = Local::new();
        // SAFETY: both faults become exceptions, which are caught here.
        unsafe {
            let hears = AddVectoredExceptionHandler(1, Some(hear));
            let reads: [fn() -> usize; 2] =
                [|| NOWHERE.read_volatile(), || renium_test_reads(NOWHERE)];
            for read in reads {
                let mut got = 0;
                assert!(!completes(|| got = VALUE.with((), read).0));
                assert_eq!(got, 0);
                assert!(!VALUE.there());
            }
            RemoveVectoredExceptionHandler(hears);
        }
    }
}
