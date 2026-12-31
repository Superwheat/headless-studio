//! For the crash file: what every thread of the engine is doing while the main thread does not
//! answer, and how the engine came to a crash.
use renium_ipc::patience::{self, Patience, Work};
use renium_ipc::{Frame, Message};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, Once, mpsc};
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, EXCEPTION_ACCESS_VIOLATION, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
    STATUS_FATAL_APP_EXIT, STATUS_HEAP_CORRUPTION, STATUS_STACK_OVERFLOW,
};
use windows_sys::Win32::System::Diagnostics::Debug::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
};
use windows_sys::Win32::System::Threading::*;

#[repr(C, align(16))]
struct Context(CONTEXT);

/// Append the stacks to `file`. On a thread of its own: one of the threads may hold a lock that
/// reading a stack needs.
pub fn write(file: String) {
    std::thread::spawn(move || {
        if let Ok(mut file) = std::fs::File::options().append(true).open(file) {
            tell(|thread| drop(file.write_all(thread.as_bytes())));
        }
    });
}

fn text() -> String {
    let mut text = String::new();
    tell(|thread| text += thread);
    text
}

/// One thread at a time, so that what is known is written should the next one be the end of it.
fn tell(mut out: impl FnMut(&str)) {
    out("The engine's main thread does not answer. Its threads:\n");
    let (mut stack, mut way) = (vec![0; 1 << 17], Vec::with_capacity(64));
    for thread in threads() {
        way.clear();
        // SAFETY: a thread of this process other than this one, or one that has ended.
        unsafe { walk(thread, &mut stack, &mut way) };
        let mut text = format!("thread {thread}\n");
        for at in &way {
            let _ = writeln!(text, "  {}", place(*at));
        }
        out(&text);
    }
}

const LOOK: Duration = Duration::from_millis(500);
/// Consecutive samples of a stopped main thread. Between Qt setup and the
/// first window Studio can be waiting on Roblox, so give it longer.
const STILL: u32 = 10;
const STILL_ONLINE: u32 = 60;
static STARTED: AtomicBool = AtomicBool::new(false);
pub(crate) static IN_QT: AtomicBool = AtomicBool::new(false);

/// Studio has built its window and begins the login.
pub fn started() {
    if !STARTED.swap(true, Relaxed) {
        // SAFETY: Studio's own filter is in place by now, and `crashed` goes on to it.
        let own = unsafe { SetUnhandledExceptionFilter(Some(crashed)) };
        OWN_FILTER.store(own.map_or(0, |f| f as usize), Relaxed);
        // SAFETY: the C library that Studio and Qt share, and its own signature.
        unsafe {
            let library = GetModuleHandleW(windows_sys::w!("ucrtbase.dll"));
            let [signal, abort] =
                [c"signal", c"abort"].map(|f| GetProcAddress(library, f.as_ptr().cast()));
            if let Some(signal) = signal {
                ABORT.store(abort.map_or(0, |f| f as usize), Relaxed);
                let signal: unsafe extern "C" fn(i32, usize) -> usize = std::mem::transmute(signal);
                OWN_ABORT.store(signal(SIGABRT, aborted as *const () as usize), Relaxed);
            }
        }
    }
}

const SIGABRT: i32 = 22;
/// Where `abort` is, to say that it was called.
static ABORT: AtomicUsize = AtomicUsize::new(0);
/// Studio's own again; 0 and 1 are the C library's words for none.
static OWN_ABORT: AtomicUsize = AtomicUsize::new(0);

/// `abort`, also by an exception nobody catches: it never comes to `crashed`.
unsafe extern "C" fn aborted(signal: i32) {
    here(STATUS_FATAL_APP_EXIT, ABORT.load(Relaxed));
    // SAFETY: the handler that stood here before.
    unsafe {
        let own = OWN_ABORT.load(Relaxed);
        if own > 1 {
            let own: unsafe extern "C" fn(i32) = std::mem::transmute(own);
            own(signal)
        }
    }
}

/// Studio ends the process by the function `at`. What its threads catch at their very end, such as
/// an exception of C++, is told nowhere else.
pub fn ending(code: u32, at: usize) {
    // SAFETY: always sound.
    if REPORTER.load(Relaxed) != unsafe { GetCurrentThreadId() } {
        here(code as i32, at);
    }
}

fn here(code: i32, at: usize) {
    // SAFETY: a context of this very place.
    unsafe {
        let mut context: Context = std::mem::zeroed();
        RtlCaptureContext(&mut context.0);
        let mut record: EXCEPTION_RECORD = std::mem::zeroed();
        record.ExceptionCode = code;
        record.ExceptionAddress = at as _;
        report(&EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: &mut context.0,
        });
    }
}

/// The thread that told of a crash last.
static REPORTER: AtomicU32 = AtomicU32::new(0);
/// Studio's own, which ends the process.
static OWN_FILTER: AtomicUsize = AtomicUsize::new(0);

/// Where nothing goes on. Studio's reporter does not run here and ends without a word.
unsafe extern "system" fn crashed(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows' own arguments, and the filter that stood here before.
    unsafe {
        report(info);
        match OWN_FILTER.load(Relaxed) {
            0 => 0,
            own => {
                let own: unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32 =
                    std::mem::transmute(own);
                own(info)
            }
        }
    }
}

/// For what has to be done when a stack is full.
static SPARE: Mutex<Option<crate::task::Stack>> = Mutex::new(None);

/// Before any other handler of the process.
pub(crate) fn hear_faults() {
    static HEARS: Once = Once::new();
    HEARS.call_once(|| {
        *SPARE.lock().unwrap() = crate::task::Stack::new(1 << 18).and_then(|s| s.filled());
        // SAFETY: a handler that stays.
        unsafe { AddVectoredExceptionHandler(1, Some(faulted)) };
    });
}

/// Most of its threads' faults Studio catches itself, and ends the process without asking `crashed`.
unsafe extern "system" fn faulted(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows' own arguments.
    unsafe {
        if crate::qt::reads_on(&mut *(*info).ContextRecord) {
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        let code = (*(*info).ExceptionRecord).ExceptionCode;
        if code == EXCEPTION_ACCESS_VIOLATION
            && crate::headless::draws_on_nothing(&mut *(*info).ContextRecord)
        {
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        // Windows tells nobody else of a damaged heap.
        if [EXCEPTION_ACCESS_VIOLATION, STATUS_HEAP_CORRUPTION].contains(&code) {
            report(info);
        }
        // Nothing in Studio goes on after this one. Under Wine the thread alone was gone, with the
        // locks it had, and everybody waited for ever.
        if code == STATUS_STACK_OVERFLOW {
            // Where no memory is left it comes to every thread whose stack has to grow, perhaps also
            // to the one that is telling of it. The others give that one time.
            static TELLER: AtomicU32 = AtomicU32::new(0);
            let me = GetCurrentThreadId();
            match TELLER.compare_exchange(0, me, Relaxed, Relaxed) {
                Ok(_) => {
                    let spare = SPARE.lock().unwrap().take();
                    let Some(stack) = spare else {
                        return EXCEPTION_CONTINUE_SEARCH;
                    };
                    stack.run(|| report(info));
                }
                Err(teller) if teller != me => std::thread::sleep(Duration::from_secs(5)),
                Err(_) => {}
            }
            TerminateProcess(GetCurrentProcess(), code as u32);
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// Behind the main loop of a test's process. Its place is closed and its scripts have ended. Studio
/// frees what its own threads can still be reading, and a fault from that ends the process quietly.
pub static OVER: AtomicBool = AtomicBool::new(false);

/// Say where it happened. Somebody may still catch it, so it is told once the engine is gone.
unsafe fn report(info: *const EXCEPTION_POINTERS) {
    static LAST: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: Windows hands over a live record and context; the copy is unwound.
    let (code, at, touched, registers) = unsafe {
        let record = &*(*info).ExceptionRecord;
        let at = record.ExceptionAddress as usize;
        let touched = record.ExceptionInformation[1];
        (
            record.ExceptionCode,
            at,
            touched,
            registers(&*(*info).ContextRecord),
        )
    };
    let full = code == STATUS_STACK_OVERFLOW;
    let over = OVER.load(Relaxed);
    let mut way = Vec::with_capacity(if full { 1 << 17 } else { 64 });
    if LAST.swap(at, Relaxed) != at {
        REPORTER.store(unsafe { GetCurrentThreadId() }, Relaxed);
        unsafe { unwind(&mut Context(*(*info).ContextRecord), &mut way) };
        // The same few calls again and again. What they began with stands at the end.
        if way.len() > 64 {
            way.drain(20..way.len() - 44);
        }
        // A jump to where no code is leaves nothing to go back by.
        let lost = if way.len() < 3 {
            Some(unsafe { callers((*(*info).ContextRecord).Rsp as *const u64) })
        } else {
            None
        };
        // Not here: this thread may hold what sending needs.
        let (tx, rx) = mpsc::sync_channel(1);
        let telling = std::thread::Builder::new().spawn(move || {
            let at = place(at);
            let what = if over {
                "Studio's clean-up after a test failed"
            } else {
                "The Roblox engine crashed"
            };
            let mut text = format!("{what}: exception {code:#x} at {at}\n");
            for at in &way {
                let _ = writeln!(text, "  {}", place(*at));
            }
            for at in lost.iter().flatten() {
                let _ = writeln!(text, "  perhaps {}", place(*at));
            }
            #[cfg(feature = "wreck")]
            text.push_str(&crate::wreck::explain(&registers));
            // An access violation names the address it was about.
            let told = registers.map(|(name, value)| format!(" {name}={value:x}"));
            let told = told.concat();
            crate::trace::line(format_args!("{text}  at {touched:#x} with{told}"));
            if !over {
                tell_shell(crate::worker::code::CRASHED, &text);
            }
            tx.send(())
        });
        if telling.is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }
    if over {
        // SAFETY: always sound.
        unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    }
}

/// What was in a crashed thread's registers.
fn registers(at: &CONTEXT) -> [(&'static str, u64); 16] {
    [
        ("rax", at.Rax),
        ("rcx", at.Rcx),
        ("rdx", at.Rdx),
        ("rbx", at.Rbx),
        ("rsp", at.Rsp),
        ("rbp", at.Rbp),
        ("rsi", at.Rsi),
        ("rdi", at.Rdi),
        ("r8", at.R8),
        ("r9", at.R9),
        ("r10", at.R10),
        ("r11", at.R11),
        ("r12", at.R12),
        ("r13", at.R13),
        ("r14", at.R14),
        ("r15", at.R15),
    ]
}

fn tell_shell(code: u32, detail: &str) {
    let _ = crate::worker::send(&Frame {
        request: 0,
        document: 0,
        revision: 0,
        message: Message::BackendFault { code, detail },
    });
}

/// Once the pipe is ready, watch the host's main thread up to login. Test processes have no login.
pub fn watch_start(main: u32) {
    if crate::headless::tested() {
        return;
    }
    // SAFETY: the main thread of this process, still alive.
    let main = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, main) };
    if main.is_null() {
        return;
    }
    let main = main as usize;
    std::thread::spawn(move || {
        let (mut used, mut still) = (0, 0);
        // The main thread can wait for others that get no processor on a busy computer.
        let worked = || {
            let all = patience::own().all;
            Work { all, main: all }
        };
        let patience = || Patience::new(LOOK * STILL, worked());
        let mut others = patience();
        while !STARTED.load(Relaxed) {
            std::thread::sleep(LOOK);
            // SAFETY: the live handle.
            let now = unsafe { time(main as HANDLE) };
            let idle = now == used && !crate::message_box::asks();
            (used, still) = (now, if idle { still + 1 } else { 0 });
            if still == 0 {
                others = patience();
            }
            let least = if !IN_QT.load(Relaxed) || crate::plugins::has_view() {
                STILL
            } else {
                STILL_ONLINE
            };
            if others.over(worked) && still >= least {
                let (tx, rx) = mpsc::sync_channel(1);
                std::thread::spawn(move || tx.send(text()));
                let threads = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
                // The host can resume while we collect the stacks.
                if STARTED.load(Relaxed) || unsafe { time(main as HANDLE) } != now {
                    continue;
                }
                crate::trace::line(format_args!("start: stuck. {threads}"));
                tell_shell(crate::worker::code::STUCK, &threads);
                break;
            }
        }
        // SAFETY: the handle from above.
        unsafe { CloseHandle(main as HANDLE) };
    });
}

/// The processor time a thread has used.
unsafe fn time(thread: HANDLE) -> u64 {
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [created, ended, kernel, user] = &mut times;
    unsafe { GetThreadTimes(thread, created, ended, kernel, user) };
    let of = |t: &FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    of(kernel) + of(user)
}

/// This process's threads but this one, the oldest first: the main thread.
fn threads() -> Vec<u32> {
    let mut found = Vec::new();
    // SAFETY: plain calls; the entry says its own size.
    unsafe {
        let (me, process) = (GetCurrentThreadId(), GetCurrentProcessId());
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if all == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(all, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
                found.push(entry.th32ThreadID);
            }
            more = Thread32Next(all, &mut entry);
        }
        CloseHandle(all);
    }
    found
}

/// The addresses this context returns to, innermost first, until `way` is full.
unsafe fn unwind(at: &mut Context, way: &mut Vec<usize>) {
    while way.len() < way.capacity() && at.0.Rip != 0 {
        way.push(at.0.Rip as usize);
        let mut base = 0;
        unsafe {
            let entry = RtlLookupFunctionEntry(at.0.Rip, &mut base, std::ptr::null_mut());
            if entry.is_null() {
                // Only a leaf can omit its frame. Its return address must
                // lead back to a 16-byte aligned stack at the call site.
                if way.len() > 1 || at.0.Rsp % 16 != 8 {
                    break;
                }
                at.0.Rip = *(at.0.Rsp as *const u64);
                at.0.Rsp += 8;
                continue;
            }
            RtlVirtualUnwind(
                UNW_FLAG_NHANDLER,
                base,
                at.0.Rip,
                entry,
                &mut at.0,
                &mut std::ptr::null_mut(),
                &mut 0,
                std::ptr::null_mut(),
            );
        }
    }
}

fn stack_words(from: *const u64) -> usize {
    let mut region = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: VirtualQuery fills the supplied record without reading the stack.
    unsafe { VirtualQuery(from.cast(), &mut region, size_of_val(&region)) };
    // Rsp can have moved into the guard before the thread first touches that page.
    // Reading it here would raise the exception on the thread doing the sampling.
    if region.State != MEM_COMMIT || region.Protect & (PAGE_GUARD | PAGE_NOACCESS) != 0 {
        return 0;
    }
    let end = region.BaseAddress as usize + region.RegionSize;
    end.saturating_sub(from as usize) / 8
}

/// What lies on this stack and leads back behind a call, the last one first. Some of it is left from
/// calls that are over.
unsafe fn callers(stack: *const u64) -> Vec<usize> {
    let mut found = Vec::new();
    for i in 0..stack_words(stack).min(1024) {
        // SAFETY: words of a stack that are there, and code in front of an address in a function.
        unsafe {
            let at = *stack.add(i);
            let mut base = 0;
            if found.len() == 32
                || RtlLookupFunctionEntry(at, &mut base, std::ptr::null_mut()).is_null()
                || at < base + 0x1010
            {
                continue;
            }
            let code = |back: u64| *((at - back) as *const u8);
            // `call near`, or `call` by a register or by memory with up to four more bytes and a prefix.
            if code(5) == 0xe8
                || [2, 3, 4, 6, 7]
                    .iter()
                    .any(|n| code(*n) == 0xff && code(*n - 1) & 0x38 == 0x10)
            {
                found.push(at as usize);
            }
        }
    }
    found
}

/// How another thread came where it is. It stands only while its registers and its stack are copied:
/// `unwind` takes locks of Windows', and the thread may hold one of them.
unsafe fn walk(thread: u32, mut stack: &mut [u64], way: &mut Vec<usize>) {
    unsafe {
        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
        let handle = OpenThread(access, 0, thread);
        if handle.is_null() {
            return;
        }
        let mut at = Context(std::mem::zeroed());
        at.0.ContextFlags = CONTEXT_FULL_AMD64;
        let mut copied = 0;
        if SuspendThread(handle) != u32::MAX {
            if GetThreadContext(handle, &mut at.0) != 0 {
                let from = at.0.Rsp as *const u64;
                let size = stack_words(from);
                // RtlVirtualUnwind can use aligned loads for saved XMM registers.
                // Keep their 16-byte alignment even when Rsp is one word off.
                if from as usize % 16 != stack.as_ptr() as usize % 16 {
                    stack = &mut stack[1..];
                }
                if size != 0 && size <= stack.len() {
                    std::ptr::copy_nonoverlapping(from, stack.as_mut_ptr(), size);
                    copied = size;
                }
            }
            ResumeThread(handle);
        }
        CloseHandle(handle);
        if copied != 0 {
            let (from, copy) = (at.0.Rsp, stack.as_ptr() as u64);
            let moved = |word: &mut u64| {
                if (from..from + copied as u64 * 8).contains(word) {
                    *word = *word - from + copy;
                }
            };
            let c = &mut at.0;
            for register in [
                &mut c.Rsp, &mut c.Rbp, &mut c.Rbx, &mut c.Rsi, &mut c.Rdi, &mut c.R12, &mut c.R13,
                &mut c.R14, &mut c.R15,
            ] {
                moved(register);
            }
            stack[..copied].iter_mut().for_each(moved);
            unwind(&mut at, way);
        }
    }
}

/// An address as its module and the offset in it.
pub(crate) fn place(at: usize) -> String {
    let mut module = std::ptr::null_mut();
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    // SAFETY: the flags make it look an address up, whatever that is.
    unsafe { GetModuleHandleExW(flags, at as *const u16, &mut module) };
    if module.is_null() {
        return format!("{at:#x}");
    }
    let path = crate::trace::module_path(module);
    let name = match path.rsplit('\\').next().unwrap_or_default() {
        // This library under the name the engine loads it by; its symbols have its own.
        "WebView2Loader.dll" => "renium_backend.dll",
        name => name,
    };
    format!("{name}+{:#x}", at - module as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    #[test]
    fn skips_a_guard_page_at_the_stack_pointer() {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, PAGE_READWRITE, VirtualFree};
        // SAFETY: query the page without touching it, then release our own allocation.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE | PAGE_GUARD,
            );
            assert!(!page.is_null());
            let words = stack_words(page.cast());
            VirtualFree(page, 0, MEM_RELEASE);
            assert_eq!(words, 0);
        }
    }

    /// Tells where it came from by itself, and stays there.
    #[inline(never)]
    fn stay(depth: u32, tell: &mpsc::Sender<(u32, Vec<usize>)>, end: &mpsc::Receiver<()>) -> u32 {
        // Make the unwinder restore a saved XMM register from each frame.
        // SAFETY: no instructions, just a clobber of a nonvolatile register.
        unsafe { std::arch::asm!("", out("xmm6") _) };
        if depth != 0 {
            return std::hint::black_box(stay(depth - 1, tell, end)) + 1;
        }
        let mut way = [std::ptr::null_mut(); 62];
        let found = unsafe {
            RtlCaptureStackBackTrace(0, 62, way.as_mut_ptr(), std::ptr::null_mut()) as usize
        };
        let way = way[..found].iter().map(|at| *at as usize).collect();
        tell.send((unsafe { GetCurrentThreadId() }, way)).unwrap();
        let _ = end.recv();
        0
    }

    #[test]
    fn tells_how_a_thread_came_where_it_is() {
        let ((tell, told), (end, ended)) = (mpsc::channel(), mpsc::channel());
        let thread = std::thread::spawn(move || stay(20, &tell, &ended));
        let (id, own) = told.recv().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let (mut stack, mut way) = (vec![0; 1 << 17], Vec::with_capacity(64));
        assert!(own.len() > 20, "{own:x?}");
        for offset in 0..2 {
            way.clear();
            unsafe { walk(id, &mut stack[offset..], &mut way) };
            // But for the innermost, which have gone on since.
            assert!(way.ends_with(&own[1..]), "{way:x?}\n{own:x?}");
        }
        drop(end);
        assert_eq!(thread.join().unwrap(), 20);

        // A missing function table is not proof of a leaf. Here the top
        // word happens to look like a return into a frame that saved XMM6.
        let skip = stack.as_ptr().align_offset(16);
        let stack = &mut stack[skip..];
        stack.fill(0);
        stack[0] = own[1] as u64;
        let mut at = Context(CONTEXT::default());
        at.0.Rip = stack.as_ptr() as u64;
        at.0.Rsp = at.0.Rip;
        way.clear();
        // SAFETY: a private sample with no code entry, and space for the saved frame.
        unsafe { unwind(&mut at, &mut way) };
        assert_eq!(way.len(), 1);

        // What lies there still says who may have been on the way.
        stack[1..3].copy_from_slice(&[own[2] as u64, own[1] as u64 + 1]);
        // SAFETY: the sample itself.
        let found = unsafe { callers(stack.as_ptr()) };
        assert!(found.starts_with(&own[1..3]), "{found:x?} {own:x?}");
    }

    /// Adds and removes a table of functions until `over`. Called through generated code.
    unsafe extern "C" fn change(_: usize, over: &AtomicBool, page: usize) {
        let table = (page + 1024) as *mut IMAGE_RUNTIME_FUNCTION_ENTRY;
        while !over.load(Relaxed) {
            unsafe {
                RtlAddFunctionTable(table, 1, page as u64);
                RtlDeleteFunctionTable(table);
            }
        }
    }

    /// Generated code, as Luau's, is looked up under a lock that this thread holds now and then.
    #[test]
    fn a_thread_goes_on_whatever_it_holds() {
        static OVER: AtomicBool = AtomicBool::new(false);
        let (tell, told) = mpsc::channel();
        let changing = std::thread::spawn(move || unsafe {
            let kind = MEM_COMMIT | MEM_RESERVE;
            let page = VirtualAlloc(std::ptr::null(), 4096, kind, PAGE_EXECUTE_READWRITE) as usize;
            // sub rsp, 40; call rcx; add rsp, 40; ret - and how Windows undoes it.
            let code = *b"\x48\x83\xec\x28\xff\xd1\x48\x83\xc4\x28\xc3";
            ((page + 256) as *mut [u8; 11]).write(code);
            ((page + 512) as *mut [u8; 8]).write([1, 4, 1, 0, 4, 0x42, 0, 0]);
            (page as *mut [u32; 3]).write([256, 267, 512]);
            ((page + 1024) as *mut [u32; 3]).write([2048, 2049, 512]);
            RtlAddFunctionTable(page as _, 1, page as u64);
            tell.send(GetCurrentThreadId()).unwrap();
            type Call =
                extern "C" fn(unsafe extern "C" fn(usize, &AtomicBool, usize), &AtomicBool, usize);
            std::mem::transmute::<usize, Call>(page + 256)(change, &OVER, page);
        });
        let id = told.recv().unwrap();
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stack, mut way) = (vec![0; 1 << 17], Vec::with_capacity(64));
            let mut most = 0;
            for _ in 0..3000 {
                way.clear();
                unsafe { walk(id, &mut stack, &mut way) };
                most = most.max(way.len());
            }
            done.send(most)
        });
        let most = finished.recv_timeout(Duration::from_secs(20));
        OVER.store(true, Relaxed);
        let most = most.expect("the thread and the one that looks at it wait for each other");
        // Past the generated code to where the thread began.
        assert!(most > 8, "{most}");
        changing.join().unwrap();
    }
}
